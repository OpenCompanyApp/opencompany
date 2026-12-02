//! Build document and ancestor share facts for the shared authorization engine.

use std::collections::{BTreeMap, BTreeSet};

use laravel::http::StatusCode;
use opencompany_authz::{
    Effect, Request,
    facts::{Document as DocumentFacts, DocumentNode, Resource, ResourceKind, ShareRole},
};

use super::Documents;
use crate::{
    http::api_v1::{ErrorCode, problem},
    models::{
        docs::{self, DocumentHeader},
        workspace_scope::WorkspaceScope,
    },
};

/// Scoped graph snapshot. Mutation callers load this after their workspace lock.
pub(super) struct Tree {
    documents: BTreeMap<String, DocumentHeader>,
    shares: BTreeMap<String, BTreeMap<String, ShareRole>>,
}

impl Tree {
    /// Load document rows and shares in bounded query count, regardless of depth.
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
        })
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

    pub(super) fn facts(&self, doc: &DocumentHeader) -> laravel::Result<DocumentFacts> {
        Ok(DocumentFacts {
            is_folder: doc.is_folder,
            is_system: doc.is_system,
            author_id: Some(doc.author_id.clone()),
            chain: self
                .ancestry(&doc.id)?
                .into_iter()
                .map(|node| DocumentNode {
                    id: node.id.clone(),
                    author_id: Some(node.author_id.clone()),
                    shares: self.shares.get(&node.id).cloned().unwrap_or_default(),
                })
                .collect(),
        })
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
