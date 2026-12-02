//! Persistence for the document tree and its directly owned child records.

use laravel::{
    db,
    model::{Column, model},
    str::Uuid,
    time::Timestamp,
};

use super::{
    global_tables,
    workspace_scope::{
        Direct, OwnedThrough, ScopedChanges, ScopedModel, Through, WorkspaceOwned, WorkspaceScope,
    },
};

/// A document or folder. PHP historically used opaque strings for document IDs.
#[model(table = "documents")]
pub struct Document {
    pub id: String,
    pub workspace_id: Uuid,
    pub title: String,
    pub content: String,
    pub content_format: String,
    pub author_id: String,
    pub parent_id: Option<String>,
    pub is_folder: bool,
    pub is_system: bool,
    pub color: Option<String>,
    pub icon: Option<String>,
    pub created_at: Option<Timestamp>,
    pub updated_at: Option<Timestamp>,
    pub deleted_at: Option<Timestamp>,
    pub deleted_by: Option<String>,
    pub trash_batch_id: Option<String>,
    pub content_token: Option<String>,
}

impl ScopedModel for Document {
    type Owner = Direct;
}

impl WorkspaceOwned for Document {
    const WORKSPACE: Column<Self, Uuid> = Self::workspace_id;
}

/// A viewer or editor listed on a document or folder.
#[model(table = "document_permissions")]
pub struct Permission {
    pub id: String,
    pub document_id: String,
    pub user_id: String,
    pub role: String,
}

/// A mutable comment, optionally replying to another comment on the same document.
#[model(table = "document_comments")]
pub struct Comment {
    pub id: String,
    pub document_id: String,
    pub author_id: String,
    pub parent_id: Option<String>,
    pub content: String,
    pub resolved: bool,
    pub resolved_by_id: Option<String>,
    pub resolved_at: Option<Timestamp>,
    pub created_at: Option<Timestamp>,
    pub updated_at: Option<Timestamp>,
}

/// An immutable before-image of a document's content and format.
#[model(table = "document_versions")]
pub struct Version {
    pub id: String,
    pub document_id: String,
    pub title: String,
    pub content: String,
    pub content_format: String,
    pub author_id: String,
    pub version_number: i32,
    pub change_description: Option<String>,
    pub created_at: Option<Timestamp>,
    pub updated_at: Option<Timestamp>,
}

/// Attachment placement. The associated Files record owns new uploads.
#[model(table = "document_attachments")]
pub struct Attachment {
    pub id: String,
    pub document_id: String,
    pub filename: String,
    pub original_name: String,
    pub mime_type: String,
    pub size: i64,
    pub url: String,
    pub uploaded_by_id: String,
    pub created_at: Option<Timestamp>,
    pub updated_at: Option<Timestamp>,
}

macro_rules! document_children {
    ($($model:ty),+) => {$(
        impl ScopedModel for $model {
            type Owner = Through<Document>;
        }

        impl OwnedThrough<Document> for $model {
            const PARENT_KEY: Column<Self, String> = Self::document_id;
        }
    )+};
}

document_children!(Permission, Comment, Version, Attachment);

/// Serialize document topology and policy changes with their dependent writes.
/// Both repositories and the event store use the caller's Laravel transaction.
pub(crate) async fn mutate<T>(
    scope: &WorkspaceScope,
    write: impl AsyncFnOnce() -> laravel::Result<T>,
) -> laravel::Result<T> {
    scope.serialize(write).await
}

/// Load the workspace's document graph, including ancestry in trash.
pub(crate) async fn tree(scope: &WorkspaceScope) -> laravel::Result<Vec<Document>> {
    scope
        .query::<Document>()
        .order_by(Document::id.asc())
        .get()
        .await
}

/// Load sharing restrictions for the scoped graph.
pub(crate) async fn permissions(scope: &WorkspaceScope) -> laravel::Result<Vec<Permission>> {
    scope.query::<Permission>().get().await
}

/// Insert a workspace-owned document at an already authorized destination.
pub(crate) async fn insert_document(
    scope: &WorkspaceScope,
    changes: ScopedChanges<Document>,
) -> laravel::Result<Document> {
    inserted(WorkspaceScope::create(scope, Uuid::new_v4().to_string(), (), changes).await?)
}

/// Write columns selected by the domain and reload the row.
pub(crate) async fn update_document(
    scope: &WorkspaceScope,
    id: &str,
    changes: ScopedChanges<Document>,
) -> laravel::Result<Document> {
    WorkspaceScope::update(scope, id.to_owned(), changes).await?;
    found(scope.find::<Document>(id.to_owned()).await?)
}

/// Attach one validated principal and role to a document.
pub(crate) async fn share(
    scope: &WorkspaceScope,
    doc: &str,
    user: &str,
    role: &str,
) -> laravel::Result<()> {
    inserted(
        WorkspaceScope::create::<Permission>(
            scope,
            Uuid::new_v4().to_string(),
            doc.to_owned(),
            ScopedChanges::default()
                .set(Permission::user_id, user)?
                .set(Permission::role, role)?,
        )
        .await?,
    )?;
    Ok(())
}

/// Load snapshots newest first, keeping a stable order for pagination.
pub(crate) async fn versions(scope: &WorkspaceScope, doc: &str) -> laravel::Result<Vec<Version>> {
    scope
        .query::<Version>()
        .filter(Version::document_id.eq(doc))
        .order_by(Version::version_number.desc())
        .order_by(Version::id.desc())
        .get()
        .await
}

/// Resolve a snapshot through its advertised parent, besides workspace scope.
pub(crate) async fn version(
    scope: &WorkspaceScope,
    doc: &str,
    id: &str,
) -> laravel::Result<Version> {
    found(
        scope
            .query::<Version>()
            .filter(Version::document_id.eq(doc))
            .filter(Version::id.eq(id))
            .first()
            .await?,
    )
}

/// Insert the before-image while the caller still owns the mutation lock.
pub(crate) async fn snapshot(
    scope: &WorkspaceScope,
    doc: &Document,
    actor: &str,
    description: Option<&str>,
) -> laravel::Result<()> {
    let latest = scope
        .query::<Version>()
        .filter(Version::document_id.eq(&doc.id))
        .order_by(Version::version_number.desc())
        .first()
        .await?;
    let number = latest
        .map_or(0, |row| row.version_number)
        .checked_add(1)
        .ok_or_else(|| laravel::Error::msg("Document version counter exhausted."))?;
    let now = Timestamp::now();
    inserted(
        WorkspaceScope::create::<Version>(
            scope,
            Uuid::new_v4().to_string(),
            doc.id.clone(),
            ScopedChanges::default()
                .set(Version::title, &doc.title)?
                .set(Version::content, &doc.content)?
                .set(Version::content_format, &doc.content_format)?
                .set(Version::author_id, actor)?
                .set(Version::version_number, number)?
                .set(Version::change_description, description.map(str::to_owned))?
                .set(Version::created_at, now)?
                .set(Version::updated_at, now)?,
        )
        .await?,
    )?;
    Ok(())
}

/// List replies and top-level comments in stable ID order.
pub(crate) async fn comments(scope: &WorkspaceScope, doc: &str) -> laravel::Result<Vec<Comment>> {
    scope
        .query::<Comment>()
        .filter(Comment::document_id.eq(doc))
        .order_by(Comment::id.asc())
        .get()
        .await
}

/// Resolve a comment only through its actual parent document.
pub(crate) async fn comment(
    scope: &WorkspaceScope,
    doc: &str,
    id: &str,
) -> laravel::Result<Comment> {
    found(
        scope
            .query::<Comment>()
            .filter(Comment::document_id.eq(doc))
            .filter(Comment::id.eq(id))
            .first()
            .await?,
    )
}

/// Create a comment after the domain has checked the reply target and its policy.
pub(crate) async fn insert_comment(
    scope: &WorkspaceScope,
    doc: &str,
    changes: ScopedChanges<Comment>,
) -> laravel::Result<Comment> {
    inserted(
        WorkspaceScope::create(scope, Uuid::new_v4().to_string(), doc.to_owned(), changes).await?,
    )
}

/// Update an already authorized comment.
pub(crate) async fn update_comment(
    scope: &WorkspaceScope,
    doc: &str,
    id: &str,
    changes: ScopedChanges<Comment>,
) -> laravel::Result<Comment> {
    WorkspaceScope::update(scope, id.to_owned(), changes).await?;
    comment(scope, doc, id).await
}

/// Remove an already authorized comment and let the existing reply FK apply.
pub(crate) async fn delete_comment(scope: &WorkspaceScope, id: &str) -> laravel::Result<()> {
    WorkspaceScope::delete::<Comment>(scope, id.to_owned()).await?;
    Ok(())
}

pub(super) fn found<T>(result: Option<T>) -> laravel::Result<T> {
    result.ok_or_else(|| laravel::abort(404))
}

fn inserted<T>(result: Option<T>) -> laravel::Result<T> {
    result.ok_or_else(|| laravel::Error::msg("The scoped Docs insert did not return a row."))
}

/// Resolve consistent scoped rows and permissions while document writes wait.
pub(crate) async fn graph(
    scope: &WorkspaceScope,
) -> laravel::Result<(Vec<Document>, Vec<Permission>)> {
    db::transaction(async move |_| {
        global_tables::lock_document_snapshot(scope).await?;
        Ok((tree(scope).await?, permissions(scope).await?))
    })
    .await
}

/// Keep the visibility check and dependent reads on a single document snapshot.
pub(crate) async fn inspect<T>(
    scope: &WorkspaceScope,
    read: impl AsyncFnOnce() -> laravel::Result<T>,
) -> laravel::Result<T> {
    db::transaction(async move |_| {
        global_tables::lock_document_snapshot(scope).await?;
        read().await
    })
    .await
}
