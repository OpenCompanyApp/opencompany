//! Frozen Files hierarchy operations. Path grants apply to both source and
//! destination. The Files lock protects slot checks and metadata publication.

use laravel::{Result as AppResult, str::Uuid};
use serde::{Deserialize, Serialize};
use serde_json::json;
use vfs_shell::ShellError;

use crate::{
    domains::files::{self, FilePatch, trash},
    models::files::WorkspaceFile,
};

use super::{Access, ROOT, canonical, denied, drafts, file_entry, reachable_name, version};
use crate::domains::vfs::mounts::{Changed, domain_error, not_found, not_writable};

/// Missing folders get a stable ID for subsequent reads and writes in the set.
#[derive(Deserialize, Serialize)]
pub(in crate::domains::vfs) struct Directory {
    pub row: WorkspaceFile,
    parent_version: Option<String>,
    path: String,
}

impl Directory {
    pub(super) async fn publish(self, access: &Access<'_, '_>) -> AppResult<()> {
        let scope = access.actor.scope();
        let parent = self.row.parent_id.as_deref();
        require_parent(access, parent, &self.path)
            .await
            .map_err(drafts::refused)?;
        validate_parent(access, parent, self.parent_version.as_deref(), &self.path).await?;
        drafts::authorize(access, &self.path, parent)
            .await
            .map_err(drafts::refused)?;
        Box::pin(files::create_folder_at(
            scope,
            access.actor.agent,
            &self.row.name,
            parent,
            self.row.workspace_disk_id.as_deref(),
            Some(self.row.id),
        ))
        .await?;
        Ok(())
    }
}

/// A metadata change keeps the source identity and both folder observations.
#[derive(Deserialize, Serialize)]
pub(in crate::domains::vfs) struct Placement {
    pub before: WorkspaceFile,
    pub after: Option<WorkspaceFile>,
    source: String,
    destination: Option<String>,
    parent_version: Option<String>,
    descendants: Vec<(String, String)>,
    #[serde(default)]
    ancestors: Vec<(String, String)>,
}

impl Placement {
    /// Resolve current identities and rights under the Files lock before
    /// comparing the frozen base or performing any metadata mutation.
    pub(super) async fn publish(self, access: &Access<'_, '_>) -> AppResult<()> {
        let actor = access.actor;
        let scope = actor.scope();
        let live = access
            .by_id(&self.before.id, &self.source)
            .await
            .map_err(drafts::refused)?;
        if !access
            .allows(live.clone(), &self.source)
            .await
            .map_err(drafts::refused)?
        {
            return Err(drafts::refused(denied(&self.source)));
        }
        drafts::authorize(access, &self.source, Some(&live.id))
            .await
            .map_err(drafts::refused)?;
        let current = snapshot(access, &live, &self.source)
            .await
            .map_err(drafts::refused)?;
        if version(&live) != version(&self.before) || current != self.descendants {
            return Err(drafts::refused(drafts::placement_conflict(&self.source)));
        }
        for (id, base) in &self.ancestors {
            validate_parent(access, Some(id), Some(base), &self.source).await?;
        }
        let Some(after) = self.after else {
            return Box::pin(trash::move_to_trash_as_agent(
                scope,
                &actor.events,
                actor.agent,
                &live.id,
            ))
            .await;
        };
        let destination = self.destination.as_deref().unwrap_or(&self.source);
        let parent = after.parent_id.as_deref();
        require_parent(access, parent, destination)
            .await
            .map_err(drafts::refused)?;
        validate_parent(access, parent, self.parent_version.as_deref(), destination).await?;
        drafts::authorize(access, destination, parent)
            .await
            .map_err(drafts::refused)?;
        Box::pin(files::update_metadata(
            scope,
            &after.id,
            FilePatch {
                name: Some(&after.name),
                parent: Some(parent),
                ..Default::default()
            },
        ))
        .await?;
        Ok(())
    }
}

async fn require_parent(
    access: &Access<'_, '_>,
    parent: Option<&str>,
    path: &str,
) -> Result<Option<WorkspaceFile>, ShellError> {
    if let Some(id) = parent {
        let row = access.by_id(id, path).await?;
        if !row.is_folder || !access.allows(row.clone(), path).await? {
            return Err(denied(path));
        }
        Ok(Some(row))
    } else if access.root() {
        Ok(None)
    } else {
        Err(denied(path))
    }
}

async fn validate_parent(
    access: &Access<'_, '_>,
    parent: Option<&str>,
    base: Option<&str>,
    path: &str,
) -> AppResult<()> {
    if let (Some(parent), Some(base)) = (parent, base) {
        let live = access.by_id(parent, path).await.map_err(drafts::refused)?;
        if version(&live) != base {
            return Err(drafts::refused(drafts::placement_conflict(path)));
        }
    }
    Ok(())
}

/// Create missing folders privately after checking the nearest live ancestor.
/// Each directory's publication checks the slot again under the Files lock.
pub(super) async fn ensure_folder(
    access: &Access<'_, '_>,
    path: &str,
    relative: &str,
) -> Result<Changed, ShellError> {
    let actor = access.actor;
    let mut segments = relative.split('/').peekable();
    let mut parent = None;
    let mut prefix = ROOT.to_owned();
    if segments.peek() == Some(&"by-id") {
        segments.next();
        let id = segments.next().ok_or_else(|| not_found(path))?;
        parent = Some(access.by_id(id, path).await?);
        prefix = canonical(id);
    }
    let mut created = false;
    for name in segments {
        if !reachable_name(name) || matches!(name, ".trash" | ".history") {
            return Err(not_writable(path));
        }
        let parent_id = parent.as_ref().map(|row| row.id.as_str());
        prefix.push('/');
        prefix.push_str(name);
        if let Some(row) = access.by_name(parent_id, name, path).await? {
            if !row.is_folder {
                return Err(not_writable(path));
            }
            parent = Some(row);
            continue;
        }
        require_parent(access, parent_id, path).await?;
        drafts::authorize(access, path, parent_id).await?;
        files::validate_name(name).map_err(|error| domain_error(path, error))?;
        let row = WorkspaceFile {
            id: Uuid::new_v4().to_string(),
            workspace_id: actor.scope().id(),
            name: name.into(),
            parent_id: parent_id.map(str::to_owned),
            is_folder: true,
            workspace_disk_id: parent
                .as_ref()
                .and_then(|row| row.workspace_disk_id.clone()),
            owner_id: actor.agent.into(),
            ..Default::default()
        };
        let mut journal = actor.file_drafts.lock().await;
        journal.reserve_placement(path)?;
        let parent_version = parent
            .as_ref()
            .filter(|row| !journal.is_new_folder(&row.id))
            .map(version);
        journal.directories.push(Directory {
            row: row.clone(),
            parent_version,
            path: prefix.clone(),
        });
        parent = Some(row);
        created = true;
    }
    let row = parent.ok_or_else(|| not_writable(path))?;
    if !access.allows(row.clone(), path).await? {
        return Err(denied(path));
    }
    Ok(Changed {
        entry: file_entry(path, &row),
        status: if created { "created" } else { "unchanged" },
        detail: json!({}),
    })
}

/// All descendants must be inside the granted subtree. A later membership
/// change also invalidates the plan before the entire folder can be trashed.
async fn snapshot(
    access: &Access<'_, '_>,
    row: &WorkspaceFile,
    path: &str,
) -> Result<Vec<(String, String)>, ShellError> {
    let mut result = Vec::new();
    if row.is_folder {
        for child in trash::live_tree(access.actor.scope(), row.clone())
            .await
            .map_err(|error| domain_error(path, error))?
        {
            if !access.allows(child.clone(), path).await? {
                return Err(denied(path));
            }
            result.push((child.id.clone(), version(&child)));
        }
        result.sort_unstable();
    }
    Ok(result)
}

/// Resolve a live source and an empty destination slot, or a destination
/// folder that retains the source name. A move preserves storage identity.
pub(super) async fn rename(
    access: &Access<'_, '_>,
    path: &str,
    relative: &str,
    destination: &str,
) -> Result<Changed, ShellError> {
    let actor = access.actor;
    let before = access.resolve(relative, path).await?;
    let target = if destination == ROOT {
        ""
    } else {
        destination
            .strip_prefix("/files/")
            .ok_or_else(|| not_writable(destination))?
    };
    let (parent, name, into_directory) = match access.resolve(target, destination).await {
        Ok(row) if row.id == before.id => {
            return Ok(Changed {
                entry: file_entry(path, &before),
                status: "unchanged",
                detail: json!({}),
            });
        }
        Ok(row) if row.is_folder => (Some(row), before.name.clone(), true),
        Ok(_) => return Err(drafts::already_exists(destination)),
        Err(error) if error.code == "not_found" => match target.rsplit_once('/') {
            Some((parent, name)) => (
                Some(access.resolve(parent, destination).await?),
                name.into(),
                false,
            ),
            None if target.is_empty() => (None, before.name.clone(), true),
            None => (None, target.into(), false),
        },
        Err(error) => return Err(error),
    };
    if matches!(name.as_str(), "by-id" | ".trash" | ".history") {
        return Err(not_writable(destination));
    }
    files::validate_name(&name).map_err(|error| domain_error(destination, error))?;
    let parent_id = parent.as_ref().map(|row| row.id.as_str());
    require_parent(access, parent_id, destination).await?;
    if let Some(found) = access.by_name(parent_id, &name, destination).await? {
        if found.id == before.id {
            return Ok(Changed {
                entry: file_entry(path, &before),
                status: "unchanged",
                detail: json!({}),
            });
        }
        return Err(drafts::already_exists(destination));
    }
    // A folder cannot move into itself, including through a canonical alias.
    let mut ancestors = Vec::new();
    let mut next = parent.clone();
    while let Some(row) = next {
        if row.id == before.id || ancestors.len() == 128 {
            return Err(not_writable(destination));
        }
        ancestors.push((row.id.clone(), version(&row)));
        next = match row.parent_id {
            Some(id) => Some(access.by_id(&id, destination).await?),
            None => None,
        };
    }
    drafts::authorize(access, path, Some(&before.id)).await?;
    drafts::authorize(access, destination, parent_id).await?;
    let descendants = snapshot(access, &before, path).await?;
    let mut after = before.clone();
    after.name = name;
    after.parent_id = parent_id.map(str::to_owned);
    let output_path = if into_directory {
        format!("{destination}/{}", after.name)
    } else {
        destination.into()
    };
    let mut journal = actor.file_drafts.lock().await;
    journal.reserve_live_placement(&before.id, path)?;
    journal.placements.push(Placement {
        before,
        after: Some(after.clone()),
        source: path.into(),
        destination: Some(output_path.clone()),
        parent_version: parent.as_ref().map(version),
        descendants,
        ancestors,
    });
    Ok(Changed {
        entry: file_entry(&output_path, &after),
        status: "moved",
        detail: json!({}),
    })
}

/// Trash is a reversible domain operation; the journal never deletes bytes.
pub(super) async fn trash(
    access: &Access<'_, '_>,
    path: &str,
    relative: &str,
    recursive: bool,
) -> Result<Changed, ShellError> {
    let actor = access.actor;
    let before = access.resolve(relative, path).await?;
    actor.require_domain_tool("delete_file", path).await?;
    drafts::authorize(access, path, Some(&before.id)).await?;
    let descendants = snapshot(access, &before, path).await?;
    if !recursive && descendants.len() > 1 {
        return Err(ShellError::invalid(
            "Set recursive=true to move a non-empty folder to trash.",
        ));
    }
    let mut journal = actor.file_drafts.lock().await;
    journal.reserve_live_placement(&before.id, path)?;
    let canonical = format!("/files/.trash/{}", before.id);
    let mut entry = file_entry(path, &before);
    entry.canonical_path = Some(canonical.clone());
    let count = descendants.len().max(1);
    entry.version = None;
    journal.placements.push(Placement {
        before,
        after: None,
        source: path.into(),
        destination: None,
        parent_version: None,
        descendants,
        ancestors: Vec::new(),
    });
    Ok(Changed {
        entry,
        status: "trashed",
        detail: json!({
            "trashed": count, "restore_hint": format!("Restore {canonical} through Files trash."),
        }),
    })
}
