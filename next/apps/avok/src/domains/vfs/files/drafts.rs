//! File bytes and placements stay private to the invocation until publication.
//! Frozen bases bind the observed file, source slot and parent version.

use std::collections::BTreeMap;

use laravel::{Result as AppResult, str::Uuid};
use opencompany_authz::policy::ActionClass;
use serde::{Deserialize, Serialize};
use serde_json::json;
use vfs_shell::{LineDiff, ShellError};

use crate::{
    config::files::FileSettings,
    domains::files::{self, StagedObject, Upload},
    models::files::WorkspaceFile,
};

use super::{
    Access, ROOT, denied, file_entry,
    placement::{self, Directory, Placement},
    read_bytes, storage_error, version,
};
use crate::domains::vfs::{
    docs::{apply_patch, plan_anchors},
    mounts::{Changed, Write, WriteMode, domain_error, not_found, not_writable},
};

const MAX_DRAFT_BYTES: usize = 20 * 1024 * 1024;

/// Publication owns all immutable storage objects and keeps their cleanup
/// handles until metadata, history and audit have committed.
#[derive(Default)]
pub(in crate::domains::vfs) struct Drafts {
    by_id: BTreeMap<String, Draft>,
    bytes: usize,
    pub(super) directories: Vec<Directory>,
    pub(super) placements: Vec<Placement>,
}

#[derive(Deserialize, Serialize)]
struct Draft {
    id: String,
    path: String,
    name: String,
    parent: Option<String>,
    parent_version: Option<String>,
    base: Option<Base>,
    bytes: opencompany_render::Bytes,
    mime: String,
    hash: String,
}

#[derive(Deserialize, Serialize)]
struct Base {
    version: String,
    hash: String,
}

impl Draft {
    fn projection(&self, workspace: Uuid, owner: &str) -> WorkspaceFile {
        WorkspaceFile {
            id: self.id.clone(),
            workspace_id: workspace,
            name: self.name.clone(),
            parent_id: self.parent.clone(),
            owner_id: owner.into(),
            mime_type: Some(self.mime.clone()),
            content_hash: Some(self.hash.clone()),
            size: i64::try_from(self.bytes.as_slice().len()).ok(),
            ..Default::default()
        }
    }

    /// Recheck the intended name slot and granted placement before touching
    /// storage, then keep the old immutable object as the prior revision.
    async fn publish(
        self,
        access: &Access<'_, '_>,
        settings: &FileSettings,
        objects: &mut Vec<StagedObject>,
    ) -> AppResult<()> {
        let actor = access.actor;
        let scope = actor.scope();
        let parent = match self.parent.as_deref() {
            Some(id) => {
                let row = access.by_id(id, &self.path).await.map_err(refused)?;
                if !row.is_folder
                    || !access
                        .allows(row.clone(), &self.path)
                        .await
                        .map_err(refused)?
                {
                    return Err(refused(denied(&self.path)));
                }
                if self
                    .parent_version
                    .as_ref()
                    .is_some_and(|base| *base != version(&row))
                {
                    return Err(refused(placement_conflict(&self.path)));
                }
                Some(row)
            }
            None if access.root() => None,
            None => return Err(refused(denied(&self.path))),
        };
        let parent_id = parent.as_ref().map(|row| row.id.as_str());
        let live = access
            .by_name(parent_id, &self.name, &self.path)
            .await
            .map_err(refused)?;
        if let Some(row) = &live
            && !access
                .allows(row.clone(), &self.path)
                .await
                .map_err(refused)?
        {
            return Err(refused(denied(&self.path)));
        }
        let current = live.as_ref().map(version);
        let expected = self.base.as_ref().map(|base| base.version.as_str());
        if current.as_deref() != expected || live.as_ref().is_some_and(|row| row.id != self.id) {
            let diff = if let Some(row) = &live
                && !row.is_folder
            {
                read_bytes(actor, row, &self.path, 64 * 1024)
                    .await
                    .ok()
                    .and_then(|current| diff(&self.path, &current, self.bytes.as_slice()))
            } else {
                None
            };
            return Err(refused(version_conflict(
                &self.path,
                current.as_deref(),
                expected,
                diff,
            )));
        }
        authorize(
            access,
            &self.path,
            live.as_ref().map(|row| row.id.as_str()).or(parent_id),
        )
        .await
        .map_err(refused)?;
        let mut object = None;
        let result = if let Some(base) = &self.base {
            Box::pin(files::stage_replacement(
                scope,
                settings,
                &self.id,
                actor.agent,
                &base.hash,
                self.bytes.as_slice(),
                &mut object,
            ))
            .await
        } else {
            Box::pin(files::upload_as(
                scope,
                settings,
                Upload {
                    owner: actor.agent,
                    name: &self.name,
                    folder: parent_id,
                    disk: parent
                        .as_ref()
                        .and_then(|row| row.workspace_disk_id.as_deref()),
                    mime: &self.mime,
                    bytes: self.bytes.as_slice(),
                },
                &mut object,
                self.id,
            ))
            .await
        };
        objects.extend(object);
        result?;
        Ok(())
    }
}

impl Drafts {
    /// Some(None) explicitly hides a row that was trashed in this invocation.
    pub(super) fn projected(
        &self,
        id: &str,
        workspace: Uuid,
        owner: &str,
    ) -> Option<Option<WorkspaceFile>> {
        if let Some(change) = self.placements.iter().find(|change| change.before.id == id) {
            return Some(change.after.clone());
        }
        if let Some(row) = self.directories.iter().find(|draft| draft.row.id == id) {
            return Some(Some(row.row.clone()));
        }
        self.by_id
            .get(id)
            .map(|draft| Some(draft.projection(workspace, owner)))
    }

    pub(super) fn children(
        &self,
        parent: Option<&str>,
        workspace: Uuid,
        owner: &str,
    ) -> Vec<WorkspaceFile> {
        self.directories
            .iter()
            .map(|draft| draft.row.clone())
            .chain(
                self.by_id
                    .values()
                    .map(|draft| draft.projection(workspace, owner)),
            )
            .chain(
                self.placements
                    .iter()
                    .filter_map(|change| change.after.clone()),
            )
            .filter(|row| row.parent_id.as_deref() == parent)
            .collect()
    }

    pub(super) fn child(
        &self,
        parent: Option<&str>,
        name: &str,
        workspace: Uuid,
        owner: &str,
    ) -> Option<WorkspaceFile> {
        self.children(parent, workspace, owner)
            .into_iter()
            .find(|row| row.name == name)
    }

    pub(super) fn is_new_folder(&self, id: &str) -> bool {
        self.directories.iter().any(|draft| draft.row.id == id)
    }

    pub(super) fn bytes(&self, id: &str, maximum: usize) -> Option<Option<Vec<u8>>> {
        let bytes = self.by_id.get(id)?.bytes.as_slice();
        Some((bytes.len() <= maximum).then(|| bytes.to_vec()))
    }

    pub(super) fn reserve_placement(&self, path: &str) -> Result<(), ShellError> {
        if self.directories.len() + self.placements.len() >= 2048 {
            return Err(ShellError::new(
                "limit_exceeded",
                "Too many staged Files placements.",
                json!({"path":path}),
            ));
        }
        Ok(())
    }

    /// Keep a single live base per file. A later call can use the receipt's
    /// canonical path once an incompatible draft on that file is committed.
    pub(super) fn reserve_live_placement(&self, id: &str, path: &str) -> Result<(), ShellError> {
        self.reserve_placement(path)?;
        if self.projected(id, Uuid::nil(), "").is_some() {
            return Err(ShellError::new(
                "conflict",
                "This file already has a staged change. Commit it before moving or trashing the file.",
                json!({"path":path}),
            ));
        }
        Ok(())
    }

    pub(in crate::domains::vfs) fn prepare(self) -> PreparedFiles {
        PreparedFiles(FrozenFiles::Current {
            writes: self.by_id.into_values().collect(),
            directories: self.directories,
            placements: self.placements,
        })
    }
}

/// Keep old frozen render journals readable across upgrades.
#[derive(Deserialize, Serialize)]
#[serde(transparent)]
pub(in crate::domains::vfs) struct PreparedFiles(FrozenFiles);

#[derive(Deserialize, Serialize)]
#[serde(untagged)]
enum FrozenFiles {
    Current {
        writes: Vec<Draft>,
        directories: Vec<Directory>,
        placements: Vec<Placement>,
    },
    Rendered(Vec<Draft>),
}

impl Default for PreparedFiles {
    fn default() -> Self {
        Self(FrozenFiles::Rendered(Vec::new()))
    }
}

impl PreparedFiles {
    /// Hold the Files lock for every checked placement and byte revision so a
    /// concurrent writer cannot race validation or observe partial metadata.
    pub(in crate::domains::vfs) async fn publish(
        self,
        actor: &super::Binding<'_>,
        objects: &mut Vec<StagedObject>,
    ) -> AppResult<()> {
        let (writes, directories, placements) = match self.0 {
            FrozenFiles::Current {
                writes,
                directories,
                placements,
            } => (writes, directories, placements),
            FrozenFiles::Rendered(writes) => (writes, Vec::new(), Vec::new()),
        };
        if writes.is_empty() && directories.is_empty() && placements.is_empty() {
            return Ok(());
        }
        actor.scope().serialize_workspace("files").await?;
        let settings = laravel::resolve::<FileSettings>().await?;
        let mut access = Access::for_actor(actor, ROOT).await.map_err(refused)?;
        access.overlay = false;
        for directory in directories {
            Box::pin(directory.publish(&access)).await?;
        }
        for draft in writes {
            Box::pin(draft.publish(&access, &settings, objects)).await?;
        }
        for placement in placements {
            Box::pin(placement.publish(&access)).await?;
        }
        Ok(())
    }
}

/// Convert the operation against the currently visible bytes before staging.
/// Append anchors the exact read even when the caller supplied no version.
pub(super) async fn write(
    access: &Access<'_, '_>,
    path: &str,
    relative: &str,
    write: &Write,
) -> Result<Changed, ShellError> {
    let actor = access.actor;
    let (parent, name) = relative
        .rsplit_once('/')
        .map_or((None, relative), |(dir, name)| (Some(dir), name));
    if matches!(name, "" | "by-id" | ".trash" | ".history")
        || relative
            .split('/')
            .any(|part| matches!(part, ".trash" | ".history"))
    {
        return Err(not_writable(path));
    }
    let existing = match access.resolve(relative, path).await {
        Ok(row) if row.is_folder => return Err(not_writable(path)),
        Ok(row) => Some(row),
        Err(error) if error.code == "not_found" => None,
        Err(error) => return Err(error),
    };
    let current = existing.as_ref().map(version);
    let mut detail = json!({});
    let (bytes, explicit_mime, expected, require_existing) = match write {
        Write::Rendered { bytes, mime, base } => {
            if existing
                .as_ref()
                .is_some_and(|row| row.mime_type.as_deref() != Some(mime))
            {
                return Err(ShellError::invalid(
                    "Use a new render path when the media type changes.",
                ));
            }
            (
                bytes.as_slice().to_vec(),
                Some(mime.as_str()),
                base.as_deref(),
                false,
            )
        }
        Write::Content {
            text,
            mode,
            version,
        } => {
            if matches!(mode, WriteMode::Create) && existing.is_some() {
                return Err(already_exists(path));
            }
            if matches!(mode, WriteMode::Overwrite) && existing.is_some() && version.is_none() {
                return Err(ShellError::new(
                    "invalid_request",
                    format!("{path} exists; overwriting it requires its version."),
                    json!({"path":path,"field":"version","hint":"Read it first with vfs_read (limit: 1 is enough) and pass the returned version, or use vfs_edit for targeted changes."}),
                ));
            }
            let mut bytes = if matches!(mode, WriteMode::Append) {
                match &existing {
                    Some(row) => read_bytes(actor, row, path, MAX_DRAFT_BYTES).await?,
                    None => Vec::new(),
                }
            } else {
                Vec::new()
            };
            bytes.extend_from_slice(text.as_bytes());
            let expected = if matches!(mode, WriteMode::Append) && existing.is_none() {
                None
            } else {
                version.as_deref().or(current.as_deref())
            };
            (bytes, None, expected, false)
        }
        Write::Overwrite { bytes, version } => (
            bytes.clone(),
            None,
            version.as_deref().or(current.as_deref()),
            false,
        ),
        Write::Edits {
            version: base,
            edits,
            preview,
        } => {
            let row = existing.as_ref().ok_or_else(|| not_found(path))?;
            let old = read_bytes(actor, row, path, MAX_DRAFT_BYTES).await?;
            let text = std::str::from_utf8(&old).map_err(|_| not_writable(path))?;
            let (new, mut details) = plan_anchors(
                path,
                text,
                current.as_deref().unwrap_or_default(),
                base.as_deref(),
                edits,
            )?;
            if *preview {
                authorize(access, path, Some(&row.id)).await?;
                details["diff"] = json!(diff(path, &old, new.as_bytes()));
                return Ok(Changed {
                    entry: file_entry(path, row),
                    status: "dry_run",
                    detail: details,
                });
            }
            detail = details;
            (new.into_bytes(), None, current.as_deref(), true)
        }
        Write::Patch { source, version } => {
            let row = existing.as_ref().ok_or_else(|| not_found(path))?;
            let old = read_bytes(actor, row, path, MAX_DRAFT_BYTES).await?;
            let text = std::str::from_utf8(&old).map_err(|_| not_writable(path))?;
            (
                apply_patch(path, text, source)?.into_bytes(),
                None,
                version.as_deref().or(current.as_deref()),
                true,
            )
        }
        Write::Touch if existing.is_some() => {
            let row = existing.as_ref().ok_or_else(|| not_found(path))?;
            authorize(access, path, Some(&row.id)).await?;
            return Ok(Changed {
                entry: file_entry(path, row),
                status: "unchanged",
                detail: json!({}),
            });
        }
        Write::Touch | Write::Create if existing.is_none() => (Vec::new(), None, None, false),
        Write::Create => return Err(already_exists(path)),
        Write::Truncate => (Vec::new(), None, current.as_deref(), true),
        _ => return Err(not_writable(path)),
    };
    if require_existing && existing.is_none() {
        return Err(not_found(path));
    }
    if expected != current.as_deref() {
        let diff = match &existing {
            Some(row) => read_bytes(actor, row, path, 64 * 1024)
                .await
                .ok()
                .and_then(|current| diff(path, &current, &bytes)),
            None => None,
        };
        return Err(version_conflict(path, current.as_deref(), expected, diff));
    }
    let settings = laravel::resolve::<FileSettings>()
        .await
        .map_err(|error| domain_error(path, error))?;
    if bytes.len() > settings.max_upload_bytes || bytes.len() > MAX_DRAFT_BYTES {
        return Err(storage_error(path, laravel::abort(413)));
    }

    let (name, parent) = match (&existing, parent) {
        (Some(row), _) => {
            let parent = match row.parent_id.as_deref() {
                Some(id) => Some(access.by_id(id, path).await?),
                None => None,
            };
            (row.name.clone(), parent)
        }
        (None, Some(parent)) => {
            let row = match access.resolve(parent, path).await {
                Err(error) if error.code == "not_found" && explicit_mime.is_none() => {
                    let parent_path = format!("{ROOT}/{parent}");
                    placement::ensure_folder(access, &parent_path, parent).await?;
                    access.resolve(parent, path).await?
                }
                found => found?,
            };
            if !row.is_folder {
                return Err(not_writable(path));
            }
            (name.into(), Some(row))
        }
        (None, None) if access.root() => (name.into(), None),
        (None, None) => return Err(denied(path)),
    };
    files::validate_name(&name).map_err(|error| domain_error(path, error))?;
    let parent_id = parent.as_ref().map(|row| row.id.as_str());
    authorize(
        access,
        path,
        existing.as_ref().map(|row| row.id.as_str()).or(parent_id),
    )
    .await?;
    let hash = files::content_hash(&bytes);
    let prior = existing.as_ref().map(|row| row.id.as_str());
    let base = match &existing {
        Some(row) if !actor.file_drafts.lock().await.by_id.contains_key(&row.id) => {
            if actor
                .file_drafts
                .lock()
                .await
                .placements
                .iter()
                .any(|change| change.before.id == row.id)
            {
                return Err(placement_conflict(path));
            }
            let old = read_bytes(actor, row, path, MAX_DRAFT_BYTES).await?;
            let old_hash = files::content_hash(&old);
            if old_hash == hash {
                return Ok(Changed {
                    entry: file_entry(path, row),
                    status: "unchanged",
                    detail,
                });
            }
            Some(Base {
                version: version(row),
                hash: old_hash,
            })
        }
        _ => None,
    };
    detail["bytes"] = json!(bytes.len());
    let mut journal = actor.file_drafts.lock().await;
    let previous_size = prior
        .and_then(|id| journal.by_id.get(id))
        .map_or(0, |draft| draft.bytes.as_slice().len());
    let next = journal
        .bytes
        .saturating_sub(previous_size)
        .saturating_add(bytes.len());
    if next > MAX_DRAFT_BYTES || journal.by_id.len() >= 2048 {
        return Err(storage_error(path, laravel::abort(413)));
    }
    journal.bytes = next;
    if let Some(draft) = prior.and_then(|id| journal.by_id.get_mut(id)) {
        draft.hash = hash;
        draft.bytes = bytes.into();
        let entry = file_entry(path, &draft.projection(actor.scope().id(), actor.agent));
        return Ok(Changed {
            entry,
            status: "updated",
            detail,
        });
    }
    let draft = Draft {
        id: prior.map_or_else(|| Uuid::new_v4().to_string(), str::to_owned),
        path: path.into(),
        name,
        parent: parent_id.map(str::to_owned),
        parent_version: parent
            .as_ref()
            .filter(|row| !journal.is_new_folder(&row.id))
            .map(version),
        base,
        hash,
        bytes: bytes.into(),
        mime: explicit_mime
            .or_else(|| existing.as_ref().and_then(|row| row.mime_type.as_deref()))
            .unwrap_or("text/plain")
            .into(),
    };
    let entry = file_entry(path, &draft.projection(actor.scope().id(), actor.agent));
    journal.by_id.insert(draft.id.clone(), draft);
    Ok(Changed {
        entry,
        status: if existing.is_some() {
            "updated"
        } else {
            "created"
        },
        detail,
    })
}

pub(super) async fn authorize(
    access: &Access<'_, '_>,
    path: &str,
    subject: Option<&str>,
) -> Result<(), ShellError> {
    let actor = access.actor;
    let facts = actor.editor_facts(path).await?;
    let editor = if access.overlay {
        actor.mount_editor(&facts)
    } else {
        actor.editor(&facts)
    };
    editor
        .authorize(
            subject.map_or_else(|| actor.scope().id().to_string(), str::to_owned),
            ActionClass::ReversibleEdit,
        )
        .map_err(|error| domain_error(path, error))
}

pub(super) fn already_exists(path: &str) -> ShellError {
    ShellError::new(
        "invalid_request",
        format!("Path already exists: {path}"),
        json!({"path":path}),
    )
}

pub(super) fn placement_conflict(path: &str) -> ShellError {
    ShellError::new(
        "conflict",
        "The Files placement changed. Read the current path and retry.",
        json!({"path":path,"diff":{"placement":"changed"}}),
    )
}

fn version_conflict(
    path: &str,
    current: Option<&str>,
    expected: Option<&str>,
    diff: Option<String>,
) -> ShellError {
    ShellError::new(
        "conflict",
        "The file changed. Read it again before writing.",
        json!({"path":path,"current_version":current,"given_version":expected,"diff":diff}),
    )
}

/// Limit a text diff before returning it to the agent. Binary bodies and
/// very large diffs still receive the version conflict and retry guidance.
fn diff(path: &str, before: &[u8], after: &[u8]) -> Option<String> {
    if before.contains(&0) || after.contains(&0) {
        return None;
    }
    let edit = LineDiff::new(before, after, Default::default()).ok()?;
    let bytes = edit.unified(path, path, 3);
    String::from_utf8(bytes)
        .ok()
        .filter(|text| text.len() <= 16 * 1024)
}

pub(super) fn refused(error: ShellError) -> laravel::Error {
    let status = match error.code {
        "permission_denied" => 403,
        "not_found" | "conflict" => 409,
        _ => 422,
    };
    laravel::Error::new(status, error)
}
