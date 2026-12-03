//! Version-aware content writes used by the VFS and file tools.

use base64::{Engine as _, engine::general_purpose::STANDARD};
use laravel::{http::StatusCode, str::Uuid};

use crate::{
    config::files::FileSettings,
    http::api_v1::{ErrorCode, problem},
    models::{
        files::{self as rows, WorkspaceFile},
        workspace_scope::WorkspaceScope,
    },
};

use super::{
    StagedObject, check_quota, content_hash, file_disk, item, mutate, object_bytes, storage_failed,
};

/// Read a version after resolving the live File under the caller's authority.
/// Historical PHP UTF-8 and base64 payloads are interpreted alongside
/// object-backed versions. Unknown or absent versions return a concealed 404.
pub async fn version_contents(
    scope: &WorkspaceScope,
    settings: &FileSettings,
    id: &str,
    number: i32,
) -> laravel::Result<Vec<u8>> {
    let file = item(scope, id, Some(false)).await?;
    let version = rows::version(scope, id, number)
        .await?
        .ok_or_else(|| laravel::abort(404))?;
    match version.encoding.as_str() {
        "utf8" => Ok(version.content.into_bytes()),
        "base64" => STANDARD
            .decode(version.content)
            .map_err(|_| storage_failed()),
        "storage" => object_bytes(scope, settings, &file, &version.content).await,
        _ => Err(laravel::abort(404)),
    }
}

/// Replace bytes through a compare-and-swap on the current SHA-256 hash. Preserve
/// the former object as a version and compensate a failed metadata transaction.
/// The caller has already checked its scoped write policy and any path grants.
pub async fn replace_contents(
    scope: &WorkspaceScope,
    settings: &FileSettings,
    id: &str,
    actor: &str,
    expected_hash: &str,
    bytes: &[u8],
) -> laravel::Result<WorkspaceFile> {
    let mut staged = None;
    let result = stage_replacement(
        scope,
        settings,
        id,
        actor,
        expected_hash,
        bytes,
        &mut staged,
    )
    .await;
    if result.is_err()
        && let Some(object) = staged
    {
        object.discard().await;
    }
    result
}

/// Stage a replacement inside the caller's publication transaction. The
/// caller retains the new immutable object for cleanup on outer rollback.
pub(crate) async fn stage_replacement(
    scope: &WorkspaceScope,
    settings: &FileSettings,
    id: &str,
    actor: &str,
    expected_hash: &str,
    bytes: &[u8],
    staged: &mut Option<StagedObject>,
) -> laravel::Result<WorkspaceFile> {
    if bytes.len() > settings.max_upload_bytes {
        return Err(problem(
            StatusCode::PAYLOAD_TOO_LARGE,
            ErrorCode::PayloadTooLarge,
            "The file exceeds the installation upload limit.",
        ));
    }
    mutate(scope, || async {
        let mut current = item(scope, id, Some(false)).await?;
        let path = current
            .storage_path
            .as_deref()
            .ok_or_else(|| laravel::abort(404))?;
        let disk = file_disk(scope, settings, &current).await?;
        // Never set new bytes on a legacy public disk.
        if current.storage_disk.as_deref() == Some("public") {
            return Err(super::conflict(
                "Copy this file to private storage before replacing its content.",
            ));
        }
        let old = object_bytes(scope, settings, &current, path).await?;
        let old_hash = content_hash(&old);
        if expected_hash != old_hash {
            return Err(problem(
                StatusCode::PRECONDITION_FAILED,
                ErrorCode::PreconditionFailed,
                "The file content has changed.",
            ));
        }
        let hash = content_hash(bytes);
        if hash == old_hash {
            return Ok(current);
        }

        let size = i64::try_from(bytes.len()).map_err(|_| storage_failed())?;
        check_quota(scope, settings, size).await?;
        let history = rows::versions(scope, id).await?;
        let mut number = history
            .first()
            .map_or(0, |row| row.version_number)
            .saturating_add(1);
        // Existing PHP files may have no immutable object-backed version for
        // their current location. Snapshot it exactly once under the same lock.
        if !history
            .iter()
            .any(|row| row.encoding == "storage" && row.content == path)
        {
            current.content_hash = Some(old_hash);
            current.size = Some(i64::try_from(old.len()).map_err(|_| storage_failed())?);
            rows::record_version(scope, &current, number, &current.owner_id).await?;
            number = number.saturating_add(1);
        }
        let new_path = format!("{}/files/{}", scope.id(), Uuid::new_v4());
        *staged = Some(StagedObject {
            disk: disk.clone(),
            path: new_path.clone(),
        });
        disk.put(&new_path, bytes.to_vec())
            .await
            .map_err(|_| storage_failed())?;
        rows::replace_storage(scope, id, new_path, size, hash).await?;
        let file = item(scope, id, Some(false)).await?;
        rows::record_version(scope, &file, number, actor).await?;
        Ok(file)
    })
    .await
}
