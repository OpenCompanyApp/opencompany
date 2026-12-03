//! Typed persistence adapters for already authorized document and comment mutations.

use laravel::{str::Uuid, time::Timestamp};

use crate::{
    domains::docs::{Create, CreateComment, Edit, EditComment},
    models::workspace_scope::{ScopedChanges, WorkspaceScope},
};

use super::{Comment, Document, Version, comment, document, inserted};

/// Construct the transient representation of a new document. It has no row
/// or event until the VFS publishes its change set through the Docs service.
pub(crate) fn draft_document(
    scope: &WorkspaceScope,
    id: String,
    input: &Create,
    actor: &str,
    revision: String,
) -> Document {
    let now = Timestamp::now();
    Document {
        __connection: Default::default(),
        id,
        workspace_id: scope.id(),
        title: input.title.clone(),
        content: input.content.clone().unwrap_or_default(),
        content_format: input.content_format.as_str().into(),
        author_id: actor.to_owned(),
        parent_id: input.parent_id.clone(),
        is_folder: input.is_folder,
        is_system: false,
        color: input.color.clone(),
        icon: input.icon.clone(),
        created_at: Some(now),
        updated_at: Some(now),
        deleted_at: None,
        deleted_by: None,
        trash_batch_id: None,
        content_token: Some(revision),
    }
}

/// Insert a new record in the selected workspace with its first content token.
pub(crate) async fn insert_document(
    scope: &WorkspaceScope,
    id: String,
    input: Create,
    actor: &str,
    token: String,
) -> laravel::Result<Document> {
    let now = Timestamp::now();
    inserted(
        WorkspaceScope::create(
            scope,
            id,
            (),
            ScopedChanges::default()
                .set(Document::title, input.title)?
                .set(Document::author_id, actor)?
                .set(Document::content, input.content.unwrap_or_default())?
                .set(Document::content_format, input.content_format.as_str())?
                .set(Document::content_token, token)?
                .set(Document::parent_id, input.parent_id)?
                .set(Document::is_folder, input.is_folder)?
                .set(Document::color, input.color)?
                .set(Document::icon, input.icon)?
                .set(Document::created_at, now)?
                .set(Document::updated_at, now)?,
        )
        .await?,
    )
}

/// Apply supplied fields after the domain has checked the parent and base version.
pub(crate) async fn edit_document(
    scope: &WorkspaceScope,
    id: &str,
    input: Edit,
    token: String,
) -> laravel::Result<Document> {
    let mut changes = revision(token)?;
    if let Some(title) = input.title {
        changes = changes.set(Document::title, title)?;
    }
    if let Some(content) = input.content {
        changes = changes.set(Document::content, content.unwrap_or_default())?;
    }
    if let Some(format) = input.content_format {
        changes = changes.set(Document::content_format, format.as_str())?;
    }
    if let Some(parent) = input.parent_id {
        changes = changes.set(Document::parent_id, parent)?;
    }
    if let Some(color) = input.color {
        changes = changes.set(Document::color, color)?;
    }
    if let Some(icon) = input.icon {
        changes = changes.set(Document::icon, icon)?;
    }
    WorkspaceScope::update(scope, id.to_owned(), changes).await?;
    document(scope, id).await
}

/// Store the snapshot's content and format with a fresh current token.
pub(crate) async fn replace_content(
    scope: &WorkspaceScope,
    id: &str,
    snapshot: Version,
    token: String,
) -> laravel::Result<Document> {
    WorkspaceScope::update(
        scope,
        id.to_owned(),
        revision(token)?
            .set(Document::content, snapshot.content)?
            .set(Document::content_format, snapshot.content_format)?,
    )
    .await?;
    document(scope, id).await
}

/// Write both the batch and timestamp together. No batch means restoration.
pub(crate) async fn set_trash(
    scope: &WorkspaceScope,
    id: &str,
    batch: Option<&str>,
    actor: &str,
    now: Timestamp,
    token: String,
) -> laravel::Result<Document> {
    WorkspaceScope::update(
        scope,
        id.to_owned(),
        ScopedChanges::default()
            .set(Document::deleted_at, batch.map(|_| now))?
            .set(Document::deleted_by, batch.map(|_| actor.to_owned()))?
            .set(Document::trash_batch_id, batch.map(str::to_owned))?
            .set(Document::updated_at, now)?
            .set(Document::content_token, token)?,
    )
    .await?;
    document(scope, id).await
}

/// Insert a comment with the author and reply target validated by the domain.
pub(crate) async fn insert_comment(
    scope: &WorkspaceScope,
    doc: &str,
    input: CreateComment,
    actor: &str,
) -> laravel::Result<Comment> {
    let now = Timestamp::now();
    inserted(
        WorkspaceScope::create(
            scope,
            Uuid::new_v4().to_string(),
            doc.to_owned(),
            ScopedChanges::default()
                .set(Comment::author_id, actor)?
                .set(Comment::parent_id, input.parent_id)?
                .set(Comment::content, input.content)?
                .set(Comment::created_at, now)?
                .set(Comment::updated_at, now)?,
        )
        .await?,
    )
}

/// Mutate text or resolution and retain the other fields.
pub(crate) async fn update_comment(
    scope: &WorkspaceScope,
    doc: &str,
    id: &str,
    input: EditComment,
    actor: &str,
) -> laravel::Result<Comment> {
    let now = Timestamp::now();
    let mut changes = ScopedChanges::default().set(Comment::updated_at, now)?;
    if let Some(content) = input.content {
        changes = changes.set(Comment::content, content)?;
    }
    if let Some(resolved) = input.resolved {
        changes = changes
            .set(Comment::resolved, resolved)?
            .set(Comment::resolved_at, resolved.then_some(now))?
            .set(Comment::resolved_by_id, resolved.then(|| actor.to_owned()))?;
    }
    WorkspaceScope::update(scope, id.to_owned(), changes).await?;
    comment(scope, doc, id).await
}

fn revision(token: String) -> laravel::Result<ScopedChanges<Document>> {
    ScopedChanges::default()
        .set(Document::updated_at, Timestamp::now())?
        .set(Document::content_token, token)
}
