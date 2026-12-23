//! Agent files and the /me alias. Both routes use the same domain relationship
//! check and preserve canonical paths under the target agent's stable ID.

use async_trait::async_trait;
use opencompany_authz::policy::ActionClass;
use vfs_shell::{Content, Entry, FileKind, ShellError};

use crate::{
    domains::{
        agents::virtual_files::AgentArea, docs::version_token, workspace_view::WorkspaceView,
    },
    models::{docs::Document, workspaces::Participant},
};

use super::{
    Binding,
    mounts::{
        Changed, Mount, Reach, ReachWrite, Write, WriteMode, content, domain_error, entry,
        not_found, not_readable, not_writable, slug, suffix,
    },
};

/// Workspace agents root and the current agent's home use one adapter.
pub(super) struct AgentsMount {
    pub home: bool,
}

impl AgentsMount {
    async fn target<'a>(
        &self,
        actor: &Binding<'_>,
        path: &str,
        relative: &'a str,
    ) -> Result<(String, &'a str), ShellError> {
        if self.home {
            return Ok((actor.agent.to_owned(), relative));
        }
        let (token, tail) = relative.split_once('/').unwrap_or((relative, ""));
        if token == "by-id" {
            let (id, rest) = tail.split_once('/').unwrap_or((tail, ""));
            return Ok((id.into(), rest));
        }
        let matches: Vec<_> = agents(actor, path)
            .await?
            .into_iter()
            .filter(|agent| {
                let name = slug(&agent.name);
                name == token || suffix(&name, &agent.id) == token
            })
            .collect();
        match matches.as_slice() {
            [agent] => Ok((agent.id.clone(), tail)),
            [] => Err(not_found(path)),
            _ => Err(ShellError::new(
                "ambiguous_match",
                "Agent name is ambiguous.",
                serde_json::json!({"path": path}),
            )),
        }
    }

    fn is_root(&self, relative: &str) -> bool {
        !self.home && matches!(relative, "" | "by-id")
    }
}

#[async_trait]
impl Mount for AgentsMount {
    fn description(&self) -> &'static str {
        if self.home {
            "Your identity and memory."
        } else {
            "Agent identity and memory (relationship gated)."
        }
    }

    fn reach(&self) -> Reach {
        if self.home {
            Reach {
                label: "Own area",
                scope: "The agent's profile, memory, notes and to-do list. It writes the notes and the to-do list.",
                reads: &[],
                writes: vec![
                    ReachWrite::edit("create", "vfs_write"),
                    ReachWrite::edit("edit", "vfs_write"),
                    ReachWrite::trash("vfs_write"),
                ],
            }
        } else {
            Reach {
                label: "Agents",
                scope: "Profiles of the agents in this workspace. The agent edits its own identity and memory, and those of the agents it manages.",
                reads: &[],
                writes: vec![ReachWrite {
                    action: "edit",
                    gate: "update_agent_identity_file",
                    class: ActionClass::Governance,
                    tool: "vfs_patch",
                }],
            }
        }
    }

    async fn stat(
        &self,
        actor: &Binding<'_>,
        path: &str,
        relative: &str,
    ) -> Result<Entry, ShellError> {
        if self.is_root(relative) {
            let mut item = entry(path, FileKind::Directory);
            item.alias = relative == "by-id";
            return Ok(item);
        }
        let (id, tail) = self.target(actor, path, relative).await?;
        if protected_tail(tail) {
            let doc = area(actor, path, &id)
                .await?
                .profile_entry(&parts(tail))
                .await
                .map_err(|error| agent_error(path, error))?
                .ok_or_else(|| not_found(path))?;
            return Ok(note_entry(path, &id, tail, &doc));
        }

        if tail == ".trash" {
            area(actor, path, &id).await?;
            return Ok(agent_entry(path, &id, tail, FileKind::Directory));
        }
        if let Some(key) = trash_id(tail) {
            let doc = area(actor, path, &id)
                .await?
                .trashed_note(key)
                .await
                .map_err(|error| agent_error(path, error))?;
            return Ok(note_entry(path, &id, tail, &doc));
        }

        if note_path(tail) {
            let note = area(actor, path, &id)
                .await?
                .entry(&parts(tail))
                .await
                .map_err(|error| agent_error(path, error))?
                .ok_or_else(|| not_found(path))?;
            return Ok(note_entry(path, &id, tail, &note));
        }

        area(actor, path, &id).await?;
        if matches!(tail, "" | "memory" | "identity" | "notes") {
            return Ok(agent_entry(path, &id, tail, FileKind::Directory));
        }
        Err(not_found(path))
    }

    async fn list(
        &self,
        actor: &Binding<'_>,
        path: &str,
        relative: &str,
        limit: usize,
    ) -> Result<Vec<Entry>, ShellError> {
        if self.is_root(relative) {
            let agents = agents(actor, path).await?;
            let mut counts = std::collections::BTreeMap::new();
            for agent in &agents {
                *counts.entry(slug(&agent.name)).or_insert(0_u32) += 1;
            }
            let mut by_id = entry("/agents/by-id", FileKind::Directory);
            by_id.alias = true;
            return Ok((relative.is_empty())
                .then_some(by_id)
                .into_iter()
                .chain(agents.iter().map(|agent| {
                    let label = slug(&agent.name);
                    let name = if relative == "by-id" {
                        agent.id.clone()
                    } else if counts[&label] > 1 {
                        suffix(&label, &agent.id)
                    } else {
                        label
                    };
                    agent_entry(
                        &format!("{path}/{name}"),
                        &agent.id,
                        "",
                        FileKind::Directory,
                    )
                }))
                .take(limit)
                .collect());
        }
        let (id, tail) = self.target(actor, path, relative).await?;
        if tail == "memory" || tail == "identity" || protected_tail(tail) {
            let docs = area(actor, path, &id)
                .await?
                .profile_children(&parts(tail), limit)
                .await
                .map_err(|error| agent_error(path, error))?;
            return Ok(docs
                .iter()
                .map(|doc| {
                    note_entry(
                        &format!("{path}/{}", doc.title),
                        &id,
                        &format!("{tail}/{}", doc.title),
                        doc,
                    )
                })
                .collect());
        }

        if tail == ".trash" {
            let docs = area(actor, path, &id)
                .await?
                .trashed_notes(limit)
                .await
                .map_err(|error| agent_error(path, error))?;
            return Ok(docs
                .iter()
                .map(|doc| {
                    note_entry(
                        &format!("{path}/{}", doc.id),
                        &id,
                        &format!(".trash/{}", doc.id),
                        doc,
                    )
                })
                .collect());
        }

        if tail == "notes" || note_path(tail) {
            let area = area(actor, path, &id).await?;
            let segments = parts(tail);
            if tail != "notes"
                && area
                    .entry(&segments)
                    .await
                    .map_err(|error| agent_error(path, error))?
                    .is_none()
            {
                return Err(not_found(path));
            }
            return Ok(area
                .entries(&segments, limit)
                .await
                .map_err(|error| agent_error(path, error))?
                .iter()
                .map(|note| {
                    let child = format!("{tail}/{}", note.title);
                    note_entry(&format!("{path}/{}", note.title), &id, &child, note)
                })
                .collect());
        }

        area(actor, path, &id).await?;
        match tail {
            "" => Ok(["identity", "memory", "notes", "todo.md"]
                .into_iter()
                .map(|name| {
                    agent_entry(
                        &format!("{path}/{name}"),
                        &id,
                        name,
                        if name == "todo.md" {
                            FileKind::File
                        } else {
                            FileKind::Directory
                        },
                    )
                })
                .chain(self.home.then(super::approvals::pending_directory))
                .take(limit)
                .collect()),
            _ => Err(not_found(path)),
        }
    }

    async fn read(
        &self,
        actor: &Binding<'_>,
        path: &str,
        relative: &str,
        ceiling: usize,
    ) -> Result<Content, ShellError> {
        if self.is_root(relative) {
            return Err(not_readable(path));
        }
        let (id, tail) = self.target(actor, path, relative).await?;
        if protected_tail(tail) {
            let doc = area(actor, path, &id)
                .await?
                .profile_entry(&parts(tail))
                .await
                .map_err(|error| agent_error(path, error))?
                .ok_or_else(|| not_found(path))?;
            if doc.is_folder {
                return Err(not_readable(path));
            }
            return content(
                path,
                doc.content.as_bytes().to_vec(),
                Some(version_token(&doc)),
                ceiling,
            );
        }

        if let Some(key) = trash_id(tail) {
            let doc = area(actor, path, &id)
                .await?
                .trashed_note(key)
                .await
                .map_err(|error| agent_error(path, error))?;
            if doc.is_folder {
                return Err(not_readable(path));
            }
            return content(
                path,
                doc.content.as_bytes().to_vec(),
                Some(version_token(&doc)),
                ceiling,
            );
        }

        if note_path(tail) {
            let note = area(actor, path, &id)
                .await?
                .entry(&parts(tail))
                .await
                .map_err(|error| agent_error(path, error))?
                .ok_or_else(|| not_found(path))?;
            if note.is_folder {
                return Err(not_readable(path));
            }
            return content(
                path,
                note.content.as_bytes().to_vec(),
                Some(version_token(&note)),
                ceiling,
            );
        }

        area(actor, path, &id).await?;
        if matches!(tail, "" | "identity" | "memory" | "notes") {
            return Err(not_readable(path));
        }
        Err(not_found(path))
    }
    async fn write(
        &self,
        actor: &Binding<'_>,
        path: &str,
        relative: &str,
        write: &Write,
    ) -> Result<Changed, ShellError> {
        let (id, tail) = self.target(actor, path, relative).await?;
        let area = area(actor, path, &id).await?;
        if protected_tail(tail) {
            return patch_profile(actor, path, &id, tail, &area, write).await;
        }

        if actor.agent != id {
            return Err(ShellError::new(
                "permission_denied",
                "Only the agent itself may write its working area.",
                serde_json::json!({"path": path}),
            ));
        }
        if let (Some(key), Write::Move { destination, .. }) = (trash_id(tail), write) {
            let (mount, relative) = destination
                .strip_prefix('/')
                .and_then(|path| path.split_once('/'))
                .ok_or_else(|| not_writable(destination))?;
            let alias = match mount {
                "agents" => AgentsMount { home: false },
                "me" => AgentsMount { home: true },
                _ => return Err(not_writable(destination)),
            };
            let (target, restored_path) = alias.target(actor, destination, relative).await?;
            if target != id || (restored_path != "notes" && !note_path(restored_path)) {
                return Err(not_writable(destination));
            }
            let (note, restored) = area
                .restore_note(key, &parts(restored_path), actor.context.run.id)
                .await
                .map_err(|error| agent_error(path, error))?;
            let prefix = destination
                .strip_suffix(restored_path)
                .unwrap_or(destination);
            return Ok(Changed {
                entry: note_entry(&format!("{prefix}{restored}"), &id, &restored, &note),
                status: "restored",
                detail: serde_json::json!({}),
            });
        }
        if !note_path(tail) {
            return Err(not_writable(path));
        }
        if matches!(write, Write::Remove { .. }) {
            let doc = area
                .trash_note(&parts(tail))
                .await
                .map_err(|error| agent_error(path, error))?;
            let trash = format!(".trash/{}", doc.id);
            return Ok(Changed {
                entry: note_entry(path, &id, &trash, &doc),
                status: "trashed",
                detail: serde_json::json!({
                    "restore_hint": format!("Use mv from /me/{trash} to a path in /me/notes or /me/todo.md."),
                }),
            });
        }
        let segments = parts(tail);
        if let Write::Edits {
            version,
            edits,
            preview: true,
        } = write
        {
            let note = area
                .entry(&segments)
                .await
                .map_err(|error| agent_error(path, error))?
                .ok_or_else(|| not_found(path))?;
            if note.is_folder {
                return Err(not_writable(path));
            }
            let (text, mut detail) = super::docs::plan_anchors(
                path,
                &note.content,
                &version_token(&note),
                version.as_deref(),
                edits,
            )?;
            let diff = vfs_shell::LineDiff::new(
                note.content.as_bytes(),
                text.as_bytes(),
                Default::default(),
            )?;
            detail["diff"] =
                serde_json::json!(String::from_utf8_lossy(&diff.unified(path, path, 3)));
            return Ok(Changed {
                entry: note_entry(path, &id, tail, &note),
                status: "dry_run",
                detail,
            });
        }
        let mut detail = serde_json::json!({});
        let (note, status) = area
            .write_note(&segments, actor.context.run.id, |old| {
                let (text, info) =
                    note_text(path, old, write).map_err(|error| laravel::Error::new(422, error))?;
                detail = info;
                Ok(text)
            })
            .await
            .map_err(|error| agent_error(path, error))?;
        Ok(Changed {
            entry: note_entry(path, &id, tail, &note),
            status,
            detail,
        })
    }
}

pub(super) async fn agents(
    actor: &Binding<'_>,
    path: &str,
) -> Result<Vec<Participant>, ShellError> {
    let view = WorkspaceView::for_agent(actor.scope(), actor.agent, actor.represented())
        .await
        .map_err(|error| domain_error(path, error))?;
    Ok(view
        .members()
        .await
        .map_err(|error| domain_error(path, error))?
        .into_iter()
        .filter(|entry| entry.kind == "agent")
        .collect())
}

fn agent_entry(path: &str, id: &str, tail: &str, kind: FileKind) -> Entry {
    let mut item = entry(path, kind);
    let canonical = format!("/agents/by-id/{id}");
    item.canonical_path = Some(if tail.is_empty() {
        canonical
    } else {
        format!("{canonical}/{tail}")
    });
    item
}

fn note_path(tail: &str) -> bool {
    tail == "todo.md" || tail.starts_with("notes/")
}

fn trash_id(tail: &str) -> Option<&str> {
    tail.strip_prefix(".trash/")
        .filter(|id| !id.is_empty() && !id.contains('/'))
}

fn parts(tail: &str) -> Vec<&str> {
    tail.split('/').collect()
}

async fn area(actor: &Binding<'_>, path: &str, id: &str) -> Result<AgentArea, ShellError> {
    AgentArea::resolve(actor.scope(), actor.agent, actor.represented(), id)
        .await
        .map_err(|error| agent_error(path, error))
}

fn agent_error(path: &str, error: laravel::Error) -> ShellError {
    error
        .downcast_ref::<ShellError>()
        .cloned()
        .unwrap_or_else(|| domain_error(path, error))
}

fn note_entry(path: &str, id: &str, tail: &str, doc: &Document) -> Entry {
    let kind = if doc.is_folder {
        FileKind::Directory
    } else {
        FileKind::File
    };
    let mut item = agent_entry(path, id, tail, kind);
    item.version = Some(version_token(doc));
    item.size = (!doc.is_folder).then_some(doc.content.len());
    item.metadata
        .insert("backend_type".into(), serde_json::json!("agent_document"));
    item.metadata
        .insert("backend_id".into(), serde_json::json!(doc.id));
    if let Some(deleted) = doc.deleted_at {
        item.metadata
            .insert("trashed".into(), serde_json::json!(true));
        item.metadata
            .insert("deleted_at".into(), serde_json::json!(deleted));
        item.metadata
            .insert("deleted_by".into(), serde_json::json!(doc.deleted_by));
    }
    item
}

/// Apply the API write precondition to the same locked bytes that are saved.
fn note_text(
    path: &str,
    old: Option<&Document>,
    write: &Write,
) -> Result<(String, serde_json::Value), ShellError> {
    let require = |version: Option<&str>, required| {
        if required && version.is_none() {
            return Err(ShellError::invalid(
                "Read the current note and pass its version.",
            ));
        }
        if version.is_some_and(|version| old.is_none_or(|doc| version_token(doc) != version)) {
            return Err(ShellError::new(
                "conflict",
                "Read the current note and pass its version.",
                serde_json::json!({"path": path}),
            ));
        }
        Ok(())
    };
    let new = match write {
        Write::Content {
            text,
            version,
            mode,
        } => {
            if old.is_some() && matches!(mode, WriteMode::Create) {
                return Err(ShellError::invalid("The note already exists."));
            }
            if old.is_none() && matches!(mode, WriteMode::Overwrite) {
                return Err(not_found(path));
            }
            require(version.as_deref(), matches!(mode, WriteMode::Overwrite))?;
            if matches!(mode, WriteMode::Append) {
                format!("{}{text}", old.map_or("", |doc| doc.content.as_str()))
            } else {
                text.clone()
            }
        }
        Write::Overwrite { bytes, version } => {
            require(version.as_deref(), old.is_some())?;
            std::str::from_utf8(bytes)
                .map_err(|_| ShellError::invalid("Agent notes require UTF-8 text."))?
                .to_owned()
        }
        Write::Patch { source, version } => {
            require(version.as_deref(), false)?;
            super::docs::apply_patch(path, &old.ok_or_else(|| not_found(path))?.content, source)?
        }
        Write::Edits { version, edits, .. } => {
            let old = old.ok_or_else(|| not_found(path))?;
            return super::docs::plan_anchors(
                path,
                &old.content,
                &version_token(old),
                version.as_deref(),
                edits,
            );
        }
        Write::Create | Write::Touch if old.is_none() => String::new(),
        Write::Touch if old.is_some() => old.map_or_else(String::new, |doc| doc.content.clone()),
        _ => return Err(not_writable(path)),
    };
    Ok((new, serde_json::json!({})))
}

/// Match the same normalized mount routes that the writer will resolve.
pub(super) fn profile_path(path: &str) -> Option<&str> {
    let tail = if let Some(tail) = path.strip_prefix("/me/") {
        tail
    } else {
        let relative = path.strip_prefix("/agents/")?;
        relative
            .strip_prefix("by-id/")
            .unwrap_or(relative)
            .split_once('/')?
            .1
    };
    protected_tail(tail)
        .then(|| tail.split('/').next())
        .flatten()
}

fn protected_tail(tail: &str) -> bool {
    tail.starts_with("identity/") || tail.starts_with("memory/")
}

async fn patch_profile(
    actor: &Binding<'_>,
    path: &str,
    id: &str,
    tail: &str,
    area: &AgentArea,
    write: &Write,
) -> Result<Changed, ShellError> {
    if actor.context.authorized_class() != opencompany_authz::policy::ActionClass::Governance
        || !matches!(write, Write::Patch { .. } | Write::Edits { .. })
    {
        return Err(not_writable(path));
    }
    // The registry has evaluated the backing identity or memory tool.
    let segments = parts(tail);
    if let Write::Edits {
        version,
        edits,
        preview: true,
    } = write
    {
        let note = area
            .patchable_profile(actor.context, &segments)
            .await
            .map_err(|error| agent_error(path, error))?;
        let (text, mut detail) = super::docs::plan_anchors(
            path,
            &note.content,
            &version_token(&note),
            version.as_deref(),
            edits,
        )?;
        let diff =
            vfs_shell::LineDiff::new(note.content.as_bytes(), text.as_bytes(), Default::default())?;
        detail["diff"] = serde_json::json!(String::from_utf8_lossy(&diff.unified(path, path, 3)));
        return Ok(Changed {
            entry: note_entry(path, id, tail, &note),
            status: "dry_run",
            detail,
        });
    }
    let mut detail = serde_json::json!({});
    let (note, status) = area
        .patch_profile(actor.context, &segments, |old| {
            let (text, info) = note_text(path, Some(old), write)
                .map_err(|error| laravel::Error::new(422, error))?;
            detail = info;
            Ok(text)
        })
        .await
        .map_err(|error| agent_error(path, error))?;
    Ok(Changed {
        entry: note_entry(path, id, tail, &note),
        status,
        detail,
    })
}
