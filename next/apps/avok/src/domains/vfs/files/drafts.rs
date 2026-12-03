//! Rendered outputs stay private to the shell until change-set publication.
//! The journal binds the first name slot, parent and content version.

use std::collections::BTreeMap;

use laravel::{Result as AppResult, str::Uuid};
use opencompany_authz::policy::ActionClass;
use serde::{Deserialize, Serialize};
use serde_json::json;
use vfs_shell::{Entry, FileKind, ShellError};

use crate::{
    config::files::FileSettings,
    domains::files::{self, StagedObject, Upload},
    models::files::WorkspaceFile,
};

use super::{Access, canonical, denied, file_entry, read_bytes, storage_error, version};
use crate::domains::vfs::{
    Binding,
    mounts::{Changed, domain_error, entry, not_writable},
};

const MAX_DRAFT_BYTES: usize = 20 * 1024 * 1024;

/// Only the ordinary VFS change-set publisher may consume these drafts.
#[derive(Default)]
pub(in crate::domains::vfs) struct Drafts {
    by_id: BTreeMap<String, Draft>,
    bytes: usize,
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

struct Slot {
    existing: Option<WorkspaceFile>,
    parent: Option<WorkspaceFile>,
    name: String,
}

impl Slot {
    /// Resolve scope and authorization before reading a destination version.
    async fn resolve(
        access: &Access<'_, '_>,
        path: &str,
        relative: &str,
    ) -> Result<Self, ShellError> {
        let scope = access.actor.scope();
        let existing = match access.resolve(relative, path).await {
            Ok(row) if row.is_folder => return Err(not_writable(path)),
            Ok(row) => Some(row),
            Err(error) if error.code == "not_found" => None,
            Err(error) => return Err(error),
        };
        let (parent, name) = if let Some(row) = &existing {
            let parent = match row.parent_id.as_deref() {
                Some(id) => Some(
                    files::item(scope, id, Some(true))
                        .await
                        .map_err(|e| domain_error(path, e))?,
                ),
                None => None,
            };
            (parent, row.name.clone())
        } else if let Some((parent, name)) = relative.rsplit_once('/') {
            let parent = access.resolve(parent, path).await?;
            if !parent.is_folder {
                return Err(not_writable(path));
            }
            (Some(parent), name.to_owned())
        } else {
            if !access.root() || relative == "by-id" {
                return Err(denied(path));
            }
            (None, relative.to_owned())
        };
        files::validate_name(&name).map_err(|error| domain_error(path, error))?;
        Ok(Self {
            existing,
            parent,
            name,
        })
    }

    fn parent_id(&self) -> Option<&str> {
        self.parent.as_ref().map(|row| row.id.as_str())
    }
}

impl Draft {
    fn entry(&self, path: &str) -> Entry {
        let mut item = entry(path, FileKind::File);
        item.canonical_path = Some(canonical(&self.id));
        item.size = Some(self.bytes.as_slice().len());
        item.version = Some(self.hash.clone());
        item.metadata
            .insert("backend_type".into(), json!("workspace_file"));
        item.metadata.insert("backend_id".into(), json!(self.id));
        item
    }
}

impl Drafts {
    fn at(&self, path: &str) -> Option<&Draft> {
        self.by_id
            .values()
            .find(|draft| draft.path == path || canonical(&draft.id) == path)
    }

    pub(super) fn virtual_file(
        &self,
        path: &str,
        workspace: Uuid,
        owner: &str,
    ) -> Option<WorkspaceFile> {
        let draft = self.at(path)?;
        Some(WorkspaceFile {
            id: draft.id.clone(),
            workspace_id: workspace,
            name: draft.name.clone(),
            parent_id: draft.parent.clone(),
            content_hash: Some(draft.hash.clone()),
            mime_type: Some(draft.mime.clone()),
            owner_id: owner.into(),
            size: i64::try_from(draft.bytes.as_slice().len()).ok(),
            ..Default::default()
        })
    }

    pub(super) fn new_files(&self, workspace: Uuid, owner: &str) -> Vec<WorkspaceFile> {
        self.by_id
            .values()
            .filter(|draft| draft.base.is_none())
            .filter_map(|draft| self.virtual_file(&draft.path, workspace, owner))
            .collect()
    }

    pub(super) fn bytes(&self, id: &str, maximum: usize) -> Option<Option<Vec<u8>>> {
        let draft = self.by_id.get(id)?;
        let bytes = draft.bytes.as_slice();
        Some((bytes.len() <= maximum).then(|| bytes.to_vec()))
    }

    pub(super) fn listing(&self, path: &str, parent: Option<&str>) -> Vec<(String, Entry)> {
        self.by_id
            .values()
            .filter(|draft| draft.parent.as_deref() == parent)
            .map(|draft| {
                let child = if path == super::ALIASES {
                    canonical(&draft.id)
                } else {
                    format!("{path}/{}", draft.name)
                };
                (draft.id.clone(), draft.entry(&child))
            })
            .collect()
    }

    /// Consume the shell view. Only the staged bytes and their original
    /// observations travel in the encrypted approval journal.
    pub(in crate::domains::vfs) fn prepare(self) -> PreparedFiles {
        PreparedFiles(self.by_id.into_values().collect())
    }
}

/// Frozen file writes. Replay checks these bases under the Files lock and
/// uses the captured bytes from the original invocation.
#[derive(Default, Deserialize, Serialize)]
pub(in crate::domains::vfs) struct PreparedFiles(Vec<Draft>);

impl PreparedFiles {
    /// The caller holds the Files lock inside the workspace transaction. Keep
    /// new immutable objects for compensation if any later metadata or audit
    /// step rolls the transaction back.
    pub(in crate::domains::vfs) async fn publish(
        self,
        actor: &Binding<'_>,
        objects: &mut Vec<StagedObject>,
    ) -> AppResult<()> {
        if self.0.is_empty() {
            return Ok(());
        }
        actor.scope().serialize_workspace("files").await?;
        let settings = laravel::resolve::<FileSettings>().await?;
        let access = Access::for_actor(actor, super::ROOT)
            .await
            .map_err(refused)?;
        for draft in self.0 {
            let relative = draft
                .path
                .strip_prefix("/files/")
                .ok_or_else(|| laravel::abort(409))?;
            let slot = Slot::resolve(&access, &draft.path, relative)
                .await
                .map_err(|error| {
                    if matches!(error.code, "not_found" | "not_writable") {
                        stale(&draft.path)
                    } else {
                        refused(error)
                    }
                })?;
            let changed = slot.parent_id() != draft.parent.as_deref()
                || slot.parent.as_ref().map(version) != draft.parent_version
                || slot.name != draft.name
                || match (&draft.base, &slot.existing) {
                    (None, None) => false,
                    (Some(base), Some(row)) => row.id != draft.id || version(row) != base.version,
                    _ => true,
                };
            if changed {
                return Err(stale(&draft.path));
            }
            authorize(
                &access,
                &draft.path,
                slot.existing
                    .as_ref()
                    .map(|row| row.id.as_str())
                    .or(slot.parent_id()),
                false,
            )
            .await
            .map_err(refused)?;
            let mut object = None;
            let result = if let Some(base) = &draft.base {
                Box::pin(files::stage_replacement(
                    actor.scope(),
                    &settings,
                    &draft.id,
                    actor.agent,
                    &base.hash,
                    draft.bytes.as_slice(),
                    &mut object,
                ))
                .await
            } else {
                Box::pin(files::upload_as(
                    actor.scope(),
                    &settings,
                    Upload {
                        owner: actor.agent,
                        name: &draft.name,
                        folder: draft.parent.as_deref(),
                        disk: slot
                            .parent
                            .as_ref()
                            .and_then(|row| row.workspace_disk_id.as_deref()),
                        mime: &draft.mime,
                        bytes: draft.bytes.as_slice(),
                    },
                    &mut object,
                    draft.id,
                ))
                .await
            };
            objects.extend(object);
            result?;
        }
        Ok(())
    }
}

/// Stage a typed file and retain the original checked version even when
/// multiple commands render to the same slot in one invocation.
pub(super) async fn stage(
    access: &Access<'_, '_>,
    path: &str,
    relative: &str,
    bytes: &[u8],
    mime: &str,
    expected: Option<&str>,
) -> Result<Changed, ShellError> {
    let actor = access.actor;
    let settings = laravel::resolve::<FileSettings>()
        .await
        .map_err(|e| domain_error(path, e))?;
    if bytes.len() > settings.max_upload_bytes {
        return Err(storage_error(path, laravel::abort(413)));
    }

    // A just-created draft can be addressed at its canonical path, but its
    // publication must always validate the original directory slot.
    let original = actor
        .file_drafts
        .lock()
        .await
        .at(path)
        .map(|draft| draft.path.clone());
    let original_path = original.as_deref().unwrap_or(path);
    let original_relative = original_path.strip_prefix("/files/").unwrap_or(relative);
    let slot = Slot::resolve(access, original_path, original_relative).await?;
    authorize(
        access,
        path,
        slot.existing
            .as_ref()
            .map(|row| row.id.as_str())
            .or(slot.parent_id()),
        true,
    )
    .await?;
    if let Some(existing) = &slot.existing
        && existing.mime_type.as_deref() != Some(mime)
    {
        return Err(ShellError::invalid(
            "Use a new render path when the media type changes.",
        ));
    }
    let prior = actor
        .file_drafts
        .lock()
        .await
        .by_id
        .values()
        .find(|draft| draft.parent.as_deref() == slot.parent_id() && draft.name == slot.name)
        .map(|draft| draft.id.clone());

    let draft_version = if let Some(id) = &prior {
        actor
            .file_drafts
            .lock()
            .await
            .virtual_file(&canonical(id), actor.scope().id(), actor.agent)
            .as_ref()
            .map(version)
    } else {
        None
    };
    let current_version = draft_version.or_else(|| slot.existing.as_ref().map(version));
    if current_version.as_deref() != expected {
        return Err(domain_error(path, laravel::abort(409)));
    }

    let hash = files::content_hash(bytes);
    let base = if let (None, Some(row)) = (&prior, &slot.existing) {
        let previous = read_bytes(actor, row, path, crate::config::files::MAX_UPLOAD_BYTES).await?;
        let previous_hash = files::content_hash(previous);
        if previous_hash == hash {
            return Ok(Changed {
                entry: file_entry(path, row),
                status: "unchanged",
                detail: json!({}),
            });
        }
        Some(Base {
            version: version(row),
            hash: previous_hash,
        })
    } else {
        None
    };

    let mut drafts = actor.file_drafts.lock().await;
    let previous_size = prior
        .as_ref()
        .and_then(|id| drafts.by_id.get(id))
        .map_or(0, |draft| draft.bytes.as_slice().len());
    let next = drafts
        .bytes
        .saturating_sub(previous_size)
        .saturating_add(bytes.len());
    if next > MAX_DRAFT_BYTES {
        return Err(storage_error(path, laravel::abort(413)));
    }
    drafts.bytes = next;
    if let Some(draft) = prior.as_ref().and_then(|id| drafts.by_id.get_mut(id)) {
        draft.hash = hash;
        draft.bytes = bytes.to_vec().into();
        draft.mime = mime.into();
        return Ok(Changed {
            entry: draft.entry(path),
            status: "updated",
            detail: json!({}),
        });
    }
    let existed = slot.existing.is_some();
    let draft = Draft {
        id: slot
            .existing
            .as_ref()
            .map_or_else(|| Uuid::new_v4().to_string(), |row| row.id.clone()),
        path: original_path.into(),
        parent: slot.parent_id().map(str::to_owned),
        parent_version: slot.parent.as_ref().map(version),
        name: slot.name,
        base,
        bytes: bytes.to_vec().into(),
        mime: mime.into(),
        hash,
    };
    let entry = draft.entry(path);
    drafts.by_id.insert(draft.id.clone(), draft);
    Ok(Changed {
        entry,
        status: if existed { "updated" } else { "created" },
        detail: json!({}),
    })
}

async fn authorize(
    access: &Access<'_, '_>,
    path: &str,
    subject: Option<&str>,
    staging: bool,
) -> Result<(), ShellError> {
    let actor = access.actor;
    let facts = actor.editor_facts(path).await?;
    let editor = if staging {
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

fn stale(path: &str) -> laravel::Error {
    let error = domain_error(path, laravel::abort(409));
    laravel::Error::new(409, error)
}

fn refused(error: ShellError) -> laravel::Error {
    let status = match error.code {
        "permission_denied" => 403,
        "not_found" => 409,
        _ => 422,
    };
    laravel::Error::new(status, error)
}
