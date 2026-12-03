//! Govern purge of an editable routine while retaining its separate Work history.

use laravel::{Result, http::StatusCode};
use serde_json::Value;

use crate::{
    domains::routines,
    http::auth::{AuthorizedWorkspace, Principal},
    models::{routines as rows, runtime::RuntimeApproval, workspace_scope::WorkspaceScope},
};

use super::{
    Area, PurgeTarget, WorkAccess, approvals, conflict, current_writer, pending, pending_response,
    replay_response, repository, requires_approval,
};

/// Use a Work approval in Team and Company. Personal removes the definition
/// and records the 204 receipt in the same workspace transaction.
pub(crate) async fn request_routine(
    workspace: &AuthorizedWorkspace,
    principal: &Principal,
    id: &str,
    key: &str,
) -> Result<(u16, Value)> {
    let scope = workspace.scope();
    let path = format!("DELETE /routines/{id}/purge");
    replay_response(scope, principal.id(), &path, key, &Value::Null, || {
        Box::pin(async move {
            let workspace = current_writer(scope, principal.id()).await?;
            let root = routines::purge_root(scope, id).await?;
            if !requires_approval(&workspace) {
                routines::finish_purge(scope, id, Some(principal.id()), None, None).await?;
                return Ok((204, Value::Null));
            }
            let access = WorkAccess::new(&workspace, principal);
            if let Some(row) = pending(scope, root.purge_approval_id.as_deref()).await? {
                return pending_response(&access, row).await;
            }
            let target = PurgeTarget {
                area: Area::Routines,
                item_id: id.into(),
                item_name: root.name,
                item_count: 1,
                on_behalf_of_user_id: None,
            };
            let row = repository::insert_pending(
                scope,
                principal.id(),
                &target.item_name,
                serde_json::to_value(&target)?,
                opencompany_authz::policy::ActionClass::Purge,
                workspace.facts().workspace.preset,
            )
            .await?;
            rows::attach_purge(scope, id, &row.id).await?;
            approvals::emit(&access, &row, "created").await?;
            pending_response(&access, row).await
        })
    })
    .await
}

/// Validate the linked trash visit under lock before removing the definition.
pub(super) async fn apply_approved(
    scope: &WorkspaceScope,
    target: &PurgeTarget,
    row: &RuntimeApproval,
) -> Result<()> {
    let stale = || conflict("This approval no longer applies to the current trash entry.");
    let root = routines::purge_root(scope, &target.item_id)
        .await
        .map_err(|error| {
            if error.status() == StatusCode::NOT_FOUND {
                stale()
            } else {
                error
            }
        })?;
    if root.purge_approval_id.as_deref() != Some(&row.id) {
        return Err(stale());
    }
    routines::finish_purge(
        scope,
        &root.id,
        Some(&row.requester_id),
        target.on_behalf_of_user_id.as_deref(),
        Some(&row.id),
    )
    .await
}
