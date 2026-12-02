//! Workspace Files metadata shared by normal files and chat uploads.
//! Chat resolves the attachment and its channel before calling this repository.

use laravel::{
    model::{Column, model},
    str::Uuid,
    time::Timestamp,
};

use super::workspace_scope::{Direct, ScopedChanges, ScopedModel, WorkspaceOwned, WorkspaceScope};

/// The file metadata needed by chat. Physical bytes belong to the configured disk.
#[model(table = "workspace_files")]
pub struct WorkspaceFile {
    pub id: String,
    pub workspace_id: Uuid,
    pub name: String,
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
            .set(WorkspaceFile::created_at, now)?
            .set(WorkspaceFile::updated_at, now)?,
    )
    .await?
    .ok_or_else(|| laravel::Error::msg("Workspace File insert did not return a row."))
}
