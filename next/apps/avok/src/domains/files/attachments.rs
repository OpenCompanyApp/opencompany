//! Attachment placement adapters use the same private store, quota and versions.

use laravel::{http::UploadedFile, storage, str::Uuid};

use crate::{
    config::files::FileSettings,
    models::{
        files::{self as rows, NewFile, WorkspaceFile},
        workspace_scope::WorkspaceScope,
    },
};

use super::{
    StagedObject, check_quota, content_hash, invalid, mutate, storage_failed, validate_name,
};

/// The only surface through which an attachment may be retrieved.
#[derive(Clone, Copy)]
pub(crate) enum Placement {
    Message,
    Document,
}

/// Create a private attachment inside its already authorized placement
/// transaction. The placement caller discards the staged bytes on rollback.
pub(crate) async fn stage(
    scope: &WorkspaceScope,
    settings: &FileSettings,
    owner: &str,
    placement: Placement,
    upload: &UploadedFile,
    staged: &mut Option<StagedObject>,
) -> laravel::Result<WorkspaceFile> {
    let size = i64::try_from(upload.size())
        .ok()
        .filter(|_| upload.size() <= settings.max_upload_bytes as u64)
        .ok_or_else(|| invalid("file", "The file exceeds the installation upload limit."))?;
    let name = upload.client_name();
    let name = if validate_name(name).is_ok() {
        name
    } else {
        "attachment"
    };
    let mime = upload
        .content_type()
        .filter(|value| value.len() <= 255)
        .unwrap_or("application/octet-stream");
    mutate(scope, || async {
        check_quota(scope, settings, size).await?;
        let bytes = upload.bytes().await?;
        let hash = content_hash(&bytes);
        let path = format!("{}/files/{}", scope.id(), Uuid::new_v4());
        let disk = storage::disk("local")?;
        *staged = Some(StagedObject {
            disk: disk.clone(),
            path: path.clone(),
        });
        disk.put(&path, bytes).await.map_err(|_| storage_failed())?;
        let data = NewFile {
            owner_id: owner,
            name,
            mime_type: mime,
            size,
            storage_disk: "local",
            storage_path: &path,
            chat_attachment_only: matches!(placement, Placement::Message),
        };
        let row = match placement {
            Placement::Message => rows::insert_file(scope, data).await?,
            Placement::Document => rows::insert_document_file(scope, data).await?,
        };
        rows::set_content_hash(scope, &row.id, hash).await?;
        let row = rows::file(scope, &row.id)
            .await?
            .ok_or_else(|| laravel::abort(404))?;
        rows::record_version(scope, &row, 1, &row.owner_id).await?;
        Ok(row)
    })
    .await
}

/// Resolve legacy placement bytes without trusting a persisted filesystem choice.
/// New uploads use the shared local store; older PHP uploads may have been
/// moved into the private attachments disk during the PHP staging period.
pub(crate) async fn legacy_disk(
    scope: &WorkspaceScope,
    placement: Placement,
    path: &str,
    recorded: &str,
) -> laravel::Result<String> {
    let namespace = match placement {
        Placement::Message => "message-attachments",
        Placement::Document => "document-attachments",
    };
    let prefix = format!("{}/{namespace}/", scope.id());
    if let Some(name) = path.strip_prefix(&prefix) {
        validate_name(name).map_err(|_| laravel::abort(404))?;
        if storage::disk("attachments")?
            .exists(path)
            .await
            .map_err(|_| storage_failed())?
        {
            return Ok("attachments".to_owned());
        }
    }
    match recorded {
        "local" | "public" | "attachments" => Ok(recorded.to_owned()),
        _ => Err(laravel::abort(404)),
    }
}
