//! Persistence for the legacy-compatible account inbox projection.

use std::future::Future;

use laravel::{
    model::{Column, model},
    str::Uuid,
    time::{Timestamp, civil::DateTime},
};

use crate::models::{
    tables_lists_page::{Page, PageRequest, page_by},
    workspace_scope::{Direct, ScopedChanges, ScopedModel, WorkspaceOwned, WorkspaceScope},
};

/// A projected event or imported PHP notification, owned by its workspace.
#[model(table = "notifications")]
pub(crate) struct Notification {
    pub id: String,
    pub workspace_id: Uuid,
    #[column("type")]
    pub kind: String,
    pub title: String,
    pub message: String,
    user_id: String,
    pub is_read: bool,
    pub action_url: Option<String>,
    pub actor_id: Option<String>,
    pub created_at: Option<Timestamp>,
    updated_at: Option<Timestamp>,
    inbox_at: DateTime,
}

impl ScopedModel for Notification {
    type Owner = Direct;
}

impl WorkspaceOwned for Notification {
    const WORKSPACE: Column<Self, Uuid> = Self::workspace_id;
}

/// Immutable data for the inbox projection.
pub(crate) struct NewNotification<'a> {
    pub recipient: &'a str,
    pub actor: Option<&'a str>,
    pub kind: &'a str,
    pub title: &'a str,
    pub message: &'a str,
    pub action_url: Option<&'a str>,
}

/// Open a database transaction for projection and event append, or read-state edits.
pub(crate) fn transaction<'a, T, F>(
    operation: impl FnOnce() -> F + Send + 'a,
) -> impl Future<Output = laravel::Result<T>> + Send + 'a
where
    T: Send + 'a,
    F: Future<Output = laravel::Result<T>> + Send + 'a,
{
    WorkspaceScope::transaction(move || Box::pin(operation()))
}

/// Return a recipient's chronological page, with the ID breaking timestamp ties.
pub(crate) async fn inbox_page(
    scope: &WorkspaceScope,
    recipient: &str,
    unread_only: bool,
    request: PageRequest<DateTime, String>,
) -> laravel::Result<Page<Notification>> {
    let mut query = scope
        .query::<Notification>()
        .filter(Notification::user_id.eq(recipient));
    if unread_only {
        query = query.filter(Notification::is_read.eq(false));
    }
    page_by(
        query,
        request,
        Notification::inbox_at.expr(),
        Notification::id.expr(),
        true,
        |row| (Some(row.inbox_at), row.id.clone()),
    )
    .await
}

/// Return only the unread count of the current recipient in this workspace.
pub(crate) async fn unread(scope: &WorkspaceScope, recipient: &str) -> laravel::Result<u64> {
    scope
        .query::<Notification>()
        .filter(Notification::user_id.eq(recipient) & Notification::is_read.eq(false))
        .count()
        .await
}

/// Set the read state and load the resulting row in the same transaction.
/// A foreign recipient or workspace leaves no row to return.
pub(crate) async fn set_read(
    scope: &WorkspaceScope,
    recipient: &str,
    id: &str,
    read: bool,
) -> laravel::Result<Notification> {
    transaction(async || {
        let own = Notification::user_id.eq(recipient) & Notification::id.eq(id);
        WorkspaceScope::update_matching(
            scope,
            own.clone(),
            ScopedChanges::default()
                .set(Notification::is_read, read)?
                .set(Notification::updated_at, Timestamp::now())?,
        )
        .await?;
        scope
            .query::<Notification>()
            .filter(own)
            .first()
            .await?
            .ok_or_else(|| laravel::abort(404))
    })
    .await
}

/// Mark only the unread rows visible to the command's update statement.
pub(crate) async fn mark_all(scope: &WorkspaceScope, recipient: &str) -> laravel::Result<()> {
    WorkspaceScope::update_matching(
        scope,
        Notification::user_id.eq(recipient) & Notification::is_read.eq(false),
        ScopedChanges::default()
            .set(Notification::is_read, true)?
            .set(Notification::updated_at, Timestamp::now())?,
    )
    .await?;
    Ok(())
}

/// Materialize the initial read state in the event producer's transaction.
pub(crate) async fn insert_notification(
    scope: &WorkspaceScope,
    notice: NewNotification<'_>,
) -> laravel::Result<Notification> {
    let now = Timestamp::now();
    WorkspaceScope::create(
        scope,
        Uuid::new_v4().to_string(),
        (),
        ScopedChanges::default()
            .set(Notification::user_id, notice.recipient)?
            .set(Notification::actor_id, notice.actor.map(str::to_owned))?
            .set(Notification::kind, notice.kind)?
            .set(Notification::title, notice.title)?
            .set(Notification::message, notice.message)?
            .set(
                Notification::action_url,
                notice.action_url.map(str::to_owned),
            )?
            .set(Notification::is_read, false)?
            .set(Notification::created_at, now)?
            .set(Notification::updated_at, now)?,
    )
    .await?
    .ok_or_else(|| laravel::Error::msg("Notification insert returned no row."))
}
