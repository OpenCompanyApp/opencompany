//! Resolve approval records with the same authorization engine used by the runtime.
//! An approved record only resumes its existing exact-call binding. Runtime
//! admission and dispatch re-evaluate the represented human and tool policy.

use laravel::http::StatusCode;
use opencompany_authz::{
    Decision, Effect, Request,
    facts::{Resource, ResourceKind},
    ledger::{EntryKind, LedgerEntry},
};
use serde_json::{Value, json};

use super::{WorkAccess, conflict, purge, resolve_actor, timestamp};
use crate::{
    domains::{chat::not_found, events::EventRoute, runtime::approvals::resume_resolved_step},
    http::{
        api_v1::{ErrorCode, problem},
        auth::{AuthorizationLedger, AuthorizedWorkspace},
    },
    models::{
        runtime::{RuntimeApproval, find_approval},
        work::approvals as repository,
    },
};

/// Resolve the approval only after the current caller can see its channel.
pub(crate) async fn visible(access: &WorkAccess<'_>, id: &str) -> laravel::Result<RuntimeApproval> {
    if id.is_empty() || id.chars().count() > 255 || id.contains('\0') {
        return Err(not_found());
    }
    let record = find_approval(access.scope(), id)
        .await?
        .ok_or_else(not_found)?;
    access.require_visible(record.channel_id.as_deref()).await?;
    Ok(record)
}

/// Build the policy facts shared by the read-only capability hint and the claim.
fn policy(workspace: &AuthorizedWorkspace, actor: &str, approval: &RuntimeApproval) -> Decision {
    let mut facts = workspace.facts().clone();
    facts.resource = Some(Resource {
        id: approval.id.clone(),
        workspace_id: Some(approval.workspace_id.to_string()),
        kind: ResourceKind::Approval {
            requester_id: Some(approval.requester_id.clone()),
        },
    });
    opencompany_authz::decide(
        &Request {
            actor: Some(actor.to_owned()),
            workspace: Some(workspace.scope().id().to_string()),
            action: "approval.resolve".into(),
            ..Request::default()
        },
        &facts,
    )
}

/// Authorize before claiming. Persist the ledger for both successful and
/// refused attempts, even if a concurrent resolver already changed the row.
pub(crate) async fn resolve(
    access: &WorkAccess<'_>,
    id: &str,
    status: &str,
) -> laravel::Result<RuntimeApproval> {
    let scope = access.scope();
    visible(access, id).await?;
    let responder = access.principal.id();
    let result = scope
        .serialize(async || {
            let mut row = repository::lock_approval(scope, id)
                .await?
                .ok_or_else(not_found)?;
            // Refresh membership under the workspace lock before claiming.
            let workspace = AuthorizedWorkspace::read_for_human(responder, scope.id()).await?;
            WorkAccess::new(&workspace, access.principal)
                .require_visible(row.channel_id.as_deref())
                .await?;
            let decision = policy(&workspace, responder, &row);
            AuthorizationLedger::record(
                scope,
                LedgerEntry {
                    workspace_id: scope.id().to_string(),
                    sequence: 0,
                    kind: EntryKind::Decision,
                    action: "approval.resolve".into(),
                    effect: decision.effect,
                    reason_code: decision.reason_code.into(),
                    reason: Some(decision.reason.clone()),
                    actor_type: access.principal.identity().kind().as_str().into(),
                    actor_id: Some(responder.to_owned()),
                    on_behalf_of_id: None,
                    resource_type: Some("approval".into()),
                    resource_id: Some(id.to_owned()),
                    policy_version: decision.policy_version.into(),
                    policy_hash: opencompany_authz::policy_hash()?,
                    correlation_id: None,
                    run_id: row.run_id().map(|run| run.to_string()),
                    details: Value::Null,
                    trace: Some(decision.trace.clone()),
                    occurred_at: laravel::now().timestamp().to_string(),
                },
            )
            .await?;

            if decision.effect != Effect::Allow {
                return Ok(Err(problem(
                    StatusCode::FORBIDDEN,
                    ErrorCode::AuthorizationReason(decision.reason_code.into()),
                    decision.reason,
                )));
            }
            if row.effective_status() == "expired" {
                if row.status == "pending" {
                    repository::expire(scope, &mut row).await?;
                    emit(access, &row, "expired").await?;
                }
                return Ok(Err(conflict("This approval has expired.")));
            }
            if row.status != "pending" {
                if status == "approved" && purge::file_in_progress(&row) {
                    return Ok(Ok(row));
                }
                return Ok(Err(conflict("This approval has already been resolved.")));
            }
            if row.kind == "purge"
                && status == "approved"
                && let Err(error) = Box::pin(purge::apply_approved(scope, &row)).await
            {
                return match error.status() {
                    StatusCode::CONFLICT | StatusCode::FORBIDDEN => Ok(Err(error)),
                    _ => Err(error),
                };
            }
            let mut row = repository::claim(scope, id, responder, status).await?;
            if row.kind == "purge" && status == "approved" && !purge::file_in_progress(&row) {
                repository::complete_purge(scope, &mut row).await?;
            }
            emit(access, &row, "resolved").await?;
            Ok(Ok(row))
        })
        .await??;

    if status == "approved" && purge::file_in_progress(&result) {
        return Box::pin(purge::finish_approved_file(access, &result.id)).await;
    }

    // Run after commit. This callback cannot lift a manual pause, and handles
    // resolution racing the worker's transition to approval wait.
    resume_resolved_step(scope, &result.id).await?;
    Ok(result)
}

/// Publish the SPA invalidation without its tool input or any expanded scope.
pub(crate) async fn emit(
    access: &WorkAccess<'_>,
    row: &RuntimeApproval,
    action: &str,
) -> laravel::Result<()> {
    access
        .append(
            "approval.updated",
            EventRoute::Approval {
                approval_id: row.id.parse()?,
            },
            row.channel_id.as_deref(),
            json!({
                "action": action,
                "approval": {"id": row.id, "workspace_id": row.workspace_id, "status": row.status}
            }),
        )
        .await
}

/// Public preview of the immutable request. Executable data and arbitrary
/// legacy preview blobs never leave the runtime boundary.
pub(crate) async fn resource(
    access: &WorkAccess<'_>,
    row: RuntimeApproval,
) -> laravel::Result<Value> {
    let requester = resolve_actor(access.scope(), Some(&row.requester_id)).await?;
    let responder = resolve_actor(access.scope(), row.responded_by_id.as_deref()).await?;
    let can_answer = policy(access.workspace, access.principal.id(), &row).effect == Effect::Allow;
    let can_resolve = row.effective_status() == "pending" && can_answer;
    let amount = row
        .amount
        .as_ref()
        .and_then(|number| number.to_string().parse::<f64>().ok());
    let vfs = row
        .tool_execution_context
        .as_ref()
        .and_then(|value| value.get("vfs_approval"));
    let subject = vfs
        .and_then(|value| value.get("subject"))
        .and_then(Value::as_str)
        .map(redact);
    let scope = vfs
        .and_then(|value| value.get("approval_tool"))
        .and_then(Value::as_str)
        .map(redact)
        .or_else(|| row.run_id().map(|_| "once".into()));
    let detail = vfs.map(|data| {
        let operation = data["operation"]
            .as_str()
            .map_or_else(|| "unknown".into(), redact);
        let subject = subject.as_deref().unwrap_or("unknown");
        let tool = scope.as_deref().unwrap_or("unknown");
        format!("Operation: {operation}\nSubject: {subject}\nApproval tool: {tool}")
    });
    let purge =
        purge::PurgeTarget::from_approval(&row).map(|target| target.preview(&row, can_answer));
    Ok(json!({
        "id": row.id, "type": row.kind, "status": row.effective_status(), "title": redact(&row.title),
        "description": redact(&row.description), "amount": amount,
        "requester_id": row.requester_id, "requester": requester,
        "responder_id": row.responded_by_id, "responder": responder, "channel_id": row.channel_id,
        "created_at": timestamp(row.created_at), "responded_at": timestamp(row.responded_at),
        "source": if purge.is_some() { Some("workspace_trash") } else { vfs.map(|_| "vfs") }, "subject": subject,
        "scope": scope, "details": detail, "can_resolve": can_resolve,
        "expires_at": timestamp(row.expires_at), "purge": purge,
    }))
}

/// Legacy request captions can contain provider credentials. Keep ordinary
/// prose and paths, but conceal the whole caption on a credential marker.
pub(super) fn redact(value: &str) -> String {
    use std::sync::LazyLock;
    static SECRET: LazyLock<Result<regex::Regex, regex::Error>> = LazyLock::new(|| {
        regex::Regex::new(
            r#"(?i)(?:\b(?:bearer|basic)\s+[A-Za-z0-9._~+/=-]{8,}|\b(?:password|passwd|passphrase|pwd|secret|token|api[_-]?key|authorization|auth|cookie|credential|signature|otp|access[_-]?key|private[_-]?key|client[_-]?secret|session[_-]?id)[\w-]*[\\'"\s]*[:=]|-----BEGIN [A-Z ]*PRIVATE KEY-----|\b(?:sk[-_]|rk[-_]|pk[-_]|gh[pousr]_|github_pat_|glpat-|xox[abposr]-|AKIA|ASIA|AIza|eyJ)[A-Za-z0-9_-]{10,})"#,
        )
    });
    if SECRET
        .as_ref()
        .is_ok_and(|pattern| !pattern.is_match(value))
    {
        value.into()
    } else {
        "[redacted]".into()
    }
}
