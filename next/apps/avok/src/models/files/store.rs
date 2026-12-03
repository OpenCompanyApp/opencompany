//! Scoped metadata, content versions and internal hierarchy transactions.

use super::WorkspaceFile;
use crate::models::{
    tables_lists_page::{Page, PageRequest, page_by},
    workspace_scope::{
        Direct, ScopedChanges, ScopedModel, ScopedQuery, WorkspaceOwned, WorkspaceScope,
    },
    workspaces::WorkspaceDisk,
};
use laravel::{
    model::{Column, model},
    str::Uuid,
    time::Timestamp,
};

/// Durable content version. The composite foreign key keeps files and versions in the same workspace.
#[model(table = "workspace_file_versions")]
pub struct WorkspaceFileVersion {
    pub id: Uuid,
    pub workspace_id: Uuid,
    pub workspace_file_id: String,
    pub version_number: i32,
    pub name: String,
    pub content: String,
    pub encoding: String,
    pub content_hash: String,
    pub size: i64,
    pub author_id: Option<String>,
    pub created_at: Option<Timestamp>,
    pub updated_at: Option<Timestamp>,
}
impl ScopedModel for WorkspaceFileVersion {
    type Owner = Direct;
}
impl WorkspaceOwned for WorkspaceFileVersion {
    const WORKSPACE: Column<Self, Uuid> = Self::workspace_id;
}

/// Resolve a private File or folder that is available to the workspace Files surface.
pub(crate) async fn item(
    scope: &WorkspaceScope,
    id: &str,
    deleted: bool,
) -> laravel::Result<Option<WorkspaceFile>> {
    list_query(scope, deleted)
        .filter(WorkspaceFile::id.eq(id))
        .first()
        .await
}

fn list_query(
    scope: &WorkspaceScope,
    deleted: bool,
) -> crate::models::workspace_scope::ScopedQuery<WorkspaceFile> {
    let query = scope
        .query::<WorkspaceFile>()
        .filter(WorkspaceFile::chat_attachment_only.eq(false))
        .filter(WorkspaceFile::document_attachment_only.eq(false));
    query.filter(if deleted {
        WorkspaceFile::deleted_at.is_not_null()
    } else {
        WorkspaceFile::deleted_at.is_null()
    })
}

/// A directory selector can distinguish browsing root from searching the workspace.
#[derive(Default)]
pub(crate) struct Filters<'a> {
    pub parent: Option<Option<&'a str>>,
    pub disk: Option<&'a str>,
    pub folder: Option<bool>,
    pub search: Option<&'a str>,
    pub mime: Option<&'a str>,
}

fn filtered_query(
    scope: &WorkspaceScope,
    filters: Filters<'_>,
    deleted: bool,
) -> ScopedQuery<WorkspaceFile> {
    let mut query = list_query(scope, deleted);
    if let Some(parent) = filters.parent {
        query = query.filter(WorkspaceFile::parent_id.eq(parent.map(str::to_owned)));
    }
    if let Some(disk) = filters.disk {
        query = query.filter(WorkspaceFile::workspace_disk_id.eq(disk));
    }
    if let Some(folder) = filters.folder {
        query = query.filter(WorkspaceFile::is_folder.eq(folder));
    }
    if let Some(search) = filters.search {
        let pattern = format!("%{search}%");
        query = query.filter(
            WorkspaceFile::name.like_case_sensitive(&pattern)
                | WorkspaceFile::description.like_case_sensitive(&pattern),
        );
    }
    if let Some(mime) = filters.mime {
        query = query.filter(WorkspaceFile::mime_type.like_case_sensitive(format!("{mime}%")));
    }
    query
}

/// Fetch a tenant's visible directory or workspace search result for a VFS listing.
pub(crate) async fn items(
    scope: &WorkspaceScope,
    filters: Filters<'_>,
    deleted: bool,
) -> laravel::Result<Vec<WorkspaceFile>> {
    filtered_query(scope, filters, deleted)
        .order_by(WorkspaceFile::id.asc())
        .get()
        .await
}

/// Read a bounded set of live children. The mount still applies its grant
/// filter before returning entries or opening any object.
pub(crate) async fn directory_after(
    scope: &WorkspaceScope,
    parent: Option<&str>,
    after: Option<&str>,
    limit: u64,
) -> laravel::Result<Vec<WorkspaceFile>> {
    let query = filtered_query(
        scope,
        Filters {
            parent: Some(parent),
            ..Default::default()
        },
        false,
    );
    let query = if let Some(after) = after {
        query.filter(WorkspaceFile::id.gt(after))
    } else {
        query
    };
    query
        .order_by(WorkspaceFile::id.asc())
        .limit(limit)
        .get()
        .await
}

/// Return only the visible page and its neighboring cursors.
pub(crate) async fn page_files(
    scope: &WorkspaceScope,
    filters: Filters<'_>,
    request: PageRequest<String, String>,
) -> laravel::Result<Page<WorkspaceFile>> {
    let id = WorkspaceFile::id.expr();
    page_by(
        filtered_query(scope, filters, false),
        request,
        id.clone(),
        id,
        false,
        |row| (Some(row.id.clone()), row.id.clone()),
    )
    .await
}

/// Return only the requested page of disks visible in the tenant.
pub(crate) async fn page_disks(
    scope: &WorkspaceScope,
    request: PageRequest<String, String>,
) -> laravel::Result<Page<WorkspaceDisk>> {
    let id = WorkspaceDisk::id.expr();
    page_by(
        scope.query::<WorkspaceDisk>(),
        request,
        id.clone(),
        id,
        false,
        |row| (Some(row.id.clone()), row.id.clone()),
    )
    .await
}

/// Return only live Files children, excluding private attachment placements.
pub(crate) async fn child_count(scope: &WorkspaceScope, folder: &str) -> laravel::Result<u64> {
    list_query(scope, false)
        .filter(WorkspaceFile::parent_id.eq(folder))
        .count()
        .await
}

/// Reserve a sibling name within the active hierarchy transaction.
pub(crate) async fn sibling(
    scope: &WorkspaceScope,
    parent: Option<&str>,
    name: &str,
) -> laravel::Result<Option<WorkspaceFile>> {
    list_query(scope, false)
        .filter(WorkspaceFile::parent_id.eq(parent.map(str::to_owned)))
        .filter(WorkspaceFile::name.eq(name))
        .first()
        .await
}

/// Return all children, including independent trash batches, for cascade checks.
pub(crate) async fn children(
    scope: &WorkspaceScope,
    parent: &str,
) -> laravel::Result<Vec<WorkspaceFile>> {
    scope
        .query::<WorkspaceFile>()
        .filter(WorkspaceFile::parent_id.eq(parent))
        .get()
        .await
}

/// List configured disks within the authorized workspace.
pub(crate) async fn disks(scope: &WorkspaceScope) -> laravel::Result<Vec<WorkspaceDisk>> {
    scope
        .query::<WorkspaceDisk>()
        .order_by(WorkspaceDisk::id.asc())
        .get()
        .await
}

/// Count a disk's files, optionally including trash that still owns bytes.
pub(crate) async fn disk_count(
    scope: &WorkspaceScope,
    id: &str,
    include_trash: bool,
) -> laravel::Result<u64> {
    let query = scope
        .query::<WorkspaceFile>()
        .filter(WorkspaceFile::workspace_disk_id.eq(id));
    if include_trash {
        query.count().await
    } else {
        query
            .filter(WorkspaceFile::deleted_at.is_null())
            .count()
            .await
    }
}

/// Sum current and retained historical object bytes under the mutation lock.
pub(crate) async fn used_bytes(scope: &WorkspaceScope) -> laravel::Result<i64> {
    super::super::global_tables::file_storage_bytes(scope).await
}

/// Add a new metadata record. Caller has validated the slot and disk under lock.
async fn insert_item(
    scope: &WorkspaceScope,
    id: String,
    changes: ScopedChanges<WorkspaceFile>,
) -> laravel::Result<WorkspaceFile> {
    let now = Timestamp::now();
    WorkspaceScope::create(
        scope,
        id,
        (),
        changes
            .set(WorkspaceFile::created_at, now)?
            .set(WorkspaceFile::updated_at, now)?,
    )
    .await?
    .ok_or_else(|| laravel::Error::msg("File insert did not return a row."))
}

/// Store an immutable content version pointing at bytes in the file's disk.
/// Existing PHP inline version content remains readable through the same model.
pub(crate) async fn record_version(
    scope: &WorkspaceScope,
    item: &WorkspaceFile,
    version: i32,
    author: &str,
) -> laravel::Result<()> {
    let path = item
        .storage_path
        .as_deref()
        .ok_or_else(|| laravel::Error::msg("A file version requires stored bytes."))?;
    let hash = item
        .content_hash
        .as_deref()
        .ok_or_else(|| laravel::Error::msg("A file version requires a content hash."))?;
    let now = Timestamp::now();
    WorkspaceScope::create(
        scope,
        Uuid::new_v4(),
        (),
        ScopedChanges::default()
            .set(WorkspaceFileVersion::workspace_file_id, &item.id)?
            .set(WorkspaceFileVersion::version_number, version)?
            .set(WorkspaceFileVersion::name, &item.name)?
            .set(WorkspaceFileVersion::content, path)?
            .set(WorkspaceFileVersion::encoding, "storage")?
            .set(WorkspaceFileVersion::content_hash, hash)?
            .set(WorkspaceFileVersion::size, item.size.unwrap_or_default())?
            .set(WorkspaceFileVersion::author_id, author)?
            .set(WorkspaceFileVersion::created_at, now)?
            .set(WorkspaceFileVersion::updated_at, now)?,
    )
    .await?;
    Ok(())
}

/// Load only versions belonging to a scoped file.
pub(crate) async fn versions(
    scope: &WorkspaceScope,
    item: &str,
) -> laravel::Result<Vec<WorkspaceFileVersion>> {
    scope
        .query::<WorkspaceFileVersion>()
        .filter(WorkspaceFileVersion::workspace_file_id.eq(item))
        .order_by(WorkspaceFileVersion::version_number.desc())
        .get()
        .await
}

/// Apply changes to one file inside the workspace.
async fn change_item(
    scope: &WorkspaceScope,
    id: &str,
    changes: ScopedChanges<WorkspaceFile>,
) -> laravel::Result<()> {
    if WorkspaceScope::update(scope, id.to_owned(), changes).await? == 0 {
        return Err(laravel::abort(404));
    }
    Ok(())
}

/// Purge one scoped row after its storage objects have been removed.
pub(crate) async fn delete_item(scope: &WorkspaceScope, id: &str) -> laravel::Result<()> {
    WorkspaceScope::delete::<WorkspaceFile>(scope, id.to_owned()).await?;
    Ok(())
}

/// Select a disk by authorized workspace and ID.
pub(crate) async fn disk(
    scope: &WorkspaceScope,
    id: &str,
) -> laravel::Result<Option<WorkspaceDisk>> {
    scope.find(id.to_owned()).await
}

/// Validated public disk fields plus an already encrypted configuration.
#[derive(Default)]
pub(crate) struct DiskChanges<'a> {
    pub name: Option<&'a str>,
    pub driver: Option<&'a str>,
    pub config: Option<String>,
    pub enabled: Option<bool>,
    pub is_default: Option<bool>,
}

impl DiskChanges<'_> {
    fn changes(self) -> laravel::Result<ScopedChanges<WorkspaceDisk>> {
        let mut changes =
            ScopedChanges::default().set(WorkspaceDisk::updated_at, Timestamp::now())?;
        if let Some(value) = self.name {
            changes = changes.set(WorkspaceDisk::name, value)?;
        }
        if let Some(value) = self.driver {
            changes = changes.set(WorkspaceDisk::driver, value)?;
        }
        if let Some(value) = self.config {
            changes = changes.set(WorkspaceDisk::config, value)?;
        }
        if let Some(value) = self.enabled {
            changes = changes.set(WorkspaceDisk::enabled, value)?;
        }
        if let Some(value) = self.is_default {
            changes = changes.set(WorkspaceDisk::is_default, value)?;
        }
        Ok(changes)
    }
}

/// Create one disk in a serialized workspace transition.
pub(crate) async fn insert_disk(
    scope: &WorkspaceScope,
    changes: DiskChanges<'_>,
) -> laravel::Result<WorkspaceDisk> {
    WorkspaceScope::create(
        scope,
        Uuid::new_v4().to_string(),
        (),
        changes
            .changes()?
            .set(WorkspaceDisk::created_at, Timestamp::now())?,
    )
    .await?
    .ok_or_else(|| laravel::Error::msg("Storage disk insert did not return a row."))
}

/// Mutate the disk owned by this workspace.
pub(crate) async fn change_disk(
    scope: &WorkspaceScope,
    id: &str,
    changes: DiskChanges<'_>,
) -> laravel::Result<()> {
    if WorkspaceScope::update(scope, id.to_owned(), changes.changes()?).await? == 0 {
        return Err(laravel::abort(404));
    }
    Ok(())
}

/// Delete a scoped disk after checking references.
pub(crate) async fn delete_disk(scope: &WorkspaceScope, id: &str) -> laravel::Result<()> {
    WorkspaceScope::delete::<WorkspaceDisk>(scope, id.to_owned()).await?;
    Ok(())
}

/// Store one validated folder slot. The domain owns idempotent slot selection.
pub(crate) async fn insert_folder(
    scope: &WorkspaceScope,
    actor: &str,
    name: &str,
    parent: Option<&str>,
    disk: &str,
) -> laravel::Result<WorkspaceFile> {
    insert_item(
        scope,
        Uuid::new_v4().to_string(),
        ScopedChanges::default()
            .set(WorkspaceFile::name, name)?
            .set(WorkspaceFile::owner_id, actor)?
            .set(WorkspaceFile::is_folder, true)?
            .set(WorkspaceFile::parent_id, parent.map(str::to_owned))?
            .set(WorkspaceFile::workspace_disk_id, disk)?,
    )
    .await
}

/// Private bytes that have already been written using a server-generated key.
pub(crate) struct NewStoredFile<'a> {
    pub id: String,
    pub owner: &'a str,
    pub name: &'a str,
    pub parent: Option<&'a str>,
    pub disk: &'a WorkspaceDisk,
    pub key: String,
    pub mime: &'a str,
    pub size: i64,
    pub content_hash: String,
}

/// Register written bytes as one workspace File.
pub(crate) async fn insert_stored(
    scope: &WorkspaceScope,
    file: NewStoredFile<'_>,
) -> laravel::Result<WorkspaceFile> {
    insert_item(
        scope,
        file.id,
        ScopedChanges::default()
            .set(WorkspaceFile::owner_id, file.owner)?
            .set(WorkspaceFile::name, file.name)?
            .set(WorkspaceFile::parent_id, file.parent.map(str::to_owned))?
            .set(WorkspaceFile::workspace_disk_id, &file.disk.id)?
            .set(WorkspaceFile::storage_disk, &file.disk.driver)?
            .set(WorkspaceFile::storage_path, file.key)?
            .set(WorkspaceFile::mime_type, file.mime)?
            .set(WorkspaceFile::size, file.size)?
            .set(WorkspaceFile::content_hash, file.content_hash)?,
    )
    .await
}

/// A validated file metadata change.
pub(crate) struct FileFields<'a> {
    pub name: &'a str,
    pub parent: Option<&'a str>,
    pub description: Option<Option<&'a str>>,
}

/// Update metadata after the domain validates ancestry and the destination.
pub(crate) async fn move_item(
    scope: &WorkspaceScope,
    id: &str,
    file: FileFields<'_>,
) -> laravel::Result<()> {
    let mut changes = ScopedChanges::default()
        .set(WorkspaceFile::name, file.name)?
        .set(WorkspaceFile::parent_id, file.parent.map(str::to_owned))?
        .set(WorkspaceFile::updated_at, Timestamp::now())?;
    if let Some(description) = file.description {
        changes = changes.set(WorkspaceFile::description, description.map(str::to_owned))?;
    }
    change_item(scope, id, changes).await
}

/// Assign a SHA-256 hash to just-staged attachment metadata.
pub(crate) async fn set_content_hash(
    scope: &WorkspaceScope,
    id: &str,
    hash: String,
) -> laravel::Result<()> {
    change_item(
        scope,
        id,
        ScopedChanges::default().set(WorkspaceFile::content_hash, hash)?,
    )
    .await
}

/// Store the original root slot in trash metadata and free its sibling name.
pub(crate) async fn rename_trash(
    scope: &WorkspaceScope,
    id: &str,
    name: &str,
    metadata: serde_json::Value,
) -> laravel::Result<()> {
    change_item(
        scope,
        id,
        ScopedChanges::default()
            .set(WorkspaceFile::name, name)?
            .set(WorkspaceFile::metadata, Some(metadata))?,
    )
    .await
}

/// Stamp the same deletion and batch identity on each live descendant.
pub(crate) async fn batch_trash(
    scope: &WorkspaceScope,
    id: &str,
    actor: &str,
    batch: &str,
    now: Timestamp,
) -> laravel::Result<()> {
    change_item(
        scope,
        id,
        ScopedChanges::default()
            .set(WorkspaceFile::deleted_at, now)?
            .set(WorkspaceFile::deleted_by, actor)?
            .set(WorkspaceFile::trash_batch_id, batch)?,
    )
    .await
}

/// Restore root slot and metadata before clearing the batch deletion state.
pub(crate) async fn restore_root(
    scope: &WorkspaceScope,
    id: &str,
    name: &str,
    parent: Option<String>,
    metadata: Option<serde_json::Value>,
) -> laravel::Result<()> {
    change_item(
        scope,
        id,
        ScopedChanges::default()
            .set(WorkspaceFile::name, name)?
            .set(WorkspaceFile::parent_id, parent)?
            .set(WorkspaceFile::metadata, metadata)?,
    )
    .await
}

/// Clear the deletion flags in one already validated trash batch.
pub(crate) async fn clear_trash(scope: &WorkspaceScope, id: &str) -> laravel::Result<()> {
    change_item(
        scope,
        id,
        ScopedChanges::default()
            .set(WorkspaceFile::deleted_at, None::<Timestamp>)?
            .set(WorkspaceFile::deleted_by, None::<String>)?
            .set(WorkspaceFile::trash_batch_id, None::<String>)?
            .set(WorkspaceFile::purge_approval_id, None::<String>)?,
    )
    .await
}

/// Detach an independent batch before deleting a parent cascade.
pub(crate) async fn detach(scope: &WorkspaceScope, id: &str) -> laravel::Result<()> {
    change_item(
        scope,
        id,
        ScopedChanges::default().set(WorkspaceFile::parent_id, None::<String>)?,
    )
    .await
}

/// Pin the Work approval to this visit to Files trash.
pub(crate) async fn set_purge_approval(
    scope: &WorkspaceScope,
    id: &str,
    approval: Option<&str>,
) -> laravel::Result<()> {
    change_item(
        scope,
        id,
        ScopedChanges::default().set(
            WorkspaceFile::purge_approval_id,
            approval.map(str::to_owned),
        )?,
    )
    .await
}

/// Persist a non-restorable marker before beginning a purge of disk bytes.
pub(crate) async fn mark_purge(scope: &WorkspaceScope, id: &str) -> laravel::Result<()> {
    change_item(
        scope,
        id,
        ScopedChanges::default().set(WorkspaceFile::purge_started_at, Timestamp::now())?,
    )
    .await
}

/// Resolve a version only when it belongs to the file already checked by the caller.
pub(crate) async fn version(
    scope: &WorkspaceScope,
    file: &str,
    number: i32,
) -> laravel::Result<Option<WorkspaceFileVersion>> {
    scope
        .query::<WorkspaceFileVersion>()
        .filter(WorkspaceFileVersion::workspace_file_id.eq(file))
        .filter(WorkspaceFileVersion::version_number.eq(number))
        .first()
        .await
}

/// Atomically select the newly staged key while leaving previous version objects intact.
pub(crate) async fn replace_storage(
    scope: &WorkspaceScope,
    id: &str,
    path: String,
    size: i64,
    hash: String,
) -> laravel::Result<()> {
    change_item(
        scope,
        id,
        ScopedChanges::default()
            .set(WorkspaceFile::storage_path, path)?
            .set(WorkspaceFile::size, size)?
            .set(WorkspaceFile::content_hash, hash)?
            .set(WorkspaceFile::updated_at, Timestamp::now())?,
    )
    .await
}

/// Fetch a batch of expired trash candidates for the trusted retention command.
pub(crate) async fn expired(
    cutoff: Timestamp,
    after: &str,
) -> laravel::Result<Vec<(Uuid, String)>> {
    super::super::global_tables::expired_files(cutoff, after).await
}

/// Recheck the tenant's effective preset during the claim transaction.
pub(crate) async fn preset(
    scope: &WorkspaceScope,
) -> laravel::Result<opencompany_authz::policy::Preset> {
    Ok(super::super::global_tables::scoped_workspace_policy(scope)
        .await?
        .preset)
}

/// Retention can see revoked attachment rows; interactive Files never exposes them.
pub(crate) async fn any_trashed(
    scope: &WorkspaceScope,
    id: &str,
) -> laravel::Result<Option<WorkspaceFile>> {
    scope
        .query::<WorkspaceFile>()
        .filter(WorkspaceFile::id.eq(id))
        .filter(WorkspaceFile::deleted_at.is_not_null())
        .first()
        .await
}
