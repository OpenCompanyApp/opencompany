//! Workspace Files metadata shared by normal files, chat uploads and Docs.
//! Each placement service checks its resource policy before returning bytes.

mod store;
use laravel::{
    model::{Column, model},
    str::Uuid,
    time::Timestamp,
};
pub use store::WorkspaceFileVersion;
pub(crate) use store::{
    DiskChanges, FileFields, Filters, NewStoredFile, any_trashed, batch_trash, change_disk,
    child_count, children, clear_trash, delete_disk, delete_item, detach, directory_after, disk,
    disk_count, disks, expired, insert_disk, insert_folder, insert_stored, item, items, mark_purge,
    move_item, page_disks, page_files, preset, record_version, rename_trash, replace_storage,
    restore_root, set_content_hash, set_purge_approval, sibling, used_bytes, version, versions,
};

use super::workspace_scope::{Direct, ScopedChanges, ScopedModel, WorkspaceOwned, WorkspaceScope};

/// The file metadata needed by chat. Physical bytes belong to the configured disk.
#[model(table = "workspace_files")]
#[derive(serde::Deserialize, Default)]
pub struct WorkspaceFile {
    pub id: String,
    pub workspace_id: Uuid,
    pub name: String,
    pub parent_id: Option<String>,
    pub description: Option<String>,
    pub workspace_disk_id: Option<String>,
    pub content_hash: Option<String>,
    pub metadata: Option<serde_json::Value>,
    pub trash_batch_id: Option<String>,
    pub deleted_by: Option<String>,
    pub purge_started_at: Option<Timestamp>,
    pub purge_approval_id: Option<String>,
    pub is_folder: bool,
    pub storage_disk: Option<String>,
    pub storage_path: Option<String>,
    pub mime_type: Option<String>,
    pub size: Option<i64>,
    pub owner_id: String,
    pub deleted_at: Option<Timestamp>,
    pub created_at: Option<Timestamp>,
    pub updated_at: Option<Timestamp>,
    /// Access to an attachment upload is mediated by its chat placement.
    pub chat_attachment_only: bool,
    /// A document placement must authorize reads; exclude from general Files views.
    pub document_attachment_only: bool,
}

impl ScopedModel for WorkspaceFile {
    type Owner = Direct;
}

impl WorkspaceOwned for WorkspaceFile {
    const WORKSPACE: Column<Self, Uuid> = Self::workspace_id;
}

/// Metadata for freshly stored bytes. Supply a server-generated disk and path.
pub struct NewFile<'a> {
    pub owner_id: &'a str,
    pub name: &'a str,
    pub mime_type: &'a str,
    pub size: i64,
    pub storage_disk: &'a str,
    pub storage_path: &'a str,
    pub chat_attachment_only: bool,
}

/// Resolve live file metadata inside the workspace. Resource visibility is
/// checked by the caller before any bytes are returned.
pub async fn file(scope: &WorkspaceScope, id: &str) -> laravel::Result<Option<WorkspaceFile>> {
    scope
        .query::<WorkspaceFile>()
        .filter(WorkspaceFile::id.eq(id))
        .filter(WorkspaceFile::deleted_at.is_null())
        .filter(WorkspaceFile::is_folder.eq(false))
        .first()
        .await
}

/// Persist stored bytes as a Files record. The caller owns cleanup on error.
pub async fn insert_file(
    scope: &WorkspaceScope,
    data: NewFile<'_>,
) -> laravel::Result<WorkspaceFile> {
    insert(scope, data, false).await
}

/// Insert a File accessible only through a Docs attachment placement.
pub(crate) async fn insert_document_file(
    scope: &WorkspaceScope,
    data: NewFile<'_>,
) -> laravel::Result<WorkspaceFile> {
    insert(scope, data, true).await
}

async fn insert(
    scope: &WorkspaceScope,
    data: NewFile<'_>,
    document_attachment_only: bool,
) -> laravel::Result<WorkspaceFile> {
    let now = Timestamp::now();
    WorkspaceScope::create(
        scope,
        Uuid::new_v4().to_string(),
        (),
        ScopedChanges::default()
            .set(WorkspaceFile::owner_id, data.owner_id)?
            .set(WorkspaceFile::name, data.name)?
            .set(WorkspaceFile::mime_type, data.mime_type)?
            .set(WorkspaceFile::size, data.size)?
            .set(WorkspaceFile::storage_disk, data.storage_disk)?
            .set(WorkspaceFile::storage_path, data.storage_path)?
            .set(
                WorkspaceFile::chat_attachment_only,
                data.chat_attachment_only,
            )?
            .set(
                WorkspaceFile::document_attachment_only,
                document_attachment_only,
            )?
            .set(WorkspaceFile::created_at, now)?
            .set(WorkspaceFile::updated_at, now)?,
    )
    .await?
    .ok_or_else(|| laravel::Error::msg("Workspace File insert did not return a row."))
}

/// Retain the uploaded bytes in governed Files trash after revoking the placement.
pub(crate) async fn trash_document_file(
    scope: &WorkspaceScope,
    id: &str,
    actor: &str,
) -> laravel::Result<()> {
    let Some(file) = file(scope, id).await? else {
        return Ok(());
    };
    if !file.document_attachment_only {
        return Err(laravel::abort(404));
    }
    let now = Timestamp::now();
    WorkspaceScope::update(
        scope,
        file.id,
        ScopedChanges::default()
            .set(WorkspaceFile::deleted_at, now)?
            .set(WorkspaceFile::updated_at, now)?
            .set(WorkspaceFile::deleted_by, actor)?,
    )
    .await?;
    Ok(())
}

/// Check a live workspace folder grant target without loading file bytes.
pub(crate) async fn folder_exists(scope: &WorkspaceScope, id: &str) -> laravel::Result<bool> {
    scope
        .query::<WorkspaceFile>()
        .filter(WorkspaceFile::id.eq(id))
        .filter(WorkspaceFile::is_folder.eq(true))
        .filter(WorkspaceFile::deleted_at.is_null())
        .exists()
        .await
}

/// List live file folders in display order for the agent grant picker.
pub(crate) async fn folders(scope: &WorkspaceScope) -> laravel::Result<Vec<WorkspaceFile>> {
    scope
        .query::<WorkspaceFile>()
        .filter(WorkspaceFile::is_folder.eq(true))
        .filter(WorkspaceFile::deleted_at.is_null())
        .order_by(WorkspaceFile::name.asc())
        .order_by(WorkspaceFile::id.asc())
        .get()
        .await
}
