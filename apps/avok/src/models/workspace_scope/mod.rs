//! Build typed repository queries from an authorized workspace ID. Neither the
//! unscoped factory nor the inner builder is exposed to area code.

use std::{future::Future, marker::PhantomData, pin::Pin};

use laravel::{
    db::{self, Builder, Condition, IntoExpr, Order, Values},
    model::{__query, Column, ComparableTo, Model},
    pagination::{CursorPaginator, Paginate},
    str::Uuid,
};

/// An ORM model that declares one ownership rule.
pub trait ScopedModel: Model {
    type Owner: Ownership<Self>;
}

/// A row with a direct workspace foreign key.
pub trait WorkspaceOwned: ScopedModel<Owner = Direct> {
    const WORKSPACE: Column<Self, Uuid>;
}

/// A row owned by a parent through a non-null foreign key to that parent's primary key.
pub trait OwnedThrough<P: ScopedModel>: ScopedModel<Owner = Through<P>> {
    const PARENT_KEY: Column<Self, P::Key>;
}

/// Direct ownership through the model's workspace column.
pub struct Direct;

/// Ownership through a scoped parent.
pub struct Through<P>(PhantomData<P>);

/// The sealed rules for attaching ownership predicates and assigning ownership on insert.
pub trait Ownership<M: ScopedModel>: sealed::Rule<M> {
    /// Direct inserts take `()`. Child inserts take the parent key.
    type ParentKey: Send;
    #[doc(hidden)]
    fn predicate(scope: &WorkspaceScope) -> Condition;
    #[doc(hidden)]
    fn owner_column() -> &'static str;
    #[doc(hidden)]
    fn attach(
        scope: &WorkspaceScope,
        parent: Self::ParentKey,
        values: Values,
    ) -> impl Future<Output = laravel::Result<Option<Values>>> + Send;
}

mod sealed {
    pub trait Rule<M> {}

    impl<M: super::WorkspaceOwned> Rule<M> for super::Direct {}
    impl<P: super::ScopedModel, M: super::OwnedThrough<P>> Rule<M> for super::Through<P> {}
}

impl<M: WorkspaceOwned> Ownership<M> for Direct {
    type ParentKey = ();

    fn predicate(scope: &WorkspaceScope) -> Condition {
        M::WORKSPACE.eq(scope.id)
    }

    fn owner_column() -> &'static str {
        M::WORKSPACE.name()
    }

    async fn attach(
        scope: &WorkspaceScope,
        _: (),
        values: Values,
    ) -> laravel::Result<Option<Values>> {
        Ok(Some(values.set(M::WORKSPACE.name(), scope.id)))
    }
}

impl<P: ScopedModel, M: OwnedThrough<P>> Ownership<M> for Through<P> {
    type ParentKey = P::Key;

    fn predicate(scope: &WorkspaceScope) -> Condition {
        let parents = scope.query::<P>().inner.select_column(P::META.key);
        M::PARENT_KEY.expr().is_in(parents)
    }

    fn owner_column() -> &'static str {
        M::PARENT_KEY.name()
    }

    async fn attach(
        scope: &WorkspaceScope,
        parent: P::Key,
        values: Values,
    ) -> laravel::Result<Option<Values>> {
        ensure_default_connection::<P>()?;
        // Use the same transaction and lock the owning row before inserting. A
        // foreign or missing parent gives the same outcome, with no child write.
        let owner = scope
            .query::<P>()
            .inner
            .filter(key_is::<P>(parent.clone()))
            .lock_for_update()
            .first()
            .await?;
        Ok(owner.map(|_| values.set(M::PARENT_KEY.name(), parent)))
    }
}

/// Workspace already selected and authorized by the caller.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct WorkspaceScope {
    id: Uuid,
}

impl WorkspaceScope {
    /// Bind operations to the workspace authorized by the caller.
    pub fn new(authorized_workspace_id: Uuid) -> Self {
        Self {
            id: authorized_workspace_id,
        }
    }

    /// The stable workspace ID for this capability.
    pub fn id(&self) -> Uuid {
        self.id
    }

    /// Serialize a short workspace-local state transition on the default connection.
    /// The callback uses scoped repositories on this transaction and must perform
    /// only database work. The root lock does not block foreign key checks.
    pub(crate) async fn serialize<T>(
        &self,
        transition: impl AsyncFnOnce() -> laravel::Result<T>,
    ) -> laravel::Result<T> {
        let workspace = self.id;
        db::transaction(async move |tx| {
            let exists = db::query!(
                tx,
                "SELECT id FROM public.workspaces WHERE id = {workspace} FOR NO KEY UPDATE"
            )
            .select_one()
            .await?;
            if exists.is_none() {
                return Err(laravel::Error::msg("Workspace no longer exists."));
            }
            // Runtime transitions compose several transactional repository
            // calls. Keep the closure's async state out of the DB future.
            Box::pin(transition()).await
        })
        .await
    }

    /// Claim one scoped request fingerprint without waiting on an in-flight retry.
    pub(crate) async fn claim_replay(&self, fingerprint: &str) -> laravel::Result<bool> {
        let key = format!("{}:{fingerprint}", self.id);
        db::transaction(async move |tx| {
            if tx.level() < 2 {
                return Err(laravel::Error::msg(
                    "Replay claim requires a caller transaction.",
                ));
            }
            Ok(tx
                .query("SELECT pg_try_advisory_xact_lock(hashtextextended($1, 0))")
                .bind(key)
                .scalar::<bool>()
                .await?
                .unwrap_or(false))
        })
        .await
    }

    /// Start a typed read with the ownership predicate already attached.
    pub fn query<M: ScopedModel>(&self) -> ScopedQuery<M> {
        ScopedQuery {
            inner: __query::<M>().filter(M::Owner::predicate(self)),
        }
    }

    /// Return the record when its key resolves within the workspace.
    pub async fn find<M: ScopedModel>(&self, key: M::Key) -> laravel::Result<Option<M>> {
        self.query::<M>()
            .inner
            .filter(key_is::<M>(key))
            .first()
            .await
    }

    /// Run multiple scoped writes on the same connection. No raw driver or
    /// transaction handle crosses the persistence boundary.
    pub(crate) fn transaction<'a, T: Send + 'a>(
        operation: impl FnOnce() -> Pin<Box<dyn Future<Output = laravel::Result<T>> + Send + 'a>>
        + Send
        + 'a,
    ) -> impl Future<Output = laravel::Result<T>> + Send + 'a {
        db::transaction(async move |_| operation().await)
    }

    /// Lock a scoped record for a read/modify/write sequence on the default
    /// connection. The caller must hold a containing transaction.
    pub(crate) async fn lock<M: ScopedModel>(&self, key: M::Key) -> laravel::Result<Option<M>> {
        ensure_default_connection::<M>()?;
        self.query::<M>()
            .inner
            .filter(key_is::<M>(key))
            .lock_for_update()
            .first()
            .await
    }

    /// Serialize a compound insert in this workspace within the current
    /// transaction. An advisory key avoids locking the workspace row against
    /// concurrent foreign-key checks from other child writes.
    pub(crate) async fn serialize_workspace(&self, namespace: &str) -> laravel::Result<()> {
        let key = format!("opencompany:{namespace}:{}", self.id);
        db::query!("SELECT pg_advisory_xact_lock(hashtextextended({key}, 0))")
            .statement()
            .await?;
        Ok(())
    }

    /// Insert with the scoped owner and an explicit key. For a child, return
    /// None when the parent is missing or belongs to another workspace.
    /// These are repository writes and do not dispatch ORM lifecycle hooks.
    pub async fn create<M: ScopedModel>(
        &self,
        key: M::Key,
        parent: <M::Owner as Ownership<M>>::ParentKey,
        changes: ScopedChanges<M>,
    ) -> laravel::Result<Option<M>> {
        ensure_default_connection::<M>()?;
        db::transaction(async move |_| {
            let Some(values) = M::Owner::attach(self, parent, changes.values).await? else {
                return Ok(None);
            };
            db::table(M::META.table)
                .insert(values.set(M::META.key.name(), key.clone()))
                .await?;
            let result = self.find::<M>(key).await?.ok_or_else(|| {
                laravel::Error::msg("Inserted row did not satisfy workspace ownership.")
            })?;
            Ok(Some(result))
        })
        .await
    }

    /// Update the matching record atomically with its ownership predicate.
    /// Returns zero for a foreign or missing record. Ownership and key columns
    /// are immutable through the change set.
    pub async fn update<M: ScopedModel>(
        &self,
        key: M::Key,
        changes: ScopedChanges<M>,
    ) -> laravel::Result<u64> {
        self.query::<M>()
            .inner
            .filter(key_is::<M>(key))
            .update_values(changes.values)
            .await
    }

    /// Delete a set selected by a typed predicate under this workspace.
    /// Callers must authorize the destructive command before using this primitive.
    pub(crate) async fn delete_matching<M: ScopedModel>(
        &self,
        condition: Condition,
    ) -> laravel::Result<u64> {
        self.query::<M>().inner.filter(condition).delete().await
    }

    /// Update the workspace-owned rows matching the additional predicate in a
    /// single statement. The predicate cannot replace the ownership condition,
    /// and the changes cannot include a key or owner column.
    pub(crate) async fn update_matching<M: ScopedModel>(
        &self,
        condition: Condition,
        changes: ScopedChanges<M>,
    ) -> laravel::Result<u64> {
        self.query::<M>()
            .inner
            .filter(condition)
            .update_values(changes.values)
            .await
    }

    /// Physically delete a matching record. Domain policies decide whether to
    /// use this primitive or to write to trash. Foreign and missing both return zero.
    pub async fn delete<M: ScopedModel>(&self, key: M::Key) -> laravel::Result<u64> {
        self.query::<M>()
            .inner
            .filter(key_is::<M>(key))
            .delete()
            .await
    }
}

fn key_is<M: Model>(key: M::Key) -> Condition {
    M::META.key.expr().eq(key.into_expr())
}

fn ensure_default_connection<M: Model>() -> laravel::Result<()> {
    if M::META.connection.is_some() {
        return Err(laravel::Error::msg(
            "Workspace inserts require the default database connection.",
        ));
    }
    Ok(())
}

/// ORM read builder that cannot replace the ownership condition or perform writes.
pub struct ScopedQuery<M: ScopedModel> {
    inner: Builder<M>,
}

impl<M: ScopedModel> ScopedQuery<M> {
    /// Add a predicate with AND, including any grouping within that predicate.
    pub fn filter(self, condition: Condition) -> Self {
        Self {
            inner: self.inner.filter(condition),
        }
    }

    /// Set result ordering.
    pub fn order_by(self, order: impl Into<Order>) -> Self {
        Self {
            inner: self.inner.order_by(order),
        }
    }

    /// Limit the number of results.
    pub fn limit(self, limit: u64) -> Self {
        Self {
            inner: self.inner.limit(limit),
        }
    }

    /// Advance a legacy offset page without weakening the ownership filter.
    pub(crate) fn offset(self, offset: u64) -> Self {
        Self {
            inner: self.inner.offset(offset),
        }
    }

    /// Load matching models.
    pub async fn get(&self) -> laravel::Result<Vec<M>> {
        self.inner.get().await
    }

    /// Load the first matching model.
    pub async fn first(&self) -> laravel::Result<Option<M>> {
        self.inner.first().await
    }

    /// Count matching rows in this workspace.
    pub async fn count(&self) -> laravel::Result<u64> {
        self.inner.count().await
    }

    /// Start keyset pagination over the scoped rows. Use a unique tie-breaker.
    pub fn cursor_paginate(&self, per_page: u64) -> Paginate<CursorPaginator<M>> {
        self.inner.cursor_paginate(per_page)
    }

    /// Test for a matching model without loading it.
    pub async fn exists(&self) -> laravel::Result<bool> {
        self.inner.exists().await
    }
}

/// Typed values for an insert or update. Callers cannot supply a raw values map.
pub struct ScopedChanges<M: ScopedModel> {
    values: Values,
    model: PhantomData<M>,
}

impl<M: ScopedModel> Default for ScopedChanges<M> {
    fn default() -> Self {
        Self {
            values: Values::new(),
            model: PhantomData,
        }
    }
}

impl<M: ScopedModel> ScopedChanges<M> {
    /// Set an editable model column. The scope exclusively sets the owner and
    /// the caller supplies the primary key separately as part of the operation.
    pub fn set<T>(
        mut self,
        column: Column<M, T>,
        value: impl ComparableTo<T>,
    ) -> laravel::Result<Self> {
        let name = column.name();
        if name == M::Owner::owner_column() || name == M::META.key.name() {
            return Err(laravel::Error::msg(
                "Workspace ownership and primary keys cannot be assigned as changes.",
            ));
        }
        self.values = self.values.set(name, value.into_expr());
        Ok(self)
    }
}

pub(crate) mod event_store;
pub mod listener;

/// Explicit caller transaction for domain writes and their event-log entry.
pub type WorkspaceTransaction<'a> = laravel::db::Transaction<'a>;
