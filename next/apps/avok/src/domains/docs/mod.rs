//! Governed document mutations shared by the API, agent tools and the VFS.

mod comments;
pub use comments::{CreateComment, EditComment};
mod policy;

use laravel::{str::Uuid, time::Timestamp, validation::InvalidInput};
use opencompany_authz::{Facts, facts::Actor as PolicyActor};
use serde::Deserialize;
use serde_json::json;
use sha2::{Digest, Sha256};

use crate::{
    domains::events::{Actor, ActorType, EventAudience, EventEnvelope, EventLog},
    http::auth::{AuthorizedWorkspace, Principal, runtime_facts},
    models::{
        docs::{self, Document, Version},
        workspace_scope::{ScopedChanges, WorkspaceScope},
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
}

/// Supported stored content formats. The service preserves bytes as supplied.
#[derive(Clone, Copy, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum Format {
    #[default]
    Markdown,
    Html,
}

impl Format {
    fn as_str(self) -> &'static str {
        match self {
            Self::Markdown => "markdown",
            Self::Html => "html",
        }
    }
}

/// Initial document fields and optional inherited sharing restrictions.
#[derive(Deserialize)]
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
#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Edit {
    #[serde(default, deserialize_with = "present")]
    pub title: Option<String>,
    #[serde(default, deserialize_with = "present")]
    pub content: Option<Option<String>>,
    #[serde(default, deserialize_with = "present")]
    pub content_format: Option<Format>,
    #[serde(default, deserialize_with = "present")]
    pub parent_id: Option<Option<String>>,
    #[serde(default, deserialize_with = "present")]
    pub color: Option<Option<String>>,
    #[serde(default, deserialize_with = "present")]
    pub icon: Option<Option<String>>,
    #[serde(default)]
    pub save_version: bool,
    pub change_description: Option<String>,
}

/// Preserve an explicit JSON null on a PATCH field whose inner type permits it.
pub(super) fn present<'de, D: serde::Deserializer<'de>, T: Deserialize<'de>>(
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

fn new_token() -> String {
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
        }
    }

    /// Resolve a trusted runtime agent and its optional represented human.
    /// Callers receive errors for an absent agent or a denied resource action.
    pub async fn for_agent(
        scope: &WorkspaceScope,
        agent: &str,
        on_behalf_of: Option<&str>,
    ) -> laravel::Result<Self> {
        Ok(Self {
            scope: *scope,
            actor: agent.to_owned(),
            on_behalf_of: on_behalf_of.map(str::to_owned),
            facts: runtime_facts(scope, agent, on_behalf_of).await?,
        })
    }

    /// The authorized repository scope for projections.
    pub(crate) fn scope(&self) -> &WorkspaceScope {
        &self.scope
    }

    /// List matching tree entries after the document policy has filtered them.
    pub async fn list(
        &self,
        parent: Option<&str>,
        trashed: bool,
    ) -> laravel::Result<Vec<Document>> {
        let tree = Tree::load(&self.scope).await?;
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

    /// Rank IDs from the workspace semantic index when available, and fall
    /// back to literal title/content matching. The domain rechecks every hit
    /// before truncating results, including stale or foreign index entries.
    pub async fn search(
        &self,
        query: &str,
        semantic_ids: &[String],
    ) -> laravel::Result<Vec<Document>> {
        check_length("query", query, 2, 255)?;
        let tree = Tree::load(&self.scope).await?;
        let visible = tree.into_visible(self, |doc| doc.deleted_at.is_none() && !doc.is_folder);
        let mut by_id = visible
            .into_iter()
            .map(|doc| (doc.id.clone(), doc))
            .collect::<std::collections::BTreeMap<_, _>>();
        let ranked = semantic_ids
            .iter()
            .filter_map(|id| by_id.remove(id))
            .take(20)
            .collect::<Vec<_>>();
        if !ranked.is_empty() {
            return Ok(ranked);
        }
        let query = query.to_lowercase();
        let mut matching = by_id
            .into_values()
            .filter(|doc| {
                doc.title.to_lowercase().contains(&query)
                    || doc.content.to_lowercase().contains(&query)
            })
            .collect::<Vec<_>>();
        matching.sort_by(|left, right| {
            right
                .updated_at
                .cmp(&left.updated_at)
                .then_with(|| left.id.cmp(&right.id))
        });
        matching.truncate(10);
        Ok(matching)
    }

    /// Read active content after checking the whole sharing chain.
    pub async fn read(&self, id: &str) -> laravel::Result<Document> {
        let tree = Tree::load(&self.scope).await?;
        let doc = tree.find(id, Some(false))?;
        self.authorize(&tree, doc, "document.read")?;
        tree.take(id)
    }

    /// Create at the root or inside a writable folder, with validated share targets.
    pub async fn create(&self, input: Create) -> laravel::Result<Document> {
        use std::collections::{BTreeMap, BTreeSet};

        check_length("title", &input.title, 1, 255)?;
        optional_length("parent_id", input.parent_id.as_deref(), 1, 255)?;
        optional_length("color", input.color.as_deref(), 0, 255)?;
        optional_length("icon", input.icon.as_deref(), 0, 255)?;
        let mut shares = BTreeMap::new();
        for (field, ids, role) in [
            ("viewer_ids", input.viewer_ids, "viewer"),
            ("editor_ids", input.editor_ids, "editor"),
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
            let tree = Tree::load(&self.scope).await?;
            self.authorize_destination(&tree, input.parent_id.as_deref())?;
            let ids = shares.keys().cloned().collect::<Vec<_>>();
            if workspaces::participants(&self.scope, &ids).await?.len() != ids.len() {
                return Err(laravel::abort(404));
            }
            let now = Timestamp::now();
            let document = docs::insert_document(
                &self.scope,
                ScopedChanges::default()
                    .set(Document::title, input.title)?
                    .set(Document::author_id, &self.actor)?
                    .set(Document::content, input.content.unwrap_or_default())?
                    .set(Document::content_format, input.content_format.as_str())?
                    .set(Document::content_token, new_token())?
                    .set(Document::parent_id, input.parent_id)?
                    .set(Document::is_folder, input.is_folder)?
                    .set(Document::color, input.color)?
                    .set(Document::icon, input.icon)?
                    .set(Document::created_at, now)?
                    .set(Document::updated_at, now)?,
            )
            .await?;
            for (id, role) in shares {
                docs::share(&self.scope, &document.id, &id, role).await?;
            }
            self.event("document.created", &document.id, &document.id)
                .await?;
            Ok(document)
        })
        .await
    }

    /// Edit or move a document. Content and format writes use the same
    /// precondition here regardless of the transport that invokes it.
    pub async fn edit(&self, id: &str, input: Edit, base: Option<&str>) -> laravel::Result<Save> {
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
            let tree = Tree::load(&self.scope).await?;
            let doc = tree.find(id, Some(false))?;
            self.authorize(&tree, doc, "document.write")?;
            if let Some(parent) = &input.parent_id
                && *parent != doc.parent_id
            {
                self.authorize_destination(&tree, parent.as_deref())?;
                if let Some(parent) = parent
                    && tree
                        .ancestry(parent)?
                        .iter()
                        .any(|entry| entry.id == doc.id)
                {
                    return Err(InvalidInput::new()
                        .with("parent_id", "A document cannot be moved inside itself.")
                        .into());
                }
            }

            let content_write = input.content.is_some() || input.content_format.is_some();
            if (content_write || base.is_some()) && base != Some(version_token(doc).as_str()) {
                return Ok(Save::Conflict {
                    current: tree.take(id)?,
                    missing_base: base.is_none(),
                });
            }
            if input.save_version && !doc.content.is_empty() {
                docs::snapshot(
                    &self.scope,
                    doc,
                    &self.actor,
                    input.change_description.as_deref(),
                )
                .await?;
            }
            let mut changes = ScopedChanges::default()
                .set(Document::updated_at, Timestamp::now())?
                .set(Document::content_token, new_token())?;
            if let Some(title) = input.title {
                changes = changes.set(Document::title, title)?;
            }
            if let Some(content) = input.content {
                changes = changes.set(Document::content, content.unwrap_or_default())?;
            }
            if let Some(format) = input.content_format {
                changes = changes.set(Document::content_format, format.as_str())?;
            }
            if let Some(parent) = input.parent_id {
                changes = changes.set(Document::parent_id, parent)?;
            }
            if let Some(color) = input.color {
                changes = changes.set(Document::color, color)?;
            }
            if let Some(icon) = input.icon {
                changes = changes.set(Document::icon, icon)?;
            }
            let updated = docs::update_document(&self.scope, id, changes).await?;
            self.event("document.updated", id, id).await?;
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
        docs::mutate(&self.scope, async || {
            let tree = Tree::load(&self.scope).await?;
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
            let descendants = tree.descendants(root, restoring);
            for child in &descendants {
                self.authorize(&tree, child, action)?;
            }
            let now = Timestamp::now();
            let batch = (!restoring).then(|| Uuid::new_v4().to_string());
            let mut root_row = None;
            for row in std::iter::once(root).chain(descendants) {
                let updated = docs::update_document(
                    &self.scope,
                    &row.id,
                    ScopedChanges::default()
                        .set(Document::deleted_at, (!restoring).then_some(now))?
                        .set(
                            Document::deleted_by,
                            (!restoring).then(|| self.actor.clone()),
                        )?
                        .set(Document::trash_batch_id, batch.clone())?
                        .set(Document::updated_at, now)?
                        .set(Document::content_token, new_token())?,
                )
                .await?;
                let kind = if restoring {
                    "document.restored"
                } else {
                    "document.trashed"
                };
                self.event(kind, &row.id, &row.id).await?;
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
            let tree = Tree::load(&self.scope).await?;
            let doc = tree.find(id, Some(false))?;
            self.authorize(&tree, doc, "document.write")?;
            let snapshot = docs::version(&self.scope, id, version).await?;
            if base != Some(version_token(doc).as_str()) {
                return Ok(Save::Conflict {
                    current: tree.take(id)?,
                    missing_base: base.is_none(),
                });
            }
            let description = format!(
                "Auto-saved before restoring version {}",
                snapshot.version_number
            );
            docs::snapshot(&self.scope, doc, &self.actor, Some(&description)).await?;
            let updated = docs::update_document(
                &self.scope,
                id,
                ScopedChanges::default()
                    .set(Document::content, snapshot.content)?
                    .set(Document::content_format, snapshot.content_format)?
                    .set(Document::content_token, new_token())?
                    .set(Document::updated_at, Timestamp::now())?,
            )
            .await?;
            self.event("document.version_restored", id, version).await?;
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
