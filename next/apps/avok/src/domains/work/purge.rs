//! Govern permanent removal through the Work decision and receipt lifecycle.

use laravel::{Result, http::StatusCode, str::Uuid, time::Timestamp};
use opencompany_authz::{
    Effect, Request,
    ledger::{EntryKind, LedgerEntry},
    policy::{ActionClass, preset_gate},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::{
    domains::events::{Actor, ActorType, EventAudience, EventEnvelope, EventLog, EventRoute},
    http::{
        api_v1::{ErrorCode, problem},
        auth::{AuthorizationLedger, AuthorizedWorkspace, Principal},
    },
    models::{
        runtime::{RuntimeApproval, find_approval},
        tables::repository as tables,
        work::{approvals as repository, replay_response},
        workspace_scope::WorkspaceScope,
    },
};

use super::{WorkAccess, approvals, conflict, timestamp};

mod files;
mod routines;
pub(crate) use files::{active_file, file_in_progress, finish_approved_file, request_file};
pub(crate) use routines::request_routine;

/// Determine whether this workspace requires human review for a new purge.
pub(crate) fn requires_approval(workspace: &AuthorizedWorkspace) -> bool {
    preset_gate(ActionClass::Purge, workspace.facts().workspace.preset) != Effect::Allow
}

/// Project a Work decision with the caller's current resolution capability.
pub(super) async fn pending_response(
    access: &WorkAccess<'_>,
    row: RuntimeApproval,
) -> Result<(u16, Value)> {
    let workspace = access.scope().id();
    let url = format!("/api/v1/workspaces/{workspace}/approvals/{}", row.id);
    Ok((
        202,
        json!({
            "approval": approvals::resource(access, row).await?,
            "approval_url": url,
            "decision_url": format!("{url}/decide"),
            "approver_roles": ["owner", "admin", "approver"],
            "watch_channel": format!("workspace.{workspace}.approvals"),
        }),
    ))
}

/// The governed root type stored in the PHP-compatible approval context.
#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Area {
    Files,
    Routines,
    Tables,
}

impl Area {
    fn path(self) -> &'static str {
        match self {
            Self::Files => "files",
            Self::Routines => "routines",
            Self::Tables => "tables",
        }
    }
}

/// A trash visit is pinned by the approval pointer on its root. Restoring
/// then trashing the same ID clears the pointer and makes any old card stale.
#[derive(Deserialize, Serialize)]
pub(crate) struct PurgeTarget {
    area: Area,
    item_id: String,
    item_name: String,
    item_count: u32,
    on_behalf_of_user_id: Option<String>,
}

impl PurgeTarget {
    pub(crate) fn from_approval(row: &RuntimeApproval) -> Option<Self> {
        (row.kind == "purge").then_some(())?;
        serde_json::from_value(row.tool_execution_context.clone()?).ok()
    }

    pub(crate) fn preview(&self, row: &RuntimeApproval, can_answer: bool) -> Value {
        json!({
            "area": self.area, "item_id": self.item_id,
            "item_name": approvals::redact(&self.item_name), "item_count": self.item_count,
            "completed_at": timestamp(row.purge_completed_at), "can_retry": can_answer && file_in_progress(row),
        })
    }
}

/// Authorize before replaying a receipt. A fresh request locks the trash
/// root before linking a decision or deleting it. A committed 204 can still
/// be replayed after the rows have been removed.
pub(crate) async fn request_table(
    workspace: &AuthorizedWorkspace,
    principal: &Principal,
    table: Uuid,
    key: &str,
) -> Result<(u16, Value)> {
    let path = format!("DELETE /tables/{table}/purge");
    replay_response(
        workspace.scope(),
        principal.id(),
        &path,
        key,
        &Value::Null,
        || {
            Box::pin(async move {
                let workspace = current_writer(workspace.scope(), principal.id()).await?;
                let scope = workspace.scope();
                let root = tables::lock_table_state(scope, table, true).await?;
                let access = WorkAccess::new(&workspace, principal);
                if preset_gate(ActionClass::Purge, workspace.facts().workspace.preset)
                    == Effect::Allow
                {
                    finish_table(scope, table, Some(principal.id()), None, None).await?;
                    return Ok((204, Value::Null));
                }
                let existing = pending(scope, root.purge_approval_id.as_deref()).await?;
                let approval = if let Some(row) = existing {
                    row
                } else {
                    let target = PurgeTarget {
                        area: Area::Tables,
                        item_id: table.to_string(),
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
                    tables::attach_purge(scope, table, &row.id).await?;
                    approvals::emit(&access, &row, "created").await?;
                    row
                };
                pending_response(&access, approval).await
            })
        },
    )
    .await
}

/// Return only the active governed decision. Expired and rejected cards
/// remain in Work history and do not hold the target.
pub(crate) async fn pending(
    scope: &WorkspaceScope,
    id: Option<&str>,
) -> Result<Option<RuntimeApproval>> {
    let Some(id) = id else { return Ok(None) };
    Ok(find_approval(scope, id)
        .await?
        .filter(|row| row.kind == "purge" && row.is_open()))
}

/// Recheck the original identities against current write policy. The caller
/// has already separately authorized the responder and locked the card.
pub(crate) async fn apply_approved(scope: &WorkspaceScope, row: &RuntimeApproval) -> Result<()> {
    let stale = || conflict("This approval no longer applies to the current trash entry.");
    let target = PurgeTarget::from_approval(row).ok_or_else(stale)?;
    current_writer(scope, &row.requester_id).await?;
    if let Some(principal) = target.on_behalf_of_user_id.as_deref() {
        current_writer(scope, principal).await?;
    }
    match target.area {
        Area::Files => files::claim_approved_file(scope, &target.item_id, &row.id).await?,
        Area::Routines => routines::apply_approved(scope, &target, row).await?,
        Area::Tables => {
            let table: Uuid = target.item_id.parse().map_err(|_| stale())?;
            let root = tables::lock_table_state(scope, table, true)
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
            finish_table(
                scope,
                table,
                Some(&row.requester_id),
                target.on_behalf_of_user_id.as_deref(),
                Some(&row.id),
            )
            .await?;
        }
    }
    Ok(())
}

/// Load fresh workspace and role facts, failing equally for an agent or a
/// removed member. A represented human must pass the same write check.
pub(super) async fn current_writer(
    scope: &WorkspaceScope,
    actor: &str,
) -> Result<AuthorizedWorkspace> {
    let workspace = AuthorizedWorkspace::read_for_human(actor, scope.id())
        .await
        .map_err(|error| {
            if error.status() == StatusCode::NOT_FOUND {
                problem(
                    StatusCode::FORBIDDEN,
                    ErrorCode::Forbidden,
                    "The original requester can no longer purge this entry.",
                )
            } else {
                error
            }
        })?;
    let decision = opencompany_authz::decide(
        &Request {
            workspace: Some(scope.id().to_string()),
            actor: Some(actor.into()),
            action: "workspace.write".into(),
            ..Request::default()
        },
        workspace.facts(),
    );
    if decision.effect != Effect::Allow {
        return Err(problem(
            StatusCode::FORBIDDEN,
            ErrorCode::AuthorizationReason(decision.reason_code.into()),
            decision.reason,
        ));
    }
    Ok(workspace)
}

/// Remove a locked table and record its event and audit evidence in the
/// caller's transaction, including for automatic Personal retention.
pub(crate) async fn finish_table(
    scope: &WorkspaceScope,
    table: Uuid,
    actor: Option<&str>,
    represented: Option<&str>,
    approval: Option<&str>,
) -> Result<()> {
    tables::remove_table(scope, table).await?;
    let details = json!({"approval_id":approval,"on_behalf_of_id":represented});
    record_purge(
        scope,
        "table",
        &table.to_string(),
        actor,
        represented,
        approval,
    )
    .await?;
    let mut event = EventEnvelope::new(
        "table.purge".parse()?,
        "workspace_trash".parse()?,
        Actor {
            kind: if actor.is_some() {
                ActorType::Human
            } else {
                ActorType::System
            },
            id: actor.map(str::parse).transpose()?,
        },
        EventAudience::Workspace,
    );
    event.route = Some(EventRoute::Object);
    event.subject = Some(format!(
        "/api/v1/workspaces/{}/{}/{}",
        scope.id(),
        Area::Tables.path(),
        table
    ));
    event.payload = Some(details);
    laravel::resolve::<EventLog>()
        .await?
        .append_current(scope, event)
        .await?;
    Ok(())
}

/// Record evidence for a completed purge without retaining its content.
pub(crate) async fn record_purge(
    scope: &WorkspaceScope,
    resource_type: &str,
    item: &str,
    actor: Option<&str>,
    represented: Option<&str>,
    approval: Option<&str>,
) -> Result<()> {
    record_transition(
        scope,
        resource_type,
        item,
        actor,
        represented,
        approval,
        "purged",
    )
    .await
}

/// Attribute a completed lifecycle transition to the original requester.
/// The replay receipt and this audit entry share the primitive's transaction.
pub(super) async fn record_transition(
    scope: &WorkspaceScope,
    resource_type: &str,
    item: &str,
    actor: Option<&str>,
    represented: Option<&str>,
    approval: Option<&str>,
    transition: &str,
) -> Result<()> {
    let details = json!({"approval_id":approval,"on_behalf_of_id":represented});
    AuthorizationLedger::record(
        scope,
        LedgerEntry {
            workspace_id: scope.id().to_string(),
            sequence: 0,
            kind: EntryKind::SecurityChange,
            action: format!("trash.{transition}"),
            effect: Effect::Allow,
            reason_code: transition.into(),
            reason: None,
            actor_type: if actor.is_some() { "human" } else { "system" }.into(),
            actor_id: actor.map(str::to_owned),
            on_behalf_of_id: represented.map(str::to_owned),
            resource_type: Some(resource_type.into()),
            resource_id: Some(item.to_owned()),
            policy_version: opencompany_authz::VERSION.into(),
            policy_hash: opencompany_authz::policy_hash()?,
            correlation_id: None,
            run_id: None,
            details,
            trace: None,
            occurred_at: Timestamp::now().to_string(),
        },
    )
    .await?;
    Ok(())
}
