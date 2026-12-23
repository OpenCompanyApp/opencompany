//! Governed document mutations shared by the API, agent tools and the VFS.

mod attachments;
pub(crate) use attachments::DocumentAttachment;
mod comments;
pub use comments::{CreateComment, EditComment};
pub(crate) mod overlay;
mod policy;
mod purge;
pub(crate) mod run_changes;

use std::collections::BTreeMap;

use laravel::{str::Uuid, time::Timestamp, validation::InvalidInput};
use opencompany_authz::{Facts, facts::Actor as PolicyActor};
use serde::Deserialize;
use serde_json::json;
use sha2::{Digest, Sha256};

use crate::{
    domains::{
        events::{Actor, ActorType, Causality, EventAudience, EventEnvelope, EventLog},
        memory,
    },
    http::auth::{AuthorizedWorkspace, Principal, runtime_facts},
    models::{
        docs::{self, Document, DocumentHeader, Version},
        workspace_scope::WorkspaceScope,
        workspaces,
    },
};

use policy::Tree;

/// A caller with resolved workspace membership or trusted agent identity.
/// On-behalf-of identity is included in every authorization engine decision.
pub struct Documents {
    scope: WorkspaceScope,
    actor: String,
    on_behalf_of: Option<String>,
    facts: Facts,
    run: Option<(Uuid, Causality)>,
}

/// Current readable tree plus matched document IDs. The mount owns names.
pub(crate) struct VfsSearchView {
    pub headers: Vec<DocumentHeader>,
    pub matching: Vec<String>,
}

/// Supported stored content formats. The service preserves bytes as supplied.
#[derive(Clone, Copy, Deserialize, serde::Serialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum Format {
    #[default]
    Markdown,
    Html,
}

impl Format {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Markdown => "markdown",
            Self::Html => "html",
        }
    }
}

/// Initial document fields and optional inherited sharing restrictions.
#[derive(Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub struct Create {
    pub title: String,
    pub content: Option<String>,
    #[serde(default)]
    pub content_format: Format,
    pub parent_id: Option<String>,
    #[serde(default)]
    pub is_folder: bool,
    pub color: Option<String>,
    pub icon: Option<String>,
    #[serde(default)]
    pub viewer_ids: Vec<String>,
    #[serde(default)]
    pub editor_ids: Vec<String>,
}

/// Document changes. For nullable fields, outer None means omitted.
#[derive(Default, Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub struct Edit {
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub title: Option<String>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub content: Option<Option<String>>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub content_format: Option<Format>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub parent_id: Option<Option<String>>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub color: Option<Option<String>>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub icon: Option<Option<String>>,
    #[serde(default)]
    pub save_version: bool,
    pub change_description: Option<String>,
}

/// Preserve an explicit JSON null on a PATCH field whose inner type permits it.
pub(crate) fn present<'de, D: serde::Deserializer<'de>, T: Deserialize<'de>>(
    d: D,
) -> Result<Option<T>, D::Error> {
    T::deserialize(d).map(Some)
}

/// Result of a version-guarded write. Conflict rows were authorized and loaded
/// under the same lock as the comparison. No changes were made on conflict.
pub enum Save {
    Saved(Document),
    Conflict {
        current: Document,
        missing_base: bool,
    },
}

/// The canonical API and VFS version token. Legacy rows retain the PHP token
/// until their first Avok write. New writes advance even within one second.
pub fn version_token(document: &Document) -> String {
    document.content_token.clone().unwrap_or_else(|| {
        let updated = document
            .updated_at
            .map_or_else(String::new, |time| time.to_string().replace('Z', "+00:00"));
        let digest = hex::encode(Sha256::digest(document.content.as_bytes()));
        hex::encode(Sha256::digest(format!("{updated}|{digest}")))
    })
}

/// A fresh version token in the form the API contract promises. Every writer of
/// `documents.content_token` uses it, including identity and memory files.
pub(crate) fn new_token() -> String {
    hex::encode(Sha256::digest(Uuid::new_v4().as_bytes()))
}

impl Documents {
    /// Bind an already authorized HTTP workspace and its authenticated principal.
    pub(crate) fn for_http(workspace: &AuthorizedWorkspace, principal: &Principal) -> Self {
        Self::for_human(workspace, principal.id())
    }

    /// Reuse a workspace authorization after verifying a download grant subject.
    pub(crate) fn for_human(workspace: &AuthorizedWorkspace, actor: &str) -> Self {
        Self {
            scope: *workspace.scope(),
            actor: actor.to_owned(),
            on_behalf_of: None,
            facts: workspace.facts().clone(),
            run: None,
        }
    }

    /// Resolve a trusted runtime agent and its optional represented human.
    /// Callers receive errors for an absent agent or a denied resource action.
    pub async fn for_agent(
        scope: &WorkspaceScope,
        agent: &str,
        on_behalf_of: Option<&str>,
    ) -> laravel::Result<Self> {
        let mut facts = runtime_facts(scope, agent, on_behalf_of).await?;
        facts.context = docs::folder_grants(scope, agent).await?;
        Ok(Self {
            scope: *scope,
            actor: agent.to_owned(),
            on_behalf_of: on_behalf_of.map(str::to_owned),
            facts,
            run: None,
        })
    }

    /// Associate domain events and history with the authenticated runtime run.
    pub(crate) fn for_run(mut self, run: Uuid, causality: Causality) -> Self {
        self.run = Some((run, causality));
        self
    }

    /// List matching tree entries after the document policy has filtered them.
    pub async fn list(
        &self,
        parent: Option<&str>,
        trashed: bool,
    ) -> laravel::Result<Vec<DocumentHeader>> {
        let tree = Tree::scoped(&self.scope).await?;
        if let Some(id) = parent {
            let folder = tree.find(id, None)?;
            if !trashed && folder.deleted_at.is_some() {
                return Err(laravel::abort(404));
            }
            self.authorize(&tree, folder, "document.read")?;
        }
        Ok(tree.into_visible(self, |doc| {
            doc.deleted_at.is_some() == trashed
                && parent.is_none_or(|parent| doc.parent_id.as_deref() == Some(parent))
        }))
    }

    /// The outermost folders in which this caller may create documents.
    pub(crate) async fn writable_folders(&self) -> laravel::Result<Vec<String>> {
        let tree = Tree::scoped(&self.scope).await?;
        Ok(tree.outermost_writable(self))
    }

    /// Query the index with a snapshot of the caller's readable active documents.
    /// Recheck every offered result after provider work and merge literal matches.
    pub async fn search(&self, query: &str) -> laravel::Result<Vec<DocumentHeader>> {
        check_length("query", query, 2, 255)?;
        let allowed = Tree::scoped(&self.scope)
            .await?
            .into_visible(self, |doc| !doc.is_folder && doc.deleted_at.is_none())
            .into_iter()
            .map(|doc| doc.id)
            .collect::<Vec<_>>();
        let ranked = memory::search(&self.scope, &allowed, query, 20, 0.3)
            .await
            .unwrap_or_default()
            .into_iter()
            .map(|hit| hit.document_id)
            .collect::<Vec<_>>();
        Box::pin(self.merge_search_hits(query, &ranked)).await
    }

    /// Return only literal matches for the PHP Code Mode keyword contract.
    pub(crate) async fn keyword_search(&self, query: &str) -> laravel::Result<Vec<DocumentHeader>> {
        check_length("query", query, 1, 255)?;
        self.merge_search_hits(query, &[]).await
    }

    /// Resolve a live Docs subtree under the caller's read policy before
    /// asking memory for local literal hints. System folders are excluded.
    pub(crate) async fn vfs_literal_candidates(
        &self,
        root: Option<&str>,
        needle: &str,
        ignore_case: bool,
        max_depth: usize,
        max_files: usize,
    ) -> laravel::Result<VfsSearchView> {
        let headers: Vec<_> = self
            .list(None, false)
            .await?
            .into_iter()
            .filter(|doc| !doc.is_system)
            .collect();
        let by_id: BTreeMap<_, _> = headers.iter().map(|doc| (doc.id.as_str(), doc)).collect();
        let allowed: Vec<_> = headers
            .iter()
            .filter(|doc| {
                if doc.is_folder {
                    return false;
                }
                let mut parent = doc.parent_id.as_deref();
                for _ in 0..max_depth {
                    if parent == root {
                        return true;
                    }
                    let Some(folder) = parent
                        .and_then(|id| by_id.get(id))
                        .filter(|doc| doc.is_folder)
                    else {
                        return false;
                    };
                    parent = folder.parent_id.as_deref();
                }
                false
            })
            .map(|doc| doc.id.as_str())
            .collect();
        let matching =
            memory::literal_documents(&self.scope, &allowed, needle, ignore_case, max_files)
                .await?;
        Ok(VfsSearchView { headers, matching })
    }

    /// Reserve the first ten positions for readable literal matches and
    /// supplement them with distinct index hits, as the v1 contract requires.
    async fn merge_search_hits(
        &self,
        query: &str,
        semantic_ids: &[String],
    ) -> laravel::Result<Vec<DocumentHeader>> {
        docs::inspect(&self.scope, async || {
            let mut tree = Tree::scoped(&self.scope).await?;
            let mut results = Vec::new();
            for doc in docs::text_matches(&self.scope, query).await? {
                if self.authorize(&tree, &doc, "document.read").is_ok() {
                    results.push(tree.take(&doc.id)?);
                    if results.len() == 10 {
                        break;
                    }
                }
            }
            for id in semantic_ids {
                if let Ok(doc) = tree.find(id, Some(false))
                    && !doc.is_folder
                    && self.authorize(&tree, doc, "document.read").is_ok()
                {
                    results.push(tree.take(id)?);
                    if results.len() == 20 {
                        break;
                    }
                }
            }
            Ok(results)
        })
        .await
    }

    /// Read active content after checking the whole sharing chain.
    pub async fn read(&self, id: &str) -> laravel::Result<Document> {
        docs::inspect(&self.scope, async || {
            let tree = Tree::scoped(&self.scope).await?;
            self.authorize(&tree, tree.find(id, Some(false))?, "document.read")?;
            docs::document(&self.scope, id).await
        })
        .await
    }

    /// Return a deleted document through the same ancestry and sharing gate.
    pub(crate) async fn read_trashed(&self, id: &str) -> laravel::Result<Document> {
        docs::inspect(&self.scope, async || {
            let tree = Tree::scoped(&self.scope).await?;
            self.authorize(&tree, tree.find(id, Some(true))?, "document.read")?;
            docs::document(&self.scope, id).await
        })
        .await
    }

    /// Create at the root or inside a writable folder, with validated share targets.
    pub async fn create(&self, input: Create) -> laravel::Result<Document> {
        self.create_at(Uuid::new_v4().to_string(), input, new_token())
            .await
    }

    /// Keep a server-assigned draft ID stable when publishing a VFS change set.
    async fn create_at(
        &self,
        id: String,
        mut input: Create,
        revision: String,
    ) -> laravel::Result<Document> {
        use std::collections::{BTreeMap, BTreeSet};

        check_length("title", &input.title, 1, 255)?;
        optional_length("parent_id", input.parent_id.as_deref(), 1, 255)?;
        optional_length("color", input.color.as_deref(), 0, 255)?;
        optional_length("icon", input.icon.as_deref(), 0, 255)?;
        let mut shares = BTreeMap::new();
        for (field, ids, role) in [
            (
                "viewer_ids",
                std::mem::take(&mut input.viewer_ids),
                "viewer",
            ),
            (
                "editor_ids",
                std::mem::take(&mut input.editor_ids),
                "editor",
            ),
        ] {
            if ids.len() > 100 || ids.iter().collect::<BTreeSet<_>>().len() != ids.len() {
                return Err(InvalidInput::new()
                    .with(field, "Supply up to 100 distinct IDs.")
                    .into());
            }
            for id in ids {
                check_length(field, &id, 1, 255)?;
                shares.insert(id, role);
            }
        }

        docs::mutate(&self.scope, async || {
            let tree = Tree::scoped(&self.scope).await?;
            self.authorize_destination(&tree, input.parent_id.as_deref())?;
            let ids = shares.keys().cloned().collect::<Vec<_>>();
            if workspaces::participants(&self.scope, &ids).await?.len() != ids.len() {
                return Err(laravel::abort(404));
            }
            let document =
                docs::insert_document(&self.scope, id, input, &self.actor, revision).await?;
            for (id, role) in shares {
                docs::share(&self.scope, &document.id, &id, role).await?;
            }
            self.event("document.created", &document.id, &document.id)
                .await?;
            memory::queue_document(&self.scope, &document).await?;
            Ok(document)
        })
        .await
    }

    /// Edit or move a document. Content and format writes use the same
    /// precondition here regardless of the transport that invokes it.
    pub async fn edit(&self, id: &str, input: Edit, base: Option<&str>) -> laravel::Result<Save> {
        self.edit_at(id, input, base, new_token()).await
    }

    /// Use the staged revision when publishing a VFS edit.
    async fn edit_at(
        &self,
        id: &str,
        input: Edit,
        base: Option<&str>,
        token: String,
    ) -> laravel::Result<Save> {
        optional_length("title", input.title.as_deref(), 1, 255)?;
        optional_length(
            "parent_id",
            input.parent_id.as_ref().and_then(Option::as_deref),
            1,
            255,
        )?;
        optional_length(
            "color",
            input.color.as_ref().and_then(Option::as_deref),
            0,
            255,
        )?;
        optional_length(
            "icon",
            input.icon.as_ref().and_then(Option::as_deref),
            0,
            255,
        )?;
        optional_length(
            "change_description",
            input.change_description.as_deref(),
            0,
            2000,
        )?;
        docs::mutate(&self.scope, async || {
            let tree = Tree::scoped(&self.scope).await?;
            let doc = tree.find(id, Some(false))?;
            self.authorize(&tree, doc, "document.write")?;
            if let Some(parent) = &input.parent_id
                && *parent != doc.parent_id
            {
                self.authorize_move(&tree, doc, parent.as_deref())?;
            }

            let doc = docs::document(&self.scope, id).await?;
            let index_changed = input.content.is_some()
                || input.content_format.is_some()
                || input.parent_id.is_some();
            let content_write = input.content.is_some() || input.content_format.is_some();
            if (content_write || base.is_some()) && base != Some(version_token(&doc).as_str()) {
                return Ok(Save::Conflict {
                    current: doc,
                    missing_base: base.is_none(),
                });
            }
            if input.save_version && !doc.content.is_empty() {
                docs::snapshot(
                    &self.scope,
                    &doc,
                    &self.actor,
                    input.change_description.as_deref(),
                    self.run.as_ref().map(|(run, _)| docs::SnapshotRun {
                        id: *run,
                        before: version_token(&doc),
                        after: &token,
                    }),
                )
                .await?;
            }
            let updated = docs::edit_document(&self.scope, id, input, token).await?;
            self.event("document.updated", id, id).await?;
            if index_changed {
                memory::queue_document(&self.scope, &updated).await?;
            }
            Ok(Save::Saved(updated))
        })
        .await
    }

    /// Move an active document, enforcing source policy, destination policy and cycle checks.
    pub async fn move_to(&self, id: &str, parent: Option<String>) -> laravel::Result<Save> {
        self.edit(
            id,
            Edit {
                parent_id: Some(parent),
                ..Edit::default()
            },
            None,
        )
        .await
    }

    /// Describe the exact live subtree after checking the requester's delete
    /// access on every affected document. The caller holds the workspace lock.
    pub(crate) async fn trash_selection(
        &self,
        id: &str,
    ) -> laravel::Result<(Vec<crate::models::docs::DocumentHeader>, Option<String>)> {
        let tree = Tree::scoped(&self.scope).await?;
        let root = tree.find(id, Some(false))?;
        let location = root
            .parent_id
            .as_deref()
            .map(|parent| tree.find(parent, Some(false)))
            .transpose()?
            .map(|parent| parent.title.clone());
        let selection = std::iter::once(root)
            .chain(tree.descendants(root, |row| row.deleted_at.is_none()))
            .map(|row| {
                self.authorize(&tree, row, "document.delete")?;
                Ok(row.clone())
            })
            .collect::<laravel::Result<_>>()?;
        Ok((selection, location))
    }

    /// Check every affected document, including documents already in trash.
    pub(crate) async fn require_trash_visibility(&self, ids: &[String]) -> laravel::Result<()> {
        if ids.is_empty() {
            return Err(laravel::abort(404));
        }
        let tree = Tree::scoped(&self.scope).await?;
        for id in ids {
            let row = tree.find(id, None)?;
            self.authorize(&tree, row, "document.read")?;
        }
        Ok(())
    }

    /// Move the live subtree into one batch after checking every touched document.
    pub async fn trash(&self, id: &str) -> laravel::Result<()> {
        self.change_trash(id, false).await?;
        Ok(())
    }

    /// Restore the selected item and descendants from the same trash batch.
    pub async fn restore(&self, id: &str) -> laravel::Result<Document> {
        self.change_trash(id, true).await
    }

    async fn change_trash(&self, id: &str, restoring: bool) -> laravel::Result<Document> {
        self.change_trash_at(id, restoring, None).await
    }

    /// The VFS supplies the root revision and batch ID from its staged view.
    async fn change_trash_at(
        &self,
        id: &str,
        restoring: bool,
        staged: Option<(&str, &str)>,
    ) -> laravel::Result<Document> {
        docs::mutate(&self.scope, async || {
            let tree = Tree::scoped(&self.scope).await?;
            let root = tree.find(id, Some(restoring))?;
            let action = if restoring {
                "document.write"
            } else {
                "document.delete"
            };
            self.authorize(&tree, root, action)?;
            if restoring {
                self.authorize_destination(&tree, root.parent_id.as_deref())?;
            }
            let descendants = tree.descendants(root, |row| {
                row.deleted_at.is_some() == restoring
                    && (!restoring
                        || root.trash_batch_id.is_some()
                            && root.trash_batch_id == row.trash_batch_id)
            });
            for child in &descendants {
                self.authorize(&tree, child, action)?;
            }
            let now = Timestamp::now();
            let batch = (!restoring).then(|| {
                staged.map_or_else(|| Uuid::new_v4().to_string(), |(_, batch)| batch.to_owned())
            });
            let mut root_row = None;
            for row in std::iter::once(root).chain(descendants) {
                let updated = docs::set_trash(
                    &self.scope,
                    &row.id,
                    batch.as_deref(),
                    &self.actor,
                    now,
                    staged.map_or_else(new_token, |(revision, _)| revision.to_owned()),
                )
                .await?;
                let kind = if restoring {
                    "document.restored"
                } else {
                    "document.trashed"
                };
                self.event(kind, &row.id, &row.id).await?;
                memory::queue_document(&self.scope, &updated).await?;
                if row.id == id {
                    root_row = Some(updated);
                }
            }
            root_row.ok_or_else(|| laravel::abort(404))
        })
        .await
    }

    /// List the history of a readable active document.
    pub async fn versions(&self, id: &str) -> laravel::Result<Vec<Version>> {
        docs::inspect(&self.scope, async || {
            self.read(id).await?;
            docs::versions(&self.scope, id).await
        })
        .await
    }

    /// Read an immutable snapshot through its authorized document.
    pub async fn version(&self, id: &str, version: &str) -> laravel::Result<Version> {
        docs::inspect(&self.scope, async || {
            self.read(id).await?;
            docs::version(&self.scope, id, version).await
        })
        .await
    }

    /// Snapshot the replaced state and restore only the selected content and format.
    pub async fn restore_version(
        &self,
        id: &str,
        version: &str,
        base: Option<&str>,
    ) -> laravel::Result<Save> {
        docs::mutate(&self.scope, async || {
            let tree = Tree::scoped(&self.scope).await?;
            let doc = tree.find(id, Some(false))?;
            self.authorize(&tree, doc, "document.write")?;
            let doc = docs::document(&self.scope, id).await?;
            let snapshot = docs::version(&self.scope, id, version).await?;
            if base != Some(version_token(&doc).as_str()) {
                return Ok(Save::Conflict {
                    current: doc,
                    missing_base: base.is_none(),
                });
            }
            let description = format!(
                "Auto-saved before restoring version {}",
                snapshot.version_number
            );
            docs::snapshot(&self.scope, &doc, &self.actor, Some(&description), None).await?;
            let updated = docs::replace_content(&self.scope, id, snapshot, new_token()).await?;
            self.event("document.version_restored", id, version).await?;
            memory::queue_document(&self.scope, &updated).await?;
            Ok(Save::Saved(updated))
        })
        .await
    }

    /// Append without exposing existence or titles of shared documents to the
    /// workspace-wide stream. Document topics need a document-aware audience.
    async fn event(&self, kind: &str, document: &str, record: &str) -> laravel::Result<()> {
        let actor_kind = if matches!(
            self.facts.actors.get(&self.actor),
            Some(PolicyActor::Agent(_))
        ) {
            ActorType::Agent
        } else {
            ActorType::Human
        };
        let mut event = EventEnvelope::new(
            kind.parse()?,
            "docs".parse()?,
            Actor {
                kind: actor_kind,
                id: self.actor.parse().ok(),
            },
            EventAudience::Internal,
        );
        event.payload = Some(
            json!({"document_id": document, "record_id": record, "on_behalf_of": self.on_behalf_of}),
        );
        if let Some((run, causality)) = self.run {
            event.run_id = Some(run);
            event.causality = causality;
        }
        EventLog::default()
            .append_current(&self.scope, event)
            .await?;
        Ok(())
    }
}

/// Validate schema string lengths without silently truncating Unicode input.
pub(crate) fn check_length(
    field: &str,
    value: &str,
    min: usize,
    max: usize,
) -> laravel::Result<()> {
    if !(min..=max).contains(&value.chars().count()) || (min > 0 && value.trim().is_empty()) {
        return Err(InvalidInput::new()
            .with(field, format!("Supply between {min} and {max} characters."))
            .into());
    }
    Ok(())
}

pub(crate) fn optional_length(
    field: &str,
    value: Option<&str>,
    min: usize,
    max: usize,
) -> laravel::Result<()> {
    value.map_or(Ok(()), |value| check_length(field, value, min, max))
}
