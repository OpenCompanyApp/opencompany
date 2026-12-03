//! Commit the Files purge claim before deleting bytes so storage failures can
//! be retried on the same target, approval and idempotency key.

use laravel::{Result, http::StatusCode};
use serde_json::{Value, json};

use crate::{
    config::files::FileSettings,
    domains::{
        events::EventLog,
        files::{self, trash},
    },
    http::auth::{AuthorizedWorkspace, Principal},
    models::{
        files as rows,
        runtime::{RuntimeApproval, find_approval},
        workspace_scope::WorkspaceScope,
    },
};

use super::{
    Area, PurgeTarget, WorkAccess, approvals, conflict, current_writer, pending_response,
    record_purge, replay_response, repository, requires_approval,
};

/// Use a Work approval in Team and Company. A direct Personal receipt
/// reserves a specific trash claim and is emitted only after storage succeeds.
pub(crate) async fn request_file(
    workspace: &AuthorizedWorkspace,
    principal: &Principal,
    id: &str,
    key: &str,
) -> Result<(u16, Value)> {
    let scope = workspace.scope();
    let path = format!("DELETE /files/{id}/purge");
    let (status, body) = replay_response(scope, principal.id(), &path, key, &Value::Null, || {
        Box::pin(async move {
            let workspace = current_writer(scope, principal.id()).await?;
            let access = WorkAccess::new(&workspace, principal);
            files::mutate(scope, || async {
                let root = trash::root(scope, id).await?;
                let prior = active_file(scope, root.purge_approval_id.as_deref()).await?;
                if let Some(row) =
                    prior.filter(|row| row.status == "approved" || requires_approval(&workspace))
                {
                    return pending_response(&access, row).await;
                }
                if root.purge_started_at.is_some() && root.purge_approval_id.is_some() {
                    return Err(conflict(
                        "Permanent removal is bound to an existing approval.",
                    ));
                }
                if root.purge_started_at.is_some() || !requires_approval(&workspace) {
                    rows::set_purge_approval(scope, id, None).await?;
                    trash::claim(scope, root).await?;
                    let claimed = trash::root(scope, id).await?;
                    return Ok((204, claim_receipt(&claimed)));
                }
                let name = trash::original_name(&root).unwrap_or(&root.name).to_owned();
                let target = PurgeTarget {
                    area: Area::Files,
                    item_id: id.into(),
                    item_name: name,
                    item_count: trash::count_purge_items(scope, root).await?,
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
                rows::set_purge_approval(scope, id, Some(&row.id)).await?;
                approvals::emit(&access, &row, "created").await?;
                pending_response(&access, row).await
            })
            .await
        })
    })
    .await?;
    // A committed PHP 204 means the file was already removed. Avok's own
    // internal 204 receipt has the claim metadata needed for storage retry.
    if status == 204 && !body.is_null() {
        scope
            .serialize(async || {
                current_writer(scope, principal.id()).await?;
                let Some(root) = rows::any_trashed(scope, id).await? else {
                    return Ok(());
                };
                if root.purge_started_at.is_none()
                    || root.purge_approval_id.is_some()
                    || claim_receipt(&root) != body
                {
                    return Err(conflict(
                        "This receipt no longer applies to the current file purge.",
                    ));
                }
                let log = laravel::resolve::<EventLog>().await?;
                let settings = laravel::resolve::<FileSettings>().await?;
                trash::finish_purge(scope, &log, &settings, Some(principal.id()), id).await?;
                record_purge(scope, "file", id, Some(principal.id()), None, None).await?;
                Ok(())
            })
            .await?;
    }
    Ok((status, body))
}

/// Internal receipt binding for the claimed trash visit. HTTP 204 never
/// returns this metadata.
fn claim_receipt(root: &rows::WorkspaceFile) -> Value {
    json!({
        "started_at": root.purge_started_at.map(|at| at.to_string()),
        "batch": root.trash_batch_id,
    })
}

/// A linked file approval remains active while its approved operation drains.
pub(crate) async fn active_file(
    scope: &WorkspaceScope,
    id: Option<&str>,
) -> Result<Option<RuntimeApproval>> {
    let Some(id) = id else { return Ok(None) };
    Ok(find_approval(scope, id)
        .await?
        .filter(|row| row.kind == "purge" && (row.is_open() || file_in_progress(row))))
}

/// The approved decision can be resumed only for Files.
pub(crate) fn file_in_progress(row: &RuntimeApproval) -> bool {
    row.status == "approved"
        && row.purge_completed_at.is_none()
        && PurgeTarget::from_approval(row).is_some_and(|target| matches!(target.area, Area::Files))
}

/// Bind the irrevocable storage claim to this exact approved trash visit.
pub(super) async fn claim_approved_file(
    scope: &WorkspaceScope,
    id: &str,
    approval: &str,
) -> Result<()> {
    files::mutate(scope, || async {
        let root = checked_root(scope, id, approval).await?;
        if root.purge_started_at.is_some() {
            return Err(conflict("Permanent removal has already started."));
        }
        trash::claim(scope, root).await
    })
    .await
}

/// Continue an authorized claim after the decision commits. The completion
/// marker and audit evidence commit together with deletion of the file rows.
pub(crate) async fn finish_approved_file(
    workspace: &AuthorizedWorkspace,
    responder: &str,
    id: &str,
) -> Result<RuntimeApproval> {
    let scope = workspace.scope();
    scope
        .serialize(async || {
            let mut row = repository::lock_approval(scope, id)
                .await?
                .ok_or_else(|| laravel::abort(404))?;
            let Some(target) = PurgeTarget::from_approval(&row).filter(|_| file_in_progress(&row))
            else {
                return Err(conflict("This approval has already been resolved."));
            };
            let principal = target.on_behalf_of_user_id.as_deref();
            current_writer(scope, &row.requester_id).await?;
            if let Some(principal) = principal {
                current_writer(scope, principal).await?;
            }
            let root = checked_root(scope, &target.item_id, &row.id).await?;
            if root.purge_started_at.is_none() {
                return Err(conflict("The original file purge claim is unavailable."));
            }
            let log = laravel::resolve::<EventLog>().await?;
            let settings = laravel::resolve::<FileSettings>().await?;
            trash::finish_purge(scope, &log, &settings, Some(&row.requester_id), &root.id).await?;
            record_purge(
                scope,
                "file",
                &root.id,
                Some(&row.requester_id),
                principal,
                Some(id),
            )
            .await?;
            repository::complete_purge(scope, &mut row).await?;
            approvals::emit_for_human(workspace, responder, &row, "completed").await?;
            Ok(row)
        })
        .await
}

async fn checked_root(
    scope: &WorkspaceScope,
    id: &str,
    approval: &str,
) -> Result<rows::WorkspaceFile> {
    let stale = || conflict("This approval no longer applies to the current trash entry.");
    let root = trash::root(scope, id).await.map_err(|error| {
        if error.status() == StatusCode::NOT_FOUND {
            stale()
        } else {
            error
        }
    })?;
    if root.purge_approval_id.as_deref() != Some(approval) {
        return Err(stale());
    }
    Ok(root)
}
