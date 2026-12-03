//! Persistence for the document tree and its directly owned child records.

use laravel::{
    model::{Column, model},
    str::Uuid,
    time::Timestamp,
};

mod writes;

pub(crate) use writes::{
    draft_document, edit_document, insert_comment, insert_document, replace_content, set_trash,
    update_comment,
};

use super::{
    global_tables,
    workspace_scope::{
        Direct, OwnedThrough, ScopedChanges, ScopedModel, Through, WorkspaceOwned, WorkspaceScope,
    },
};

/// A document or folder. PHP historically used opaque strings for document IDs.
#[model(table = "documents")]
#[derive(serde::Deserialize)]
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

/// Tree/search projection. Policy and pagination never load document bodies.
#[model(table = "documents")]
#[derive(serde::Deserialize)]
pub struct DocumentHeader {
    pub id: String,
    pub workspace_id: Uuid,
    pub title: String,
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
    pub trash_batch_id: Option<String>,
    pub content_token: Option<String>,
}

impl ScopedModel for DocumentHeader {
    type Owner = Direct;
}

impl WorkspaceOwned for DocumentHeader {
    const WORKSPACE: Column<Self, Uuid> = Self::workspace_id;
}

/// Use the same lightweight shape for live and staged document trees.
pub(crate) fn draft_header(row: &Document) -> DocumentHeader {
    DocumentHeader {
        __connection: Default::default(),
        id: row.id.clone(),
        workspace_id: row.workspace_id,
        title: row.title.clone(),
        content_format: row.content_format.clone(),
        author_id: row.author_id.clone(),
        parent_id: row.parent_id.clone(),
        is_folder: row.is_folder,
        is_system: row.is_system,
        color: row.color.clone(),
        icon: row.icon.clone(),
        created_at: row.created_at,
        updated_at: row.updated_at,
        deleted_at: row.deleted_at,
        trash_batch_id: row.trash_batch_id.clone(),
        content_token: row.content_token.clone(),
    }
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
    pub run_id: Option<String>,
    pub before_version: Option<String>,
    pub after_version: Option<String>,
    pub change_description: Option<String>,
    pub created_at: Option<Timestamp>,
    pub updated_at: Option<Timestamp>,
}

/// Attachment placement. The associated Files record owns new uploads.
#[model(table = "document_attachments")]
pub struct Attachment {
    pub file_id: Option<String>,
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
async fn tree(scope: &WorkspaceScope) -> laravel::Result<Vec<DocumentHeader>> {
    scope
        .query::<DocumentHeader>()
        .order_by(DocumentHeader::id.asc())
        .get()
        .await
}

/// Load sharing restrictions for the scoped graph.
async fn permissions(scope: &WorkspaceScope) -> laravel::Result<Vec<Permission>> {
    scope.query::<Permission>().get().await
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
/// Run attribution and the exact tokens spanning one saved revision.
pub(crate) struct SnapshotRun<'a> {
    pub id: Uuid,
    pub before: String,
    pub after: &'a str,
}

pub(crate) async fn snapshot(
    scope: &WorkspaceScope,
    doc: &Document,
    actor: &str,
    description: Option<&str>,
    run: Option<SnapshotRun<'_>>,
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
                .set(Version::run_id, run.as_ref().map(|run| run.id.to_string()))?
                .set(
                    Version::before_version,
                    run.as_ref().map(|run| run.before.clone()),
                )?
                .set(
                    Version::after_version,
                    run.as_ref().map(|run| run.after.to_owned()),
                )?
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
) -> laravel::Result<(Vec<DocumentHeader>, Vec<Permission>)> {
    inspect(scope, async || {
        Ok((tree(scope).await?, permissions(scope).await?))
    })
    .await
}

/// Keep the visibility check and dependent reads on a single document snapshot.
pub(crate) async fn inspect<T>(
    scope: &WorkspaceScope,
    read: impl AsyncFnOnce() -> laravel::Result<T>,
) -> laravel::Result<T> {
    global_tables::inspect_document_snapshot(scope, read).await
}

/// List attachment placements in stable ID order.
pub(crate) async fn attachments(
    scope: &WorkspaceScope,
    doc: &str,
) -> laravel::Result<Vec<Attachment>> {
    scope
        .query::<Attachment>()
        .filter(Attachment::document_id.eq(doc))
        .order_by(Attachment::id.asc())
        .get()
        .await
}

/// Count a readable document's attachments and comments without loading their contents.
pub(crate) async fn preview_counts(
    scope: &WorkspaceScope,
    doc: &str,
) -> laravel::Result<(u64, u64)> {
    let attachments = scope
        .query::<Attachment>()
        .filter(Attachment::document_id.eq(doc))
        .count()
        .await?;
    let comments = scope
        .query::<Comment>()
        .filter(Comment::document_id.eq(doc))
        .count()
        .await?;
    Ok((attachments, comments))
}

/// Resolve a placement through its actual parent document.
pub(crate) async fn attachment(
    scope: &WorkspaceScope,
    doc: &str,
    id: &str,
) -> laravel::Result<Attachment> {
    found(
        scope
            .query::<Attachment>()
            .filter(Attachment::document_id.eq(doc))
            .filter(Attachment::id.eq(id))
            .first()
            .await?,
    )
}

/// Attach a newly saved Files record to its document inside the same transaction.
pub(crate) async fn attach_file(
    scope: &WorkspaceScope,
    doc: &str,
    file: &super::files::WorkspaceFile,
    path: &str,
) -> laravel::Result<Attachment> {
    let now = Timestamp::now();
    inserted(
        WorkspaceScope::create(
            scope,
            Uuid::new_v4().to_string(),
            doc.to_owned(),
            ScopedChanges::default()
                .set(Attachment::file_id, &file.id)?
                .set(
                    Attachment::filename,
                    path.rsplit('/').next().unwrap_or(&file.id),
                )?
                .set(Attachment::original_name, &file.name)?
                .set(
                    Attachment::mime_type,
                    file.mime_type
                        .as_deref()
                        .unwrap_or("application/octet-stream"),
                )?
                .set(Attachment::size, file.size.unwrap_or_default())?
                .set(Attachment::url, "")?
                .set(Attachment::uploaded_by_id, &file.owner_id)?
                .set(Attachment::created_at, now)?
                .set(Attachment::updated_at, now)?,
        )
        .await?,
    )
}

/// Revoke a placement within the authorized workspace.
pub(crate) async fn delete_attachment(scope: &WorkspaceScope, id: &str) -> laravel::Result<()> {
    WorkspaceScope::delete::<Attachment>(scope, id.to_owned()).await?;
    Ok(())
}

/// Purge a scoped row after the domain checks the whole affected subtree.
pub(crate) async fn purge(scope: &WorkspaceScope, id: &str) -> laravel::Result<()> {
    WorkspaceScope::delete::<Document>(scope, id.to_owned()).await?;
    Ok(())
}

/// Load one full record after the caller has checked its resource policy.
pub(crate) async fn document(scope: &WorkspaceScope, id: &str) -> laravel::Result<Document> {
    found(scope.find::<Document>(id.to_owned()).await?)
}

/// Search matching metadata only, using the workspace query and literal text.
pub(crate) async fn text_matches(
    scope: &WorkspaceScope,
    query: &str,
) -> laravel::Result<Vec<DocumentHeader>> {
    scope
        .query::<DocumentHeader>()
        .filter(DocumentHeader::deleted_at.is_null())
        .filter(DocumentHeader::is_folder.eq(false))
        .filter(DocumentHeader::title.contains(query) | Document::content.contains(query))
        .order_by(DocumentHeader::updated_at.desc())
        .order_by(DocumentHeader::id.asc())
        .get()
        .await
}

/// Load workspace-scoped persisted folder grants for a trusted runtime actor.
pub(crate) async fn folder_grants(
    scope: &WorkspaceScope,
    actor: &str,
) -> laravel::Result<opencompany_authz::facts::Context> {
    global_tables::document_folder_grants(scope, actor).await
}
