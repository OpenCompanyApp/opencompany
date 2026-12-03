//! The shared Files store. Adapters resolve their actor, permissions and path
//! restrictions before invoking mutations. Attachments use placement checks.

pub(crate) mod attachments;
pub mod disks;
pub(crate) mod trash;
mod versions;

pub(crate) use versions::stage_replacement;
pub use versions::{replace_contents, version_contents};
pub(crate) mod projections;

use std::{collections::BTreeSet, future::Future};

use laravel::{
    http::StatusCode,
    storage::{self, Disk},
    str::Uuid,
    validation::InvalidInput,
};
use sha2::{Digest, Sha256};

use crate::{
    config::files::{FileSettings, MAX_UPLOAD_BYTES},
    http::api_v1::{ErrorCode, problem},
    models::{
        files::{self as rows, WorkspaceFile},
        workspace_scope::WorkspaceScope,
    },
};

/// Serialize hierarchy, quota and disk configuration changes in the same scope.
pub(crate) fn mutate<'a, T: Send + 'a, F>(
    scope: &'a WorkspaceScope,
    operation: impl FnOnce() -> F + Send + 'a,
) -> impl Future<Output = laravel::Result<T>> + Send + 'a
where
    F: Future<Output = laravel::Result<T>> + Send + 'a,
{
    WorkspaceScope::transaction(move || mutation_body(scope, operation))
}

fn mutation_body<'a, T, F>(
    scope: &'a WorkspaceScope,
    operation: impl FnOnce() -> F,
) -> futures_util::future::BoxFuture<'a, laravel::Result<T>>
where
    F: Future<Output = laravel::Result<T>> + Send + 'a,
{
    // Construct and box the operation only inside the transaction. Its state
    // can include the SDK's multipart upload even when the disk is local.
    let operation = Box::pin(operation());
    Box::pin(async move {
        scope.serialize_workspace("files").await?;
        operation.await
    })
}

pub(crate) fn invalid(field: &str, message: &str) -> laravel::Error {
    InvalidInput::new().with(field, message).into()
}

pub(crate) fn conflict(message: &str) -> laravel::Error {
    problem(StatusCode::CONFLICT, ErrorCode::Conflict, message)
}

pub(crate) fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.chars().count() <= 255 && !id.contains('\0')
}

/// Validate a metadata name before applying directory semantics.
pub fn validate_name(name: &str) -> laravel::Result<()> {
    if name.trim().is_empty()
        || name.chars().count() > 255
        || matches!(name, "." | "..")
        || name.contains(['/', '\\'])
        || name.chars().any(char::is_control)
    {
        return Err(invalid(
            "name",
            "Supply a valid name of at most 255 characters.",
        ));
    }
    Ok(())
}

/// Resolve a live workspace item, concealing message and document placements.
pub async fn item(
    scope: &WorkspaceScope,
    id: &str,
    folder: Option<bool>,
) -> laravel::Result<WorkspaceFile> {
    if !valid_id(id) {
        return Err(laravel::abort(404));
    }
    rows::item(scope, id, false)
        .await?
        .filter(|row| folder.is_none_or(|folder| folder == row.is_folder))
        .ok_or_else(|| laravel::abort(404))
}

/// Resolve the optional folder and disk in the same tenant before a request can replay.
pub async fn destination(
    scope: &WorkspaceScope,
    folder: Option<&str>,
    disk: Option<&str>,
) -> laravel::Result<()> {
    if let Some(folder) = folder {
        item(scope, folder, Some(true)).await?;
    }
    if let Some(disk) = disk {
        disks::disk(scope, disk).await?;
    }
    Ok(())
}

/// Resolve a strictly relative sequence of Files path segments for a VFS or tool adapter.
pub async fn resolve_path(
    scope: &WorkspaceScope,
    segments: &[&str],
) -> laravel::Result<WorkspaceFile> {
    let (last, parents) = segments.split_last().ok_or_else(|| laravel::abort(404))?;
    let mut parent: Option<WorkspaceFile> = None;
    for segment in parents {
        parent = Some(
            rows::sibling(scope, parent.as_ref().map(|row| row.id.as_str()), segment)
                .await?
                .filter(|row| row.is_folder)
                .ok_or_else(|| laravel::abort(404))?,
        );
    }
    rows::sibling(scope, parent.as_ref().map(|row| row.id.as_str()), last)
        .await?
        .ok_or_else(|| laravel::abort(404))
}

/// Return the immediate children of an authorized Files folder or mount root.
pub async fn directory(
    scope: &WorkspaceScope,
    folder: Option<&str>,
) -> laravel::Result<Vec<WorkspaceFile>> {
    destination(scope, folder, None).await?;
    rows::items(
        scope,
        rows::Filters {
            parent: Some(folder),
            ..Default::default()
        },
        false,
    )
    .await
}

/// Result of ensuring a folder in the workspace's serialized destination slot.
pub struct EnsuredFolder {
    pub row: WorkspaceFile,
    pub created: bool,
}

/// Create one folder or return the existing folder and its creation outcome.
pub async fn create_folder(
    scope: &WorkspaceScope,
    actor: &str,
    name: &str,
    folder: Option<&str>,
    disk: Option<&str>,
) -> laravel::Result<EnsuredFolder> {
    create_folder_at(scope, actor, name, folder, disk, None).await
}

/// A VFS directory draft owns its intended ID. A changed destination slot
/// conflicts instead of silently adopting a directory created by another writer.
pub(crate) async fn create_folder_at(
    scope: &WorkspaceScope,
    actor: &str,
    name: &str,
    folder: Option<&str>,
    disk: Option<&str>,
    id: Option<String>,
) -> laravel::Result<EnsuredFolder> {
    validate_name(name)?;
    mutate(scope, || async {
        destination(scope, folder, disk).await?;
        if let Some(existing) = rows::sibling(scope, folder, name).await? {
            return if existing.is_folder && id.is_none() {
                Ok(EnsuredFolder {
                    row: existing,
                    created: false,
                })
            } else {
                Err(name_conflict())
            };
        }
        let disk = disks::choose(scope, disk).await?;
        let id = id.unwrap_or_else(|| Uuid::new_v4().to_string());
        let row = rows::insert_folder(scope, actor, name, folder, &disk.id, id).await?;
        Ok(EnsuredFolder { row, created: true })
    })
    .await
}

pub(super) fn name_conflict() -> laravel::Error {
    conflict("An item with that name already exists in this folder.")
}

/// Metadata edits distinguish a null destination or description from omission.
#[derive(Default)]
pub struct FilePatch<'a> {
    pub name: Option<&'a str>,
    pub parent: Option<Option<&'a str>>,
    pub description: Option<Option<&'a str>>,
}

/// Validate and serialize rename/move. Storage keys stay stable across moves.
pub async fn update_metadata(
    scope: &WorkspaceScope,
    id: &str,
    patch: FilePatch<'_>,
) -> laravel::Result<WorkspaceFile> {
    if let Some(name) = patch.name {
        validate_name(name)?;
    }
    mutate(scope, || async {
        let row = item(scope, id, None).await?;
        let name = patch.name.unwrap_or(&row.name);
        let parent = patch.parent.unwrap_or(row.parent_id.as_deref());
        let mut ancestor = parent.map(str::to_owned);
        let mut visited = BTreeSet::from([id.to_owned()]);
        while let Some(next) = ancestor {
            if !visited.insert(next.clone()) {
                return Err(invalid("folder_id", "A folder cannot contain itself."));
            }
            ancestor = item(scope, &next, Some(true)).await?.parent_id;
        }
        if rows::sibling(scope, parent, name)
            .await?
            .is_some_and(|candidate| candidate.id != id)
        {
            return Err(name_conflict());
        }
        rows::move_item(
            scope,
            id,
            rows::FileFields {
                name,
                parent,
                description: patch.description,
            },
        )
        .await?;
        item(scope, id, None).await
    })
    .await
}

/// SHA-256 identity of the bytes, used for versions and download capabilities.
pub fn content_hash(content: impl AsRef<[u8]>) -> String {
    hex::encode(Sha256::digest(content))
}

/// Return the framework disk for an already authorized file. Legacy disk names
/// are fixed and there is no fallback to a remote URL stored in metadata.
pub async fn file_disk(
    scope: &WorkspaceScope,
    settings: &FileSettings,
    file: &WorkspaceFile,
) -> laravel::Result<Disk> {
    if file.workspace_id != scope.id() {
        return Err(laravel::abort(404));
    }
    if let Some(disk) = &file.workspace_disk_id {
        return disks::open(settings, &disks::disk(scope, disk).await?);
    }
    match file.storage_disk.as_deref() {
        Some(name @ ("local" | "public" | "attachments" | "s3")) => storage::disk(name),
        _ => Err(laravel::abort(404)),
    }
}

/// Read the object only after its workspace and placement have been authorized.
pub async fn contents(
    scope: &WorkspaceScope,
    settings: &FileSettings,
    file: &WorkspaceFile,
) -> laravel::Result<Vec<u8>> {
    let path = file
        .storage_path
        .as_deref()
        .ok_or_else(|| laravel::abort(404))?;
    object_bytes(scope, settings, file, path).await
}

/// Return only the bytes of an authorized file and enforce a smaller transport
/// budget before allocating the body. Concurrent disk changes must still pass
/// key validation and scope checks.
pub(crate) async fn bounded_contents(
    scope: &WorkspaceScope,
    settings: &FileSettings,
    file: &WorkspaceFile,
    maximum: usize,
) -> laravel::Result<Vec<u8>> {
    let path = file
        .storage_path
        .as_deref()
        .ok_or_else(|| laravel::abort(404))?;
    read_object(scope, settings, file, path, maximum.min(MAX_UPLOAD_BYTES)).await
}

async fn object_bytes(
    scope: &WorkspaceScope,
    settings: &FileSettings,
    file: &WorkspaceFile,
    path: &str,
) -> laravel::Result<Vec<u8>> {
    read_object(scope, settings, file, path, MAX_UPLOAD_BYTES).await
}

async fn read_object(
    scope: &WorkspaceScope,
    settings: &FileSettings,
    file: &WorkspaceFile,
    path: &str,
    maximum: usize,
) -> laravel::Result<Vec<u8>> {
    validate_key(scope, path)?;
    let disk = file_disk(scope, settings, file).await?;
    disk.get_with_limit(path, maximum as u64)
        .await
        .map(|bytes| bytes.to_vec())
        .map_err(|error| {
            if error.downcast_ref::<storage::NotFound>().is_some() {
                laravel::abort(404)
            } else if error.downcast_ref::<storage::TooLarge>().is_some() {
                laravel::abort(413)
            } else {
                storage_failed()
            }
        })
}

// The database locates objects, but a legacy row can never reach into another
// workspace's key prefix even if its path was written before scoped storage.
fn validate_key(scope: &WorkspaceScope, path: &str) -> laravel::Result<()> {
    let prefix = format!("{}/", scope.id());
    if !path.strip_prefix(&prefix).is_some_and(|suffix| {
        suffix
            .split('/')
            .all(|part| !matches!(part, "" | "." | "..") && !part.contains(['\\', '\0']))
    }) {
        return Err(laravel::abort(404));
    }
    Ok(())
}

fn storage_failed() -> laravel::Error {
    laravel::Error::msg("The storage disk could not complete the file operation.")
}

/// Content plus logical destination. The file's owner can be a human or a
/// workspace agent already authorized by the calling adapter.
pub struct Upload<'a> {
    pub owner: &'a str,
    pub folder: Option<&'a str>,
    pub disk: Option<&'a str>,
    pub name: &'a str,
    pub mime: &'a str,
    pub bytes: &'a [u8],
}

/// Object written before a transaction commits. The outer caller retains the
/// path for idempotent cleanup if the response receipt cannot be committed.
pub struct StagedObject {
    disk: Disk,
    path: String,
}

impl StagedObject {
    /// Best-effort cleanup of an object that has no committed metadata.
    pub async fn discard(self) {
        let _ = laravel::storage::Disk::delete(&self.disk, &self.path).await;
    }
}

/// Check configured retention quota under the same lock as the metadata write.
pub(crate) async fn check_quota(
    scope: &WorkspaceScope,
    settings: &FileSettings,
    size: i64,
) -> laravel::Result<()> {
    if rows::used_bytes(scope).await?.saturating_add(size) > settings.workspace_quota_bytes {
        return Err(problem(
            StatusCode::PAYLOAD_TOO_LARGE,
            ErrorCode::PayloadTooLarge,
            "The workspace file quota is full.",
        ));
    }
    Ok(())
}

/// Write new bytes and the first immutable version. The caller must pass the
/// staged object to discard on failure of its containing transaction.
pub async fn upload(
    scope: &WorkspaceScope,
    settings: &FileSettings,
    data: Upload<'_>,
    staged: &mut Option<StagedObject>,
) -> laravel::Result<WorkspaceFile> {
    upload_as(scope, settings, data, staged, Uuid::new_v4().to_string()).await
}

/// Publish a file under the stable ID already assigned to its overlay draft.
pub(crate) async fn upload_as(
    scope: &WorkspaceScope,
    settings: &FileSettings,
    data: Upload<'_>,
    staged: &mut Option<StagedObject>,
    id: String,
) -> laravel::Result<WorkspaceFile> {
    validate_name(data.name)?;
    if data.bytes.len() > settings.max_upload_bytes {
        return Err(problem(
            StatusCode::PAYLOAD_TOO_LARGE,
            ErrorCode::PayloadTooLarge,
            "The file exceeds the installation upload limit.",
        ));
    }
    mutate(scope, || async {
        destination(scope, data.folder, data.disk).await?;
        if rows::sibling(scope, data.folder, data.name)
            .await?
            .is_some()
        {
            return Err(name_conflict());
        }
        let size = i64::try_from(data.bytes.len())
            .map_err(|_| invalid("file", "The file is too large."))?;
        check_quota(scope, settings, size).await?;
        let disk_row = disks::choose(scope, data.disk).await?;
        if disk_row.driver == "public" {
            return Err(invalid("disk_id", "Select a private storage disk."));
        }
        let disk = disks::open(settings, &disk_row)?;
        let path = format!("{}/files/{}", scope.id(), Uuid::new_v4());
        *staged = Some(StagedObject {
            disk: disk.clone(),
            path: path.clone(),
        });
        disk.put(&path, data.bytes.to_vec())
            .await
            .map_err(|_| storage_failed())?;
        let row = rows::insert_stored(
            scope,
            rows::NewStoredFile {
                id,
                owner: data.owner,
                name: data.name,
                parent: data.folder,
                disk: &disk_row,
                key: path,
                mime: data.mime,
                size,
                content_hash: content_hash(data.bytes),
            },
        )
        .await?;
        rows::record_version(scope, &row, 1, &row.owner_id).await?;
        Ok(row)
    })
    .await
}

/// Duplicate an authorized file and create an independent content version.
pub async fn copy(
    scope: &WorkspaceScope,
    settings: &FileSettings,
    source: &str,
    folder: Option<&str>,
    name: Option<&str>,
    staged: &mut Option<StagedObject>,
) -> laravel::Result<WorkspaceFile> {
    mutate(scope, || async {
        let source = item(scope, source, Some(false)).await?;
        let bytes = contents(scope, settings, &source).await?;
        upload(
            scope,
            settings,
            Upload {
                owner: &source.owner_id,
                folder,
                disk: source.workspace_disk_id.as_deref(),
                name: name.unwrap_or(&source.name),
                mime: source
                    .mime_type
                    .as_deref()
                    .unwrap_or("application/octet-stream"),
                bytes: &bytes,
            },
            staged,
        )
        .await
    })
    .await
}

/// Return scoped version metadata only after resolving a live workspace file.
pub async fn versions(
    scope: &WorkspaceScope,
    id: &str,
) -> laravel::Result<Vec<rows::WorkspaceFileVersion>> {
    item(scope, id, Some(false)).await?;
    rows::versions(scope, id).await
}

#[cfg(test)]
mod tests {
    use super::{Uuid, WorkspaceScope, mutation_body};
    use laravel::{config::filesystems::Filesystems, storage::StorageManager};
    use std::{mem::size_of_val, path::Path};

    #[test]
    fn files_transaction_keeps_storage_future_off_the_request_stack() {
        let store = StorageManager::new(&Filesystems::default(), Path::new("."));
        let disk = store.disk("local").unwrap();
        let scope = WorkspaceScope::new(Uuid::new_v4());

        // With the S3 feature the storage future is large even for a local disk.
        // Compare with the pre-fix shape, which captured the whole state inline.
        let storage = async { disk.put("fixture", "bytes").await };
        let inline = async {
            scope.serialize_workspace("files").await?;
            storage.await
        };
        let boxed = mutation_body(&scope, || async { disk.put("fixture", "bytes").await });
        eprintln!(
            "Files storage future inline: {} bytes, boxed transaction: {} bytes",
            size_of_val(&inline),
            size_of_val(&boxed)
        );
        assert!(size_of_val(&boxed) < size_of_val(&inline));
        assert_eq!(size_of_val(&boxed), 2 * size_of_val(&0usize));
    }
}
