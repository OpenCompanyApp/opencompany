//! Stage uploads in the workspace Files store and resolve them through chat ACLs.

use laravel::http::UploadedFile;

use crate::{
    config::files::FileSettings,
    domains::files::attachments::{self, Placement},
    models::{
        chat::{self, Attachment},
        files::{self, WorkspaceFile},
    },
};

use super::{ChatAccess, access::require_id, not_found};

/// Shared upload cap used by the ClientConfig contract and PHP chat v1.
pub const CHAT_UPLOAD_LIMIT: u64 = crate::config::files::MAX_UPLOAD_BYTES as u64;

/// Persist one upload after post authorization. Recheck under lock before
/// committing metadata. If anything fails, remove the unreferenced bytes.
pub async fn stage_upload(
    access: &ChatAccess<'_>,
    channel_id: &str,
    upload: &UploadedFile,
    settings: &FileSettings,
) -> laravel::Result<(Attachment, WorkspaceFile)> {
    access.require_channel_post(channel_id).await?;
    let scope = access.scope();
    let mut staged = None;
    let result = chat::transaction(|| async {
        let (_, facts) = access.lock_readable(channel_id).await?;
        access.require_post(channel_id, facts)?;
        let file = attachments::stage(
            scope,
            settings,
            access.actor_id(),
            Placement::Message,
            upload,
            &mut staged,
        )
        .await?;
        let attachment = chat::stage_attachment(scope, channel_id, &file.id)
            .await?
            .ok_or_else(not_found)?;
        Ok((attachment, file))
    })
    .await;
    if result.is_err()
        && let Some(object) = staged
    {
        object.discard().await;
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
