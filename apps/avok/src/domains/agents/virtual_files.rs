//! Runtime reads of agent identity and memory files. The same system document
//! layout supplies the settings API and prompt assembly.

use crate::{
    domains::{chat::not_found, workspace_view::WorkspaceView},
    models::{agents, docs::Document, workspace_scope::WorkspaceScope},
};

use super::access::human_reads_identity;

/// Resolve a relative notes/todo path under the target's owned system root.
/// Read relationship checks apply separately from the self-only write rule.
pub(crate) struct AgentArea {
    scope: WorkspaceScope,
    agent: agents::Agent,
    actor: String,
}

impl AgentArea {
    /// Check that the actor may open the target's area. An agent always reads
    /// its own files. Those of its manager or a direct report also need the
    /// represented human's access.
    pub(crate) async fn resolve(
        scope: &WorkspaceScope,
        actor: &str,
        represented: Option<&str>,
        target: &str,
    ) -> laravel::Result<Self> {
        WorkspaceView::for_agent(scope, actor, represented).await?;
        let current = agents::find_agent(scope, actor)
            .await?
            .ok_or_else(not_found)?;
        let agent = agents::find_agent(scope, target)
            .await?
            .ok_or_else(not_found)?;
        if current.id != agent.id {
            let related = current.manager_id.as_deref() == Some(&agent.id)
                || agent.manager_id.as_deref() == Some(&current.id);
            let permitted = match represented {
                Some(human) => human_reads_identity(scope, actor, human, &agent).await?,
                None => true,
            };
            if !related || !permitted {
                return Err(laravel::abort(403));
            }
        }
        Ok(Self {
            scope: *scope,
            agent,
            actor: actor.to_owned(),
        })
    }

    async fn root(&self) -> laravel::Result<Document> {
        agents::identity::root(&self.scope, &self.agent)
            .await?
            .filter(|root| root.author_id == self.agent.id)
            .ok_or_else(not_found)
    }

    /// Resolve within a whitelisted area. A caller never supplies a document ID.
    pub(crate) async fn entry(&self, segments: &[&str]) -> laravel::Result<Option<Document>> {
        validate_area(segments)?;
        let mut current = self.root().await?;
        for title in segments {
            if !current.is_folder {
                return Ok(None);
            }
            let Some(child) = agents::identity::area_child(&self.scope, &current.id, title).await?
            else {
                return Ok(None);
            };
            current = child;
        }
        Ok(Some(current))
    }

    /// Browse the area without creating missing folders.
    pub(crate) async fn entries(
        &self,
        segments: &[&str],
        limit: usize,
    ) -> laravel::Result<Vec<Document>> {
        let Some(parent) = self.entry(segments).await? else {
            return Ok(Vec::new());
        };
        if !parent.is_folder {
            return Err(laravel::abort(422));
        }
        agents::identity::area_children(&self.scope, &parent.id, limit).await
    }

    /// Write under the shared workspace lock. Apply the edit to the current
    /// bytes, then change the token and history in the same transaction.
    pub(crate) async fn write_note(
        &self,
        segments: &[&str],
        run: laravel::str::Uuid,
        edit: impl FnOnce(Option<&Document>) -> laravel::Result<String> + Send,
    ) -> laravel::Result<(Document, &'static str)> {
        validate_area(segments)?;
        if self.actor != self.agent.id {
            return Err(laravel::abort(403));
        }
        let (title, parents) = segments.split_last().ok_or_else(|| laravel::abort(422))?;
        self.scope
            .serialize(async || {
                let existing = self.entry(segments).await?;
                if existing.as_ref().is_some_and(|doc| doc.is_folder) {
                    return Err(laravel::abort(422));
                }
                let text = edit(existing.as_ref())?;
                if text.len() > 20 * 1024 * 1024 || text.contains('\0') {
                    return Err(laravel::abort(422));
                }
                if let Some(old) = existing {
                    return self.update_existing(old, run, &text).await;
                }
                let parent = self.ensure_note_parent(parents).await?;
                let row = agents::identity::create_area_child(
                    &self.scope,
                    &self.agent,
                    &parent.id,
                    title,
                    false,
                    &text,
                )
                .await?;
                Ok((row, "created"))
            })
            .await
    }

    /// Create missing ancestors only from inside a locked note write or restore.
    async fn ensure_note_parent(&self, parents: &[&str]) -> laravel::Result<Document> {
        let mut parent = self.root().await?;
        for component in parents {
            parent = match agents::identity::area_child(&self.scope, &parent.id, component).await? {
                Some(child) if child.is_folder => child,
                Some(_) => return Err(laravel::abort(409)),
                None => {
                    agents::identity::create_area_child(
                        &self.scope,
                        &self.agent,
                        &parent.id,
                        component,
                        true,
                        "",
                    )
                    .await?
                }
            };
        }
        Ok(parent)
    }

    /// Resolve a live protected file by an exact path beneath the checked
    /// root. Older core memory files can still live in the identity folder.
    pub(crate) async fn profile_entry(
        &self,
        segments: &[&str],
    ) -> laravel::Result<Option<Document>> {
        validate_components(segments)?;
        if !matches!(segments.first(), Some(&"identity" | &"memory")) {
            return Err(laravel::abort(422));
        }
        let root = self.root().await?;
        let mut current = root;
        for title in segments {
            if !current.is_folder {
                return Ok(None);
            }
            let Some(child) = agents::identity::area_child(&self.scope, &current.id, title).await?
            else {
                if segments == ["memory", "MEMORY.md"] {
                    return Ok(agents::identity::files(&self.scope, &self.agent)
                        .await?
                        .into_iter()
                        .find(|doc| doc.title == "MEMORY.md"));
                }
                return Ok(None);
            };
            current = child;
        }
        Ok(Some(current))
    }

    /// Browse protected files under the same relationship and root checks.
    pub(crate) async fn profile_children(
        &self,
        segments: &[&str],
        limit: usize,
    ) -> laravel::Result<Vec<Document>> {
        let Some(parent) = self.profile_entry(segments).await? else {
            return Ok(Vec::new());
        };
        if !parent.is_folder {
            return Err(laravel::abort(422));
        }
        let mut children = agents::identity::area_children(&self.scope, &parent.id, limit).await?;
        if segments == ["memory"]
            && children.len() < limit
            && !children.iter().any(|doc| doc.title == "MEMORY.md")
            && let Some(legacy) = self.profile_entry(&["memory", "MEMORY.md"]).await?
        {
            children.push(legacy);
        }
        Ok(children)
    }

    /// Check the exact file relationship after the runtime has evaluated a
    /// governance-class edit. Managers may edit a report's identity and core memory.
    pub(crate) async fn patchable_profile(
        &self,
        context: &crate::domains::runtime::tools::ToolContext<'_>,
        segments: &[&str],
    ) -> laravel::Result<Document> {
        if *context.scope != self.scope
            || context.run.agent_id.as_deref() != Some(&self.actor)
            || context.authorized_class() != opencompany_authz::policy::ActionClass::Governance
        {
            return Err(laravel::abort(403));
        }
        let own = self.actor == self.agent.id;
        let manager = self.agent.manager_id.as_deref() == Some(&self.actor);
        if !own
            && !(manager
                && (segments.first() == Some(&"identity") || segments == ["memory", "MEMORY.md"]))
        {
            return Err(laravel::abort(403));
        }
        self.profile_entry(segments)
            .await?
            .filter(|doc| !doc.is_folder)
            .ok_or_else(not_found)
    }

    /// Save a profile patch against the same locked bytes that passed validation.
    pub(crate) async fn patch_profile(
        &self,
        context: &crate::domains::runtime::tools::ToolContext<'_>,
        segments: &[&str],
        edit: impl FnOnce(&Document) -> laravel::Result<String> + Send,
    ) -> laravel::Result<(Document, &'static str)> {
        self.scope
            .serialize(async || {
                let doc = self.patchable_profile(context, segments).await?;
                let text = edit(&doc)?;
                let (saved, status) = self.update_existing(doc, context.run.id, &text).await?;
                if status == "updated" && segments.first() == Some(&"memory") {
                    crate::domains::memory::queue_document(&self.scope, &saved).await?;
                }
                Ok((saved, status))
            })
            .await
    }

    async fn update_existing(
        &self,
        old: Document,
        run: laravel::str::Uuid,
        text: &str,
    ) -> laravel::Result<(Document, &'static str)> {
        if text.len() > 20 * 1024 * 1024 || text.contains('\0') {
            return Err(laravel::abort(422));
        }
        if old.content == text {
            return Ok((old, "unchanged"));
        }
        let token = laravel::str::Uuid::new_v4().simple().to_string();
        crate::models::docs::snapshot(
            &self.scope,
            &old,
            &self.actor,
            Some("VFS agent-area edit"),
            Some(crate::models::docs::SnapshotRun {
                id: run,
                before: crate::domains::docs::version_token(&old),
                after: &token,
            }),
        )
        .await?;
        let row = agents::identity::update_area_content(&self.scope, &old, text, &token).await?;
        Ok((row, "updated"))
    }

    /// Soft-delete one note or an empty working directory under the same lock
    /// as note writes and restore. Prompt and memory files are outside it.
    pub(crate) async fn trash_note(&self, segments: &[&str]) -> laravel::Result<Document> {
        if self.actor != self.agent.id {
            return Err(laravel::abort(403));
        }
        validate_area(segments)?;
        if segments == ["notes"] {
            return Err(laravel::abort(422));
        }
        self.scope
            .serialize(async || {
                let doc = self.entry(segments).await?.ok_or_else(not_found)?;
                if doc.is_folder && !self.entries(segments, 1).await?.is_empty() {
                    return Err(laravel::abort(409));
                }
                let batch = laravel::str::Uuid::new_v4().to_string();
                self.set_trash(&doc, Some(&batch)).await
            })
            .await
    }

    /// Access a trashed note by opaque ID only after proving its original
    /// hierarchy. A supplied system document ID cannot jump to another tree.
    pub(crate) async fn trashed_note(&self, id: &str) -> laravel::Result<Document> {
        let doc = agents::identity::area_node(&self.scope, id)
            .await?
            .filter(|doc| doc.deleted_at.is_some())
            .ok_or_else(not_found)?;
        self.original_path(&doc).await?;
        Ok(doc)
    }

    pub(crate) async fn trashed_notes(&self, limit: usize) -> laravel::Result<Vec<Document>> {
        let candidates =
            agents::identity::area_trash_candidates(&self.scope, &self.agent, limit).await?;
        let mut rows = Vec::new();
        for candidate in candidates {
            match self.original_path(&candidate).await {
                Ok(_) => rows.push(candidate),
                Err(error) if error.status().as_u16() == 404 => {}
                Err(error) => return Err(error),
            }
        }
        Ok(rows)
    }

    /// Restore within the writer's own notes tree. Like a new note, a
    /// restore can name a new file and create missing intermediate folders.
    pub(crate) async fn restore_note(
        &self,
        id: &str,
        destination: &[&str],
        run: laravel::str::Uuid,
    ) -> laravel::Result<(Document, String)> {
        if self.actor != self.agent.id {
            return Err(laravel::abort(403));
        }
        validate_area(destination)?;
        self.scope
            .serialize(async || {
                let doc = self.trashed_note(id).await?;
                let mut path = destination.to_vec();
                if path == ["notes"] || self.entry(&path).await?.is_some_and(|node| node.is_folder)
                {
                    path.push(&doc.title);
                }
                validate_area(&path)?;
                if path == ["todo.md"] && doc.is_folder {
                    return Err(laravel::abort(422));
                }
                let (title, parents) = path.split_last().ok_or_else(|| laravel::abort(422))?;
                let parent = self.ensure_note_parent(parents).await?;
                if agents::identity::area_child(&self.scope, &parent.id, title)
                    .await?
                    .is_some()
                {
                    return Err(laravel::abort(409));
                }
                let token = laravel::str::Uuid::new_v4().simple().to_string();
                crate::models::docs::snapshot(
                    &self.scope,
                    &doc,
                    &self.actor,
                    Some("VFS agent-area restore"),
                    Some(crate::models::docs::SnapshotRun {
                        id: run,
                        before: crate::domains::docs::version_token(&doc),
                        after: &token,
                    }),
                )
                .await?;
                let fresh = agents::identity::restore_area_child(
                    &self.scope,
                    &doc.id,
                    &parent.id,
                    title,
                    &token,
                )
                .await?;
                Ok((fresh, path.join("/")))
            })
            .await
    }

    async fn set_trash(&self, doc: &Document, batch: Option<&str>) -> laravel::Result<Document> {
        crate::models::docs::set_trash(
            &self.scope,
            &doc.id,
            batch,
            &self.actor,
            laravel::time::Timestamp::now(),
            laravel::str::Uuid::new_v4().simple().to_string(),
        )
        .await
    }

    async fn original_path(&self, doc: &Document) -> laravel::Result<Vec<String>> {
        let root = self.root().await?;
        let mut path = vec![doc.title.clone()];
        let mut parent_id = doc.parent_id.clone();
        for _ in 0..31 {
            let id = parent_id.take().ok_or_else(not_found)?;
            if id == root.id {
                path.reverse();
                let segments = path.iter().map(String::as_str).collect::<Vec<_>>();
                if segments == ["notes"] || validate_area(&segments).is_err() {
                    return Err(not_found());
                }
                return Ok(path);
            }
            let parent = agents::identity::area_node(&self.scope, &id)
                .await?
                .filter(|node| node.is_folder && node.deleted_at.is_none())
                .ok_or_else(not_found)?;
            path.push(parent.title);
            parent_id = parent.parent_id;
        }
        Err(not_found())
    }
}

fn validate_area(segments: &[&str]) -> laravel::Result<()> {
    if !matches!(segments, ["notes", ..] | ["todo.md"]) {
        return Err(laravel::abort(422));
    }
    validate_components(segments)
}

fn validate_components(segments: &[&str]) -> laravel::Result<()> {
    if segments.len() > 32
        || segments.iter().any(|name| {
            name.is_empty()
                || name.len() > 255
                || name.starts_with('.')
                || name.chars().any(char::is_control)
        })
    {
        return Err(laravel::abort(422));
    }
    Ok(())
}
