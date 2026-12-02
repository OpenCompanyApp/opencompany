//! Stage uploads in the workspace Files store and resolve them through chat ACLs.

use laravel::{http::UploadedFile, storage};

use crate::models::{
    chat::{self, Attachment},
    files::{self, NewFile, WorkspaceFile},
};

use super::{ChatAccess, access::require_id, invalid, not_found};

/// Shared upload cap used by the ClientConfig contract and PHP chat v1.
pub const CHAT_UPLOAD_LIMIT: u64 = 100 * 1024 * 1024;

/// Persist one upload after post authorization. Recheck under lock before
/// committing metadata. If anything fails, remove the unreferenced bytes.
pub async fn stage_upload(
    access: &ChatAccess<'_>,
    channel_id: &str,
    upload: &UploadedFile,
) -> laravel::Result<(Attachment, WorkspaceFile)> {
    if upload.size() > CHAT_UPLOAD_LIMIT {
        return Err(invalid("file", "The file must be at most 100 MiB."));
    }
    access.require_channel_post(channel_id).await?;
    let scope = access.scope();
    let disk = storage::disk("local")?;
    let path = upload
        .store(format!("{}/files", scope.id()))
        .disk("local")
        .await?;
    let name: String = upload
        .client_name()
        .chars()
        .filter(|character| !character.is_control())
        .take(255)
        .collect();
    let name = if name.is_empty() || matches!(name.as_str(), "." | "..") {
        "attachment"
    } else {
        &name
    };
    let size =
        i64::try_from(upload.size()).map_err(|_| invalid("file", "The file is too large."))?;

    let result = chat::transaction(|| async {
        let (_, facts) = access.lock_readable(channel_id).await?;
        access.require_post(channel_id, facts)?;
        let file = files::insert_file(
            scope,
            NewFile {
                owner_id: access.actor_id(),
                name,
                size,
                mime_type: upload.content_type().unwrap_or("application/octet-stream"),
                storage_disk: "local",
                storage_path: &path,
                chat_attachment_only: true,
            },
        )
        .await?;
        let attachment = chat::stage_attachment(scope, channel_id, &file.id)
            .await?
            .ok_or_else(not_found)?;
        Ok((attachment, file))
    })
    .await;
    if result.is_err() {
        laravel::storage::Disk::delete(&disk, &path).await?;
    }
    result
}

/// Active channel access governs every download. A staged upload additionally
/// requires ownership. Trashed messages revoke access through their link.
pub async fn resolve_attachment(
    access: &ChatAccess<'_>,
    channel_id: &str,
    attachment_id: &str,
) -> laravel::Result<WorkspaceFile> {
    access.readable_channel(channel_id).await?;
    require_id(attachment_id)?;
    let scope = access.scope();
    let attachment = chat::attachment(scope, channel_id, attachment_id)
        .await?
        .ok_or_else(not_found)?;
    let file = files::file(scope, &attachment.file_id)
        .await?
        .ok_or_else(not_found)?;
    if let Some(message_id) = &attachment.message_id {
        chat::message(scope, channel_id, message_id)
            .await?
            .ok_or_else(not_found)?;
    } else if file.owner_id != access.actor_id() {
        return Err(not_found());
    }
    Ok(file)
}
