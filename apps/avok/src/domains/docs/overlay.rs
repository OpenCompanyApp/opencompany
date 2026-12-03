//! Copy-on-write document view for one workspace-bound VFS invocation.
//! Drafts use the same permission graph as persisted documents. The journal
//! contains stable document IDs and is independent of the shell source.

use std::{collections::BTreeMap, sync::Arc};

use futures_util::future::BoxFuture;
use laravel::{str::Uuid, time::Timestamp};
use serde_json::json;
use tokio::sync::Mutex;
use vfs_shell::{DiffOptions, LineDiff, ShellError};

use super::{Create, Documents, Edit, Save, Tree, check_length, docs, new_token, version_token};
use crate::models::{
    docs::{Document, DocumentHeader},
    workspace_scope::WorkspaceScope,
};

/// An invocation-local snapshot and journal. The runner owns its lifetime and
/// can discard it for a preview. Review, CLI push and future Code Mode adapters
/// can consume the same typed journal instead of rerunning a script. Batches
/// must merge independently prepared edits against their observed base before
/// sharing a commit, with item identities kept by the invocation.
#[derive(Default)]
pub(crate) struct Drafts {
    base: BTreeMap<String, Arc<Document>>,
    metadata: BTreeMap<String, DocumentHeader>,
    retained_bytes: usize,
    tracking: bool,
    workspace: Option<WorkspaceScope>,
    staged: BTreeMap<String, Arc<Document>>,
    trash: BTreeMap<String, TrashState>,
    names: BTreeMap<Option<String>, DirectoryNames>,
    journal: Vec<Operation>,
}

type DirectoryNames = Vec<(String, String, bool)>;

#[derive(serde::Serialize, serde::Deserialize)]
enum Operation {
    Create(String, Create, String),
    Edit(String, Edit, String),
    Trash(String, bool, String, String),
}

/// Publication inputs retained while an invocation waits for a decision.
/// The workspace association is checked against the resumed runtime actor.
#[derive(serde::Serialize, serde::Deserialize)]
pub(crate) struct PreparedDocuments {
    workspace: Option<Uuid>,
    base: Vec<Document>,
    metadata: BTreeMap<String, DocumentHeader>,
    names: Vec<(Option<String>, DirectoryNames)>,
    journal: Vec<Operation>,
}

/// A sparse flag override for descendants that do not need a body snapshot.
struct TrashState {
    at: Option<Timestamp>,
    batch: Option<String>,
    revision: String,
}

/// The document service for a single mount operation. No draft can cross the
/// scoped agent binding that created it.
pub(crate) struct View<'a> {
    pub(crate) docs: Documents,
    pub(crate) drafts: &'a Mutex<Drafts>,
}

impl View<'_> {
    /// Resolve lists through the staged ancestry using the Docs policy and
    /// preserve live visibility checks on existing IDs after moves.
    pub(crate) fn list<'a>(
        &'a self,
        parent: Option<&'a str>,
        trashed: bool,
    ) -> BoxFuture<'a, laravel::Result<Vec<DocumentHeader>>> {
        Box::pin(async move {
            docs::inspect(&self.docs.scope, async || {
                let mut drafts = self.drafts.lock().await;
                if !drafts.tracking {
                    return self.docs.list(parent, trashed).await;
                }
                let live = Tree::scoped(&self.docs.scope).await?;
                let tree = drafts.tree(live.clone());
                if let Some(id) = parent {
                    let folder = tree.find(id, Some(trashed))?;
                    self.docs.authorize(&tree, folder, "document.read")?;
                    self.require_live_read(&drafts, &live, id)?;
                }
                if !trashed {
                    drafts.observe_names(&self.docs, &live, parent);
                }
                Ok(tree.into_visible(&self.docs, |doc| {
                    doc.deleted_at.is_some() == trashed
                        && parent.is_none_or(|parent| doc.parent_id.as_deref() == Some(parent))
                        && self.require_live_read(&drafts, &live, &doc.id).is_ok()
                }))
            })
            .await
        })
    }

    /// Return the first observed bytes or the current staged value. Refresh
    /// access independently of the snapshot so it never acts as a grant.
    pub(crate) async fn read(&self, id: &str) -> laravel::Result<Document> {
        self.read_state(id, false).await
    }

    /// Read a live or staged trash entry by its stable document ID.
    pub(crate) async fn read_trashed(&self, id: &str) -> laravel::Result<Document> {
        self.read_state(id, true).await
    }

    fn read_state<'a>(
        &'a self,
        id: &'a str,
        trashed: bool,
    ) -> BoxFuture<'a, laravel::Result<Document>> {
        Box::pin(async move {
            docs::inspect(&self.docs.scope, async || {
                let mut drafts = self.drafts.lock().await;
                if !drafts.tracking {
                    return if trashed {
                        self.docs.read_trashed(id).await
                    } else {
                        self.docs.read(id).await
                    };
                }
                let live = Tree::scoped(&self.docs.scope).await?;
                self.require_live_read(&drafts, &live, id)?;
                let tree = drafts.tree(live);
                self.docs
                    .authorize(&tree, tree.find(id, Some(trashed))?, "document.read")?;
                drafts.current(&self.docs, id).await
            })
            .await
        })
    }

    /// Allocate a stable ID and put a new document into the virtual tree.
    /// This entry point serves VFS drafts without sharing or appearance changes.
    pub(crate) fn create(&self, input: Create) -> BoxFuture<'_, laravel::Result<Document>> {
        Box::pin(async move {
            check_length("title", &input.title, 1, 255)?;
            if !self.drafts.lock().await.tracking {
                return self.docs.create(input).await;
            }
            docs::inspect(&self.docs.scope, async || {
                let mut drafts = self.drafts.lock().await;
                let parent = input.parent_id.as_deref();
                let live = Tree::scoped(&self.docs.scope).await?;
                if let Some(parent) = parent {
                    self.require_live_read(&drafts, &live, parent)?;
                    drafts.observe_entry(live.find(parent, Some(false)).ok());
                }
                drafts.observe_names(&self.docs, &live, parent);
                self.docs
                    .authorize_destination(&drafts.tree(live), parent)?;

                drafts.reserve(2 * input.content.as_ref().map_or(0, String::len))?;
                let id = Uuid::new_v4().to_string();
                let revision = new_token();
                let row = docs::draft_document(
                    &self.docs.scope,
                    id.clone(),
                    &input,
                    &self.docs.actor,
                    revision.clone(),
                );
                drafts.staged.insert(id.clone(), Arc::new(row.clone()));
                drafts.journal.push(Operation::Create(id, input, revision));
                Ok(row)
            })
            .await
        })
    }

    /// Stage a content edit or a move through the same ancestry and resource
    /// checks used by the live service. The base here is the shell's view token.
    pub(crate) fn edit<'a>(
        &'a self,
        id: &'a str,
        input: Edit,
        base: &'a str,
    ) -> BoxFuture<'a, laravel::Result<Save>> {
        Box::pin(async move {
            super::optional_length("title", input.title.as_deref(), 1, 255)?;
            if !self.drafts.lock().await.tracking {
                return self.docs.edit(id, input, Some(base)).await;
            }
            docs::inspect(&self.docs.scope, async || {
                let mut drafts = self.drafts.lock().await;
                let live = Tree::scoped(&self.docs.scope).await?;
                self.require_live_read(&drafts, &live, id)?;
                let tree = drafts.tree(live.clone());
                let header = tree.find(id, Some(false))?;
                self.docs.authorize(&tree, header, "document.write")?;
                let current = drafts.current(&self.docs, id).await?;
                if base != version_token(&current) {
                    return Ok(Save::Conflict {
                        current: current.clone(),
                        missing_base: false,
                    });
                }
                let mut next = current;
                if let Some(parent) = &input.parent_id {
                    if *parent != header.parent_id {
                        self.docs.authorize_move(&tree, header, parent.as_deref())?;
                        if let Some(parent) = parent {
                            self.require_live_read(&drafts, &live, parent)?;
                            drafts.observe_entry(live.find(parent, Some(false)).ok());
                        }
                        // Protect the topology and revisions of the whole subtree.
                        for row in tree.descendants(header, |row| row.deleted_at.is_none()) {
                            self.require_live_read(&drafts, &live, &row.id)?;
                            drafts.observe_entry(live.find(&row.id, Some(false)).ok());
                            if row.is_folder {
                                drafts.observe_names(&self.docs, &live, Some(&row.id));
                            }
                        }
                        if header.is_folder {
                            drafts.observe_names(&self.docs, &live, Some(id));
                        }
                    }
                    drafts.observe_names(&self.docs, &live, parent.as_deref());
                    next.parent_id.clone_from(parent);
                }
                if let Some(title) = &input.title {
                    drafts.observe_names(&self.docs, &live, next.parent_id.as_deref());
                    next.title.clone_from(title);
                }
                if let Some(contents) = &input.content {
                    next.content = contents.clone().unwrap_or_default();
                }
                drafts.reserve(
                    next.content.len()
                        + input
                            .content
                            .as_ref()
                            .and_then(Option::as_ref)
                            .map_or(0, String::len),
                )?;
                next.updated_at = Some(Timestamp::now());
                let revision = new_token();
                next.content_token = Some(revision.clone());
                drafts.trash.remove(id);
                drafts.staged.insert(id.to_owned(), Arc::new(next.clone()));
                drafts
                    .journal
                    .push(Operation::Edit(id.to_owned(), input, revision));
                Ok(Save::Saved(next))
            })
            .await
        })
    }

    /// Stage tombstones for the whole subtree. The live replay uses the Docs
    /// trash batch, so restore retains its existing semantics.
    pub(crate) async fn trash(&self, id: &str) -> laravel::Result<()> {
        self.change_trash(id, false).await?;
        Ok(())
    }

    /// Restore the same batch and let subsequent stages address it as live.
    pub(crate) async fn restore(&self, id: &str) -> laravel::Result<Document> {
        self.change_trash(id, true).await
    }

    fn change_trash<'a>(
        &'a self,
        id: &'a str,
        restoring: bool,
    ) -> BoxFuture<'a, laravel::Result<Document>> {
        Box::pin(async move {
            if !self.drafts.lock().await.tracking {
                return self.docs.change_trash(id, restoring).await;
            }
            docs::inspect(&self.docs.scope, async || {
                let mut drafts = self.drafts.lock().await;
                let live = Tree::scoped(&self.docs.scope).await?;
                let tree = drafts.tree(live.clone());
                let root = tree.find(id, Some(restoring))?;
                if restoring {
                    self.docs
                        .authorize_destination(&tree, root.parent_id.as_deref())?;
                }
                let children = tree.descendants(root, |row| {
                    row.deleted_at.is_some() == restoring
                        && (!restoring
                            || row.trash_batch_id == root.trash_batch_id
                                && root.trash_batch_id.is_some())
                });
                let action = if restoring {
                    "document.write"
                } else {
                    "document.delete"
                };
                let batch = Uuid::new_v4().to_string();
                let revision = new_token();
                let at = (!restoring).then(Timestamp::now);
                for row in std::iter::once(root).chain(children) {
                    self.require_live_read(&drafts, &live, &row.id)?;
                    self.docs.authorize(&tree, row, action)?;
                    drafts.observe_entry(live.find(&row.id, None).ok());
                    if row.is_folder {
                        drafts.observe_names(&self.docs, &live, Some(&row.id));
                    }
                    drafts.trash.insert(
                        row.id.clone(),
                        TrashState {
                            at,
                            batch: (!restoring).then(|| batch.clone()),
                            revision: revision.clone(),
                        },
                    );
                }
                let updated = drafts.current(&self.docs, id).await?;
                drafts
                    .journal
                    .push(Operation::Trash(id.to_owned(), restoring, revision, batch));
                Ok(updated)
            })
            .await
        })
    }

    fn require_live_read(&self, drafts: &Drafts, tree: &Tree, id: &str) -> laravel::Result<()> {
        if drafts.staged.contains_key(id) && !drafts.base.contains_key(id) {
            return Ok(());
        }
        self.docs
            .authorize(tree, tree.find(id, None)?, "document.read")
    }
}

impl Drafts {
    /// A read-only invocation does not retain large bodies it can never publish.
    pub(crate) fn new(scope: &WorkspaceScope, tracking: bool) -> Self {
        Self {
            tracking,
            workspace: Some(*scope),
            ..Self::default()
        }
    }

    fn tree(&self, mut tree: Tree) -> Tree {
        for row in self.staged.values() {
            tree.stage(docs::draft_header(row));
        }
        for (id, state) in &self.trash {
            tree.stage_trash(id, state.at, state.batch.clone(), &state.revision);
        }
        tree
    }

    /// Record the first authorized read, including the bytes used by appends
    /// and patches. Persisted versions are never replaced with draft versions.
    async fn current(&mut self, service: &Documents, id: &str) -> laravel::Result<Document> {
        let row = if let Some(row) = self.staged.get(id).or_else(|| self.base.get(id)) {
            (**row).clone()
        } else {
            let row = docs::document(&service.scope, id).await?;
            self.reserve(row.content.len())?;
            self.observe_entry(Some(&docs::draft_header(&row)));
            self.base.insert(id.to_owned(), Arc::new(row.clone()));
            row
        };
        let mut row = row;
        if let Some(state) = self.trash.get(id) {
            row.deleted_at = state.at;
            row.trash_batch_id.clone_from(&state.batch);
            row.content_token = Some(state.revision.clone());
        }
        Ok(row)
    }

    /// Remember the first metadata revision, even when the file has no body
    /// read (for example a directory listing or a recursively trashed child).
    pub(crate) fn observe_entry(&mut self, row: Option<&DocumentHeader>) {
        if let Some(row) = row.filter(|row| self.tracking && !self.staged.contains_key(&row.id)) {
            self.metadata
                .entry(row.id.clone())
                .or_insert_with(|| row.clone());
        }
    }

    fn observe_names(&mut self, caller: &Documents, tree: &Tree, parent: Option<&str>) {
        self.names
            .entry(parent.map(str::to_owned))
            .or_insert_with(|| tree.names(caller, parent));
    }

    /// The shell limits one read or pipe. This aggregate ceiling also bounds
    /// the first-read snapshots and write payload journal retained between steps.
    fn reserve(&mut self, bytes: usize) -> laravel::Result<()> {
        self.retained_bytes = self.retained_bytes.saturating_add(bytes);
        if self.retained_bytes > 64 * 1024 * 1024 {
            return Err(laravel::Error::new(
                422,
                ShellError::new(
                    "limit_exceeded",
                    "VFS overlay exceeds its content limit.",
                    json!({}),
                ),
            ));
        }
        Ok(())
    }

    /// Drop the working view while preserving the original versions and edits.
    pub(crate) fn prepare(self) -> PreparedDocuments {
        PreparedDocuments {
            workspace: self.workspace.map(|scope| scope.id()),
            base: self.base.into_values().map(Arc::unwrap_or_clone).collect(),
            metadata: self.metadata,
            names: self.names.into_iter().collect(),
            journal: self.journal,
        }
    }
}

impl PreparedDocuments {
    /// Validate first-read versions under the caller's workspace write lock
    /// and publish the exact journal through Docs. The caller must propagate
    /// any failure out of its transaction, including receipt/audit failures.
    pub(crate) async fn publish(self, service: &Documents) -> laravel::Result<()> {
        if self.journal.is_empty() && self.metadata.is_empty() && self.names.is_empty() {
            return Ok(());
        }
        if self.workspace != Some(service.scope.id()) {
            return Err(laravel::abort(404));
        }
        let live = Tree::scoped(&service.scope).await?;
        let bodies: BTreeMap<_, _> = self.base.iter().map(|row| (&row.id, row)).collect();
        for (id, old) in &self.metadata {
            let path = format!("/docs/by-id/{id}");
            let Ok(now) = live.find(id, None) else {
                return Err(conflict(&path, old, None, None));
            };
            service.authorize(&live, now, "document.read")?;
            let metadata_changed = !same_revision(old, now);
            if let Some(&base) = bodies.get(id) {
                let current = docs::document(&service.scope, id).await?;
                if metadata_changed || version_token(base) != version_token(&current) {
                    return Err(conflict(&path, old, Some(now), Some((base, &current))));
                }
            } else if metadata_changed {
                return Err(conflict(&path, old, Some(now), None));
            }
        }
        for (parent, names) in &self.names {
            let current = live.names(service, parent.as_deref());
            if current != *names {
                let added = current
                    .iter()
                    .filter(|entry| names.binary_search(entry).is_err())
                    .count();
                let removed = names
                    .iter()
                    .filter(|entry| current.binary_search(entry).is_err())
                    .count();
                return Err(laravel::Error::new(
                    409,
                    ShellError::new(
                        "conflict",
                        "Document directory changed while the script was running.",
                        json!({"path": parent.as_ref().map_or_else(|| "/docs".into(), |id| format!("/docs/by-id/{id}")),
                        "diff": {"entries_added": added, "entries_removed": removed}}),
                    ),
                ));
            }
        }
        for operation in self.journal {
            match operation {
                Operation::Create(id, input, revision) => {
                    service.create_at(id.clone(), input, revision).await?;
                    service.record_shell_change(id, "created", None).await?;
                }
                Operation::Edit(id, input, revision) => {
                    let current = docs::document(&service.scope, &id).await?;
                    let recursive = input
                        .parent_id
                        .as_ref()
                        .is_some_and(|parent| *parent != current.parent_id);
                    let before = service.shell_snapshot(&id, recursive).await?;
                    if !matches!(
                        service
                            .edit_at(&id, input, Some(&version_token(&current)), revision)
                            .await?,
                        Save::Saved(_)
                    ) {
                        return Err(laravel::Error::msg(
                            "Document changed during VFS publication.",
                        ));
                    }
                    service
                        .record_shell_change(id, "updated", Some(before))
                        .await?;
                }
                Operation::Trash(id, restoring, revision, batch) => {
                    let before = service.shell_snapshot(&id, true).await?;
                    service
                        .change_trash_at(&id, restoring, Some((&revision, &batch)))
                        .await?;
                    service
                        .record_shell_change(
                            id,
                            if restoring { "restored" } else { "deleted" },
                            Some(before),
                        )
                        .await?;
                }
            }
        }
        Ok(())
    }
}

fn same_revision(base: &DocumentHeader, live: &DocumentHeader) -> bool {
    base.content_token == live.content_token
        && base.updated_at == live.updated_at
        && base.deleted_at == live.deleted_at
        && base.parent_id == live.parent_id
        && base.title == live.title
        && base.is_folder == live.is_folder
}

/// Report observed and current metadata and, when available, a bounded text
/// diff. Only a document that still passed its read check can supply bytes.
fn conflict(
    path: &str,
    old: &DocumentHeader,
    now: Option<&DocumentHeader>,
    bodies: Option<(&Document, &Document)>,
) -> laravel::Error {
    let patch = bodies.and_then(|(old, now)| {
        let before = old.content.as_bytes();
        let after = now.content.as_bytes();
        if before.len().saturating_add(after.len()) > 8192 {
            return None;
        }
        LineDiff::new(before, after, DiffOptions::default())
            .ok()
            .map(|diff| String::from_utf8_lossy(&diff.unified("base", "current", 2)).into_owned())
    });
    let metadata = |row: &DocumentHeader| {
        json!({
            "version": row.content_token, "updated_at": row.updated_at,
            "title": row.title, "parent_id": row.parent_id,
        })
    };
    laravel::Error::new(
        409,
        ShellError::new(
            "conflict",
            "Document changed while the script was running.",
            json!({"path": path, "diff": {
                "base": metadata(old), "current": now.map(metadata), "patch": patch,
            }}),
        ),
    )
}
