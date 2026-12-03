//! Permanent document removal for the governed trash workflow.

use laravel::http::StatusCode;
use opencompany_authz::{
    Effect,
    facts::{Actor, ResourceKind},
    policy::{ActionClass, preset_gate},
};

use super::{Documents, Tree};
use crate::{
    http::api_v1::{ErrorCode, problem},
    models::docs,
};

impl Documents {
    /// Purge a trashed document and its batch when the workspace permits
    /// immediate human purge. Team and Company require an approval workflow.
    /// This operation is separate from document delete and the VFS mount.
    pub async fn purge(&self, id: &str) -> laravel::Result<()> {
        docs::mutate(&self.scope, async || {
            let tree = Tree::scoped(&self.scope).await?;
            let root = tree.find(id, Some(true))?;
            self.authorize(&tree, root, "document.delete")?;
            self.enforce(
                "workspace.write",
                self.resource(&self.scope.id().to_string(), ResourceKind::Workspace),
            )?;
            if !matches!(self.facts.actors.get(&self.actor), Some(Actor::Human(_))) {
                return Err(problem(
                    StatusCode::FORBIDDEN,
                    ErrorCode::Forbidden,
                    "Only a human can purge a document.",
                ));
            }
            if preset_gate(ActionClass::Purge, self.facts.workspace.preset) != Effect::Allow {
                return Err(problem(
                    StatusCode::FORBIDDEN,
                    ErrorCode::ApprovalRequired,
                    "This workspace requires approval to purge documents.",
                ));
            }

            // The database cascade owns every descendant. Validate the entire
            // tree before revoking any file placement or deleting any row.
            let rows = tree.descendants(root, |_| true);
            for row in &rows {
                self.authorize(&tree, row, "document.delete")?;
                if row.deleted_at.is_none() || row.trash_batch_id != root.trash_batch_id {
                    return Err(problem(
                        StatusCode::CONFLICT,
                        ErrorCode::Conflict,
                        "Purge the other trash entries beneath this folder first.",
                    ));
                }
            }

            for row in std::iter::once(root).chain(rows) {
                for attachment in docs::attachments(&self.scope, &row.id).await? {
                    self.trash_attachment_file(attachment).await?;
                }
                self.event("document.purged", &row.id, &row.id).await?;
            }
            docs::purge(&self.scope, id).await
        })
        .await
    }
}
