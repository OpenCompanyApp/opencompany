//! Build document and ancestor share facts for the shared authorization engine.

use std::collections::{BTreeMap, BTreeSet};

use laravel::{http::StatusCode, validation::InvalidInput};
use opencompany_authz::{
    Effect, Request,
    facts::{
        Actor as PolicyActor, Document as DocumentFacts, DocumentNode, Resource, ResourceKind,
        ShareRole,
    },
};

use super::Documents;
use crate::{
    http::api_v1::{ErrorCode, problem},
    models::{
        agents,
        docs::{self, DocumentHeader},
        workspace_scope::WorkspaceScope,
    },
};

/// Scoped graph snapshot. Mutation callers load this after their workspace lock.
#[derive(Clone)]
pub(super) struct Tree {
    documents: BTreeMap<String, DocumentHeader>,
    shares: BTreeMap<String, BTreeMap<String, ShareRole>>,
    /// Managers of the agents that use each agent document folder.
    agents: BTreeMap<String, Vec<String>>,
}

impl Tree {
    /// Load document rows, shares and agent managers in bounded query count,
    /// regardless of depth.
    pub(super) async fn scoped(scope: &WorkspaceScope) -> laravel::Result<Self> {
        let mut shares = BTreeMap::<_, BTreeMap<_, _>>::new();
        // Keep the hierarchy and its shares on the same side of each mutation.
        let (documents, permissions) = docs::graph(scope).await?;
        for share in permissions {
            let role = if share.role == "editor" {
                ShareRole::Editor
            } else {
                ShareRole::Viewer
            };
            shares
                .entry(share.document_id)
                .or_default()
                .insert(share.user_id, role);
        }
        Ok(Self {
            documents: documents
                .into_iter()
                .map(|doc| (doc.id.clone(), doc))
                .collect(),
            shares,
            agents: agents::folder_managers(scope).await?,
        })
    }

    /// Replace the policy projection of one staged document in this invocation.
    pub(super) fn stage(&mut self, doc: DocumentHeader) {
        self.documents.insert(doc.id.clone(), doc);
    }

    /// Overlay the current trash state while retaining ancestry and shares.
    pub(super) fn stage_trash(
        &mut self,
        id: &str,
        at: Option<laravel::time::Timestamp>,
        batch: Option<String>,
        revision: &str,
    ) {
        if let Some(row) = self.documents.get_mut(id) {
            row.deleted_at = at;
            row.trash_batch_id = batch;
            row.content_token = Some(revision.to_owned());
        }
    }

    /// Capture the live names in a directory before a path-based mutation.
    pub(super) fn names(
        &self,
        caller: &Documents,
        parent: Option<&str>,
    ) -> Vec<(String, String, bool)> {
        self.documents
            .values()
            .filter(|doc| {
                doc.deleted_at.is_none()
                    && !doc.is_system
                    && doc.parent_id.as_deref() == parent
                    && caller.authorize(self, doc, "document.read").is_ok()
            })
            .map(|doc| (doc.id.clone(), doc.title.clone(), doc.is_folder))
            .collect()
    }

    /// Folders open for new documents whose parent is not. Everything below a
    /// writable folder follows from it, so callers need only the top ones.
    pub(super) fn outermost_writable(&self, caller: &Documents) -> Vec<String> {
        let writable: BTreeSet<_> = self
            .documents
            .values()
            .filter(|doc| {
                doc.is_folder
                    && doc.deleted_at.is_none()
                    && caller.authorize(self, doc, "document.create").is_ok()
            })
            .map(|doc| doc.id.as_str())
            .collect();
        writable
            .iter()
            .filter(|id| {
                self.documents[**id]
                    .parent_id
                    .as_deref()
                    .is_none_or(|parent| !writable.contains(parent))
            })
            .map(|id| (*id).to_owned())
            .collect()
    }

    /// Resolve within a requested trash state, with identical failures for missing IDs.
    pub(super) fn find(&self, id: &str, trashed: Option<bool>) -> laravel::Result<&DocumentHeader> {
        self.documents
            .get(id)
            .filter(|doc| trashed.is_none_or(|value| doc.deleted_at.is_some() == value))
            .ok_or_else(|| laravel::abort(404))
    }

    /// Transfer the authorized row to the caller.
    pub(super) fn take(&mut self, id: &str) -> laravel::Result<DocumentHeader> {
        self.documents.remove(id).ok_or_else(|| laravel::abort(404))
    }

    /// Fail closed on cycles or an invalid parent outside the authorized graph.
    pub(super) fn ancestry(&self, id: &str) -> laravel::Result<Vec<&DocumentHeader>> {
        let mut seen = BTreeSet::new();
        let mut path = Vec::new();
        let mut current = Some(id);
        while let Some(id) = current {
            let row = self.find(id, None)?;
            if !seen.insert(id) {
                return Err(laravel::abort(404));
            }
            path.push(row);
            current = row.parent_id.as_deref();
        }
        Ok(path)
    }

    /// Traverse descendants through rows that satisfy the caller's batch filter.
    pub(super) fn descendants(
        &self,
        root: &DocumentHeader,
        include: impl Fn(&DocumentHeader) -> bool,
    ) -> Vec<&DocumentHeader> {
        let mut children = BTreeMap::<_, Vec<_>>::new();
        for row in self
            .documents
            .values()
            .filter(|row| row.id != root.id && include(row))
        {
            if let Some(parent) = row.parent_id.as_deref() {
                children.entry(parent).or_default().push(row);
            }
        }
        let mut result = Vec::new();
        let mut todo = vec![root.id.as_str()];
        while let Some(id) = todo.pop() {
            result.extend(
                children
                    .remove(id)
                    .into_iter()
                    .flatten()
                    .inspect(|row| todo.push(&row.id)),
            );
        }
        result
    }

    /// Apply shares before pagination so denied rows do not shape any cursor or count.
    pub(super) fn into_visible(
        mut self,
        caller: &Documents,
        filter: impl Fn(&DocumentHeader) -> bool,
    ) -> Vec<DocumentHeader> {
        let readable = self
            .documents
            .values()
            .filter(|doc| filter(doc) && caller.authorize(&self, doc, "document.read").is_ok())
            .map(|doc| doc.id.clone())
            .collect::<Vec<_>>();
        readable
            .into_iter()
            .filter_map(|id| self.documents.remove(&id))
            .collect()
    }

    /// Describe one document to the policy engine. Memory files imported without
    /// the system flag inherit it from the agent folder that holds them.
    pub(super) fn facts(&self, doc: &DocumentHeader) -> laravel::Result<DocumentFacts> {
        let ancestry = self.ancestry(&doc.id)?;
        let is_system = ancestry.iter().any(|node| node.is_system);
        Ok(DocumentFacts {
            is_folder: doc.is_folder,
            is_system,
            agent_managers: if is_system {
                self.agent_managers(&ancestry)
            } else {
                Vec::new()
            },
            author_id: Some(doc.author_id.clone()),
            chain: ancestry
                .into_iter()
                .map(|node| DocumentNode {
                    id: node.id.clone(),
                    author_id: Some(node.author_id.clone()),
                    shares: self.shares.get(&node.id).cloned().unwrap_or_default(),
                })
                .collect(),
        })
    }

    /// Name the managers a system document belongs to. A document inside an
    /// agent's folder belongs to that agent. A folder above agent folders
    /// belongs to all of them. Any other system document has no manager, which
    /// leaves it to workspace admins.
    fn agent_managers(&self, ancestry: &[&DocumentHeader]) -> Vec<String> {
        if let Some(managers) = ancestry.iter().find_map(|node| self.agents.get(&node.id)) {
            return managers.clone();
        }
        let contains = |folder: &str| {
            self.ancestry(folder)
                .is_ok_and(|path| path.iter().any(|node| node.id == ancestry[0].id))
        };
        self.agents
            .iter()
            .filter(|(folder, _)| contains(folder))
            .flat_map(|(_, managers)| managers.iter().cloned())
            .collect()
    }
}

impl Documents {
    /// Preserve concealment before checking the action on the visible resource.
    pub(super) fn authorize(
        &self,
        tree: &Tree,
        doc: &DocumentHeader,
        action: &str,
    ) -> laravel::Result<()> {
        let resource = self.resource(&doc.id, ResourceKind::Document(tree.facts(doc)?));
        if self.decide("document.read", resource.clone()).effect != Effect::Allow {
            return Err(laravel::abort(404));
        }
        if action == "document.read" {
            return Ok(());
        }
        self.enforce(action, resource)
    }

    /// Recheck the whole move footprint, including inherited access on descendants.
    pub(super) fn authorize_move(
        &self,
        tree: &Tree,
        doc: &DocumentHeader,
        parent: Option<&str>,
    ) -> laravel::Result<()> {
        self.authorize_destination(tree, parent)?;
        if matches!(
            self.facts.actors.get(&self.actor),
            Some(PolicyActor::Agent(_))
        ) {
            for child in tree.descendants(doc, |row| row.deleted_at.is_none()) {
                self.authorize(tree, child, "document.write")?;
            }
        }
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
        Ok(())
    }

    pub(super) fn authorize_destination(
        &self,
        tree: &Tree,
        parent: Option<&str>,
    ) -> laravel::Result<()> {
        if let Some(id) = parent {
            let parent = tree.find(id, Some(false))?;
            return self.authorize(tree, parent, "document.create");
        }
        self.enforce(
            "document.create",
            self.resource(&self.scope.id().to_string(), ResourceKind::Workspace),
        )
    }

    pub(super) fn resource(&self, id: &str, kind: ResourceKind) -> Resource {
        Resource {
            id: id.into(),
            workspace_id: Some(self.scope.id().to_string()),
            kind,
        }
    }

    pub(super) fn enforce(&self, action: &str, resource: Resource) -> laravel::Result<()> {
        let decision = self.decide(action, resource);
        if decision.effect == Effect::Allow {
            return Ok(());
        }
        let (status, code) = if decision.effect == Effect::ApprovalRequired {
            (StatusCode::FORBIDDEN, ErrorCode::ApprovalRequired)
        } else {
            (
                StatusCode::FORBIDDEN,
                ErrorCode::AuthorizationReason(decision.reason_code.into()),
            )
        };
        Err(problem(status, code, decision.reason))
    }

    fn decide(&self, action: &str, resource: Resource) -> opencompany_authz::Decision {
        let mut facts = self.facts.clone();
        facts.resource = Some(resource);
        opencompany_authz::decide(
            &Request {
                actor: Some(self.actor.clone()),
                workspace: Some(self.scope.id().to_string()),
                on_behalf_of: self.on_behalf_of.clone(),
                action: action.to_owned(),
            },
            &facts,
        )
    }
}
