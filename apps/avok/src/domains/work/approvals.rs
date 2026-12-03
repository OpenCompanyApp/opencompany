//! Resolve approval records with the same authorization engine used by the runtime.
//! An approved record only resumes its existing exact-call binding. Runtime
//! admission and dispatch re-evaluate the represented human and tool policy.

use laravel::{http::StatusCode, time::Timestamp};
use opencompany_authz::{
    Decision, Effect, Request,
    facts::{Resource, ResourceKind},
    ledger::{EntryKind, LedgerEntry},
    policy::{ActionClass, Role},
};
use serde_json::{Value, json};

use super::{WorkAccess, append_for_human, conflict, purge, resolve_actor, timestamp, trash};
use crate::{
    domains::{
        chat::{ChatAccess, invalid, not_found},
        events::EventRoute,
        runtime::{approvals::resume_resolved_step, imported_approvals},
        workspace_admin,
    },
    http::{
        api_v1::{ErrorCode, problem},
        auth::{AuthorizationLedger, AuthorizedWorkspace, Identity, Principal},
    },
    models::{
        runtime::{
            RuntimeApproval, change_set_receipts, complete_change_set, find_approval, find_run,
        },
        work::approvals as repository,
        workspace_admin::grants::{self, GrantInput},
        workspace_scope::WorkspaceScope,
    },
};

/// Read access to a requesting agent's own approvals under the represented
/// principal's current channel permissions. This capability has no resolver.
pub(crate) struct RequestedApprovals<'a> {
    scope: &'a WorkspaceScope,
    agent: &'a str,
    readable: Vec<String>,
}

impl<'a> RequestedApprovals<'a> {
    pub(crate) async fn new(
        scope: &'a WorkspaceScope,
        agent: &'a str,
        represented: Option<&str>,
    ) -> laravel::Result<Self> {
        crate::domains::workspace_view::WorkspaceView::for_agent(scope, agent, represented).await?;
        let readable = ChatAccess::for_agent(scope, agent, represented)
            .await?
            .readable_channels(None, None)
            .await?
            .into_iter()
            .map(|channel| channel.id)
            .collect();
        Ok(Self {
            scope,
            agent,
            readable,
        })
    }

    pub(crate) async fn find(&self, id: &str, pending: bool) -> laravel::Result<RuntimeApproval> {
        if id.is_empty() || id.chars().count() > 255 {
            return Err(not_found());
        }
        repository::find_requested(self.scope, &self.readable, self.agent, pending, id)
            .await?
            .ok_or_else(not_found)
    }

    pub(crate) async fn page(
        &self,
        pending: bool,
        limit: u64,
        cursor: Option<&str>,
    ) -> laravel::Result<laravel::pagination::CursorPaginator<RuntimeApproval>> {
        repository::page_requested(
            self.scope,
            &self.readable,
            self.agent,
            pending,
            limit,
            cursor,
        )
        .await
    }
}

/// Resolve the approval only after the current caller can see its channel.
pub(crate) async fn visible(access: &WorkAccess<'_>, id: &str) -> laravel::Result<RuntimeApproval> {
    let record = lookup(access.scope(), id).await?;
    require_visible(access.workspace, access.principal.id(), &record).await?;
    Ok(record)
}

async fn lookup(scope: &WorkspaceScope, id: &str) -> laravel::Result<RuntimeApproval> {
    if id.is_empty() || id.chars().count() > 255 || id.contains('\0') {
        return Err(not_found());
    }
    find_approval(scope, id).await?.ok_or_else(not_found)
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

/// Lifetime selected by a human for the server-pinned call. A one-time
/// answer is bound to the existing step, never reusable by a different slot.
#[derive(Clone, Copy, Default)]
pub(crate) enum ExceptionScope {
    #[default]
    Once,
    Run,
    Task,
    Until(Timestamp),
    Always,
}

impl ExceptionScope {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Once => "once",
            Self::Run => "run",
            Self::Task => "task",
            Self::Until(_) => "until",
            Self::Always => "always",
        }
    }

    /// Build a repeatable grant solely from persisted runtime facts. Legacy
    /// approvals and descriptive cards have no definition pin to carry forward.
    async fn grant(
        self,
        scope: &WorkspaceScope,
        row: &RuntimeApproval,
    ) -> laravel::Result<Option<(GrantInput, String)>> {
        if matches!(self, Self::Once) {
            return Ok(None);
        }
        let invalid_scope = || invalid("scope", "This approval cannot create that exception.");
        if row.change_set().is_some() {
            return Err(invalid_scope());
        }
        let pin = row.pin().ok_or_else(invalid_scope)?;
        if matches!(pin.action_class, ActionClass::Floor | ActionClass::Unknown)
            || (matches!(self, Self::Always) && !pin.action_class.permits_always_exception())
        {
            return Err(invalid_scope());
        }
        let Some(run) = find_run(scope, row.run_id().ok_or_else(invalid_scope)?)
            .await?
            .filter(|run| {
                run.agent_id.as_deref() == Some(row.requester_id.as_str())
                    && run.channel_id == row.channel_id
            })
        else {
            return Err(invalid_scope());
        };
        let expires_at = match self {
            Self::Until(expiry) if expiry.as_second() > Timestamp::now().as_second() => {
                Some(expiry)
            }
            Self::Until(_) => return Err(invalid("expires_at", "Choose a future expiry.")),
            _ => None,
        };
        Ok(Some((
            GrantInput {
                tool_slug: pin.tool,
                scope: self.as_str().into(),
                run_id: matches!(self, Self::Run).then_some(run.id),
                task_id: matches!(self, Self::Task).then_some(run.task_id),
                expires_at,
                reason: Some(format!("Approval {}", row.id)),
            },
            pin.digest,
        )))
    }
}

/// Approval responders verified by the browser API or Telegram. Telegram
/// verifies the provider proof and linked human before calling Work.
pub(crate) enum Responder<'a> {
    Principal(&'a Principal),
    TelegramHuman(&'a str),
}

/// Report whether a verified human can act on a visible approval right now.
pub(crate) async fn can_resolve(
    workspace: &AuthorizedWorkspace,
    actor: &str,
    row: &RuntimeApproval,
) -> laravel::Result<bool> {
    if row.workspace_id != workspace.scope().id()
        || !row.is_open()
        || policy(workspace, actor, row).effect != Effect::Allow
    {
        return Ok(false);
    }
    match require_visible(workspace, actor, row).await {
        Ok(()) => {
            let decisions = repository::decisions(workspace.scope(), &row.id).await?;
            Ok(!decisions.iter().any(|decision| decision.actor_id == actor))
        }
        Err(error)
            if matches!(
                error.status(),
                StatusCode::NOT_FOUND | StatusCode::FORBIDDEN
            ) =>
        {
            Ok(false)
        }
        Err(error) => Err(error),
    }
}

async fn require_visible(
    workspace: &AuthorizedWorkspace,
    actor: &str,
    row: &RuntimeApproval,
) -> laravel::Result<()> {
    if let Some(channel) = row.channel_id.as_deref() {
        ChatAccess::human(workspace, actor)
            .readable_channel(channel)
            .await?;
    }
    trash::require_visible(workspace, actor, row).await
}

/// A coherent snapshot of the locked transition, even if a second review
/// commits while the first caller is receiving its response.
pub(crate) struct Resolution {
    pub row: RuntimeApproval,
    pub decisions: Vec<repository::ApprovalDecision>,
}

/// Authorize before claiming. Persist the ledger for both successful and
/// refused attempts, even if a concurrent resolver already changed the row.
pub(crate) async fn resolve(
    workspace: &AuthorizedWorkspace,
    actor: Responder<'_>,
    id: &str,
    status: &str,
    exception: ExceptionScope,
) -> laravel::Result<Resolution> {
    let (responder, principal) = match actor {
        Responder::Principal(principal) => {
            if !matches!(principal.identity(), Identity::Human(_)) {
                return Err(problem(
                    StatusCode::FORBIDDEN,
                    ErrorCode::AuthorizationReason("approval_agent_cannot_resolve".into()),
                    "Only a human can decide an approval.",
                ));
            }
            (principal.id(), Some(principal))
        }
        Responder::TelegramHuman(human) if matches!(exception, ExceptionScope::Once) => {
            (human, None)
        }
        Responder::TelegramHuman(_) => {
            return Err(invalid("scope", "Telegram decisions apply only once."));
        }
    };
    let scope = workspace.scope();
    let row = lookup(scope, id).await?;
    require_visible(workspace, responder, &row).await?;
    if let Some(principal) = principal {
        principal.require_scope("approval.resolve")?;
    }
    let mut result = scope
        .serialize(async || {
            let mut row = repository::lock_approval(scope, id)
                .await?
                .ok_or_else(not_found)?;
            // Refresh membership under the workspace lock before claiming.
            let workspace = AuthorizedWorkspace::read_for_human(responder, scope.id()).await?;
            require_visible(&workspace, responder, &row).await?;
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
                    actor_type: principal
                        .map_or("human", |principal| principal.identity().kind().as_str())
                        .into(),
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
                if matches!(row.status.as_str(), "pending" | "partially_approved") {
                    repository::expire(scope, &mut row).await?;
                    emit_for_human(&workspace, responder, &row, "expired").await?;
                }
                return Ok(Err(conflict("This approval has expired.")));
            }
            if !row.is_open() {
                if status == "approved"
                    && matches!(exception, ExceptionScope::Once)
                    && purge::file_in_progress(&row)
                {
                    let decisions = repository::decisions(scope, &row.id).await?;
                    return Ok(Ok(Resolution { row, decisions }));
                }
                return Ok(Err(conflict("This approval has already been resolved.")));
            }
            let mut prior = repository::decisions(scope, &row.id).await?;
            if prior.iter().any(|decision| decision.actor_id == responder) {
                return Ok(Err(conflict("You have already decided this approval.")));
            }
            // A quorum approves the recorded call once. A single reviewer
            // cannot add a reusable exception to the other reviewer's consent.
            if row.required_approvals > 1 && !matches!(exception, ExceptionScope::Once) {
                return Ok(Err(invalid(
                    "scope",
                    "A quorum approves only the recorded call.",
                )));
            }
            let admin = workspace.role().is_some_and(Role::is_admin);
            let approved = prior
                .iter()
                .filter(|decision| decision.decision == "approved")
                .count();
            let enough = approved + 1 >= row.required_approvals as usize;
            if status == "approved"
                && enough
                && row.requires_admin_approval
                && !admin
                && !prior
                    .iter()
                    .any(|decision| decision.admin && decision.decision == "approved")
            {
                return Ok(Err(problem(
                    StatusCode::FORBIDDEN,
                    ErrorCode::AuthorizationReason("approval_role_required".into()),
                    "An owner or administrator must approve this action.",
                )));
            }
            let final_status = if status == "approved" && !enough {
                "partially_approved"
            } else {
                status
            };
            let grant = if final_status == "approved" {
                match exception.grant(scope, &row).await {
                    Err(error) if error.status() == StatusCode::UNPROCESSABLE_ENTITY => {
                        return Ok(Err(error));
                    }
                    result => result?,
                }
            } else {
                None
            };
            if row.kind == "purge"
                && final_status == "approved"
                && let Err(error) = Box::pin(purge::apply_approved(scope, &row)).await
            {
                return match error.status() {
                    StatusCode::CONFLICT | StatusCode::FORBIDDEN => Ok(Err(error)),
                    _ => Err(error),
                };
            }
            if row.kind == "trash" && final_status == "approved" {
                Box::pin(trash::apply_approved(scope, &row)).await?;
            }
            let actor = public_decision_actor(scope, responder).await?;
            prior.push(
                repository::record_decision(scope, &row, responder, actor, status, admin).await?,
            );
            let decision_scope = grant.as_ref().map(|_| exception.as_str());
            let mut row =
                repository::claim(scope, row, responder, final_status, decision_scope).await?;
            if row.is_open() {
                emit_for_human(&workspace, responder, &row, "decision_recorded").await?;
                return Ok(Ok(Resolution {
                    row,
                    decisions: prior,
                }));
            }
            if status == "rejected"
                && let Some(items) = row.change_set().and_then(|set| set["items"].as_array())
            {
                let receipts = change_set_receipts(items, "aborted", Some("approval_denied"));
                complete_change_set(scope, &mut row, receipts).await?;
            }
            if let Some((input, pin)) = grant {
                let principal = principal.ok_or_else(|| {
                    invalid("scope", "This approval cannot create that exception.")
                })?;
                let grant =
                    grants::issue_with_pin(scope, &row.requester_id, responder, input, Some(pin))
                        .await?;
                workspace_admin::change(
                    &workspace,
                    principal,
                    "policy_grant.issue",
                    "policy_grant",
                    &grant.id.to_string(),
                    json!({"approval_id":id, "agent_id":row.requester_id,
                           "tool_slug":grant.tool_slug,"scope":grant.scope}),
                )
                .await?;
            }
            if row.kind == "purge" {
                if status == "approved" && !purge::file_in_progress(&row) {
                    repository::complete_purge(scope, &mut row).await?;
                }
            } else if row.kind != "trash"
                && let Some(context) = Box::pin(imported_approvals::execute(scope, &row)).await?
            {
                repository::record_imported_outcome(scope, &mut row, context).await?;
            }
            emit_for_human(&workspace, responder, &row, "resolved").await?;
            Ok(Ok(Resolution {
                row,
                decisions: prior,
            }))
        })
        .await??;

    if status == "approved" && purge::file_in_progress(&result.row) {
        result.row = Box::pin(purge::finish_approved_file(
            workspace,
            responder,
            &result.row.id,
        ))
        .await?;
        return Ok(result);
    }

    // Run after commit. This callback cannot lift a manual pause, and handles
    // resolution racing the worker's transition to approval wait.
    if !result.row.is_open() {
        resume_resolved_step(scope, &result.row.id).await?;
    }
    Ok(result)
}

/// Publish the SPA invalidation without its tool input or any expanded scope.
pub(crate) async fn emit(
    access: &WorkAccess<'_>,
    row: &RuntimeApproval,
    action: &str,
) -> laravel::Result<()> {
    emit_for_human(access.workspace, access.principal.id(), row, action).await
}

pub(super) async fn emit_for_human(
    workspace: &AuthorizedWorkspace,
    actor: &str,
    row: &RuntimeApproval,
    action: &str,
) -> laravel::Result<()> {
    append_for_human(
        workspace,
        actor,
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
    let decisions = repository::decisions(access.scope(), &row.id).await?;
    resolution_resource(access, Resolution { row, decisions }).await
}

/// Project the transaction snapshot returned by a decision command.
pub(crate) async fn resolution_resource(
    access: &WorkAccess<'_>,
    Resolution { row, decisions }: Resolution,
) -> laravel::Result<Value> {
    let requester = resolve_actor(access.scope(), Some(&row.requester_id)).await?;
    let responder = resolve_actor(access.scope(), row.responded_by_id.as_deref()).await?;
    let can_answer = policy(access.workspace, access.principal.id(), &row).effect == Effect::Allow;
    let can_resolve = row.is_open()
        && can_answer
        && !decisions
            .iter()
            .any(|decision| decision.actor_id == access.principal.id());
    let decisions = project_decisions(access.scope(), &row, decisions).await?;
    let amount = row
        .amount
        .as_ref()
        .and_then(|number| number.to_string().parse::<f64>().ok());
    let vfs = row
        .tool_execution_context
        .as_ref()
        .and_then(|value| value.get("vfs_approval"));
    let change_set = row.change_set();
    let subject = vfs
        .and_then(|value| value.get("subject"))
        .and_then(Value::as_str)
        .map(redact);
    let scope = vfs
        .and_then(|value| value.get("approval_tool"))
        .and_then(Value::as_str)
        .map(redact)
        .or_else(|| {
            row.run_id().map(|_| {
                row.tool_execution_context
                    .as_ref()
                    .and_then(|context| context.get("decision_scope"))
                    .and_then(Value::as_str)
                    .unwrap_or("once")
                    .to_owned()
            })
        });
    let detail = change_set.and_then(change_set_detail).or_else(|| {
        vfs.map(|data| {
            let operation = data["operation"]
                .as_str()
                .map_or_else(|| "unknown".into(), redact);
            let subject = subject.as_deref().unwrap_or("unknown");
            let tool = scope.as_deref().unwrap_or("unknown");
            format!("Operation: {operation}\nSubject: {subject}\nApproval tool: {tool}")
        })
        .or_else(|| {
            let disposition =
                row.tool_execution_context.as_ref()?.get("execution")?["disposition"].as_str()?;
            match disposition {
                "posted" => Some("Approved message posted.".into()),
                "denied" => Some("Current permissions denied the approved action.".into()),
                "unavailable" => Some("The approved tool is unavailable for replay.".into()),
                "invalid" => Some("The recorded tool inputs could not be replayed.".into()),
                _ => None,
            }
        })
    });
    let purge =
        purge::PurgeTarget::from_approval(&row).map(|target| target.preview(&row, can_answer));
    let trash = trash::TrashTarget::from_approval(&row).map(|target| target.preview());
    Ok(json!({
        "id": row.id, "type": row.kind, "status": row.effective_status(), "title": redact(&row.title),
        "description": redact(&row.description), "amount": amount,
        "requester_id": row.requester_id, "requester": requester,
        "responder_id": row.responded_by_id, "responder": responder, "channel_id": row.channel_id,
        "created_at": timestamp(row.created_at), "responded_at": timestamp(row.responded_at),
        "source": if purge.is_some() || trash.is_some() { Some("workspace_trash") } else { change_set.or(vfs).map(|_| "vfs") }, "subject": subject,
        "scope": scope, "details": detail, "can_resolve": can_resolve,
        "expires_at": timestamp(row.expires_at), "purge": purge, "trash": trash,
        "required_approvals": row.required_approvals, "decisions": decisions,
    }))
}

/// Decision history retains a human actor even after their membership ends.
async fn public_decision_actor(scope: &WorkspaceScope, id: &str) -> laravel::Result<Value> {
    let actor = resolve_actor(scope, Some(id)).await?;
    Ok(json!({
        "id": id, "type": "human", "name": actor["name"].as_str().unwrap_or("Former member"),
        "avatar_url": actor["avatar_url"],
    }))
}

/// Legacy PHP cards used the terminal responder as their only decision.
pub(crate) async fn project_decisions(
    scope: &WorkspaceScope,
    row: &RuntimeApproval,
    decisions: Vec<repository::ApprovalDecision>,
) -> laravel::Result<Vec<Value>> {
    let missing_legacy_response = matches!(row.status.as_str(), "approved" | "rejected");
    let mut legacy_response = None;
    if missing_legacy_response
        && let (Some(actor), Some(at)) = (&row.responded_by_id, row.responded_at)
        && !decisions.iter().any(|decision| decision.actor_id == *actor)
    {
        legacy_response = Some(json!({
            "actor": public_decision_actor(scope, actor).await?,
            "decision": row.status,
            "decided_at": at.to_string(),
        }));
    }
    Ok(decisions
        .into_iter()
        .map(|decision| {
            json!({
                "actor": decision.actor,
                "decision": decision.decision,
                "decided_at": decision.decided_at.to_string(),
            })
        })
        .chain(legacy_response)
        .collect())
}

/// Display the reviewed objects, with their disposition once known.
fn change_set_detail(set: &Value) -> Option<String> {
    let items = set["receipts"]
        .as_array()
        .or_else(|| set["items"].as_array())?;
    let lines = items
        .iter()
        .map(|item| {
            let operation = item["operation"]
                .as_str()
                .map_or_else(|| "change".into(), redact);
            let kind = item["object_type"]
                .as_str()
                .map_or_else(|| "object".into(), redact);
            let id = item["object_id"].as_str().map_or_else(String::new, redact);
            let disposition = item["error_code"]
                .as_str()
                .or_else(|| item["status"].as_str());
            let label = format!("{operation} {kind} {id}").trim_end().to_owned();
            disposition.map_or(label.clone(), |status| {
                format!("{label} ({})", redact(status))
            })
        })
        .collect::<Vec<_>>();
    Some(lines.join("\n"))
}

/// Legacy request captions can contain provider credentials. Keep ordinary
/// prose and paths, but conceal the whole caption on a credential marker.
pub(crate) fn redact(value: &str) -> String {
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
