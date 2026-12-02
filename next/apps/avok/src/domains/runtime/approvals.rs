//! Bridge exact tool approval requests to the shared Work approval records.

use async_trait::async_trait;
use laravel::str::Uuid;
use opencompany_ai::ToolCall;
use opencompany_authz::{
    Decision, Effect, Facts, Request,
    facts::{Actor, Human, Resource, ResourceKind},
};

use crate::models::{
    global_tables,
    runtime::{RuntimeApproval, ToolPosition, request_approval},
    workspace_scope::WorkspaceScope,
};

use super::{
    tools::{Approval, ApprovalHook, CallSlot, ToolContext},
    worker::ProcessAgentRun,
};

/// Approval lookup and creation for runtime-owned steps. Human decisions
/// still enter through the Work resolver and its decision ledger.
pub struct WorkApprovalHook;

#[async_trait]
impl ApprovalHook for WorkApprovalHook {
    async fn resolve(
        &self,
        context: &ToolContext<'_>,
        slot: &CallSlot,
        call: &ToolCall,
        signature: &str,
        _: &Decision,
    ) -> laravel::Result<Approval> {
        let Some(row) = request_approval(
            context.scope,
            context.lease(),
            ToolPosition {
                surface: slot.surface.as_str(),
                sequence: slot.sequence,
                name: &call.name,
                signature,
                invocation: &call.id,
            },
        )
        .await?
        else {
            return Ok(Approval::Denied);
        };
        match row.status.as_str() {
            "pending" => Ok(Approval::Pending(Uuid::parse_str(&row.id)?)),
            "approved" if valid_human_decision(context.scope, &row).await? => {
                Ok(Approval::Approved)
            }
            _ => Ok(Approval::Denied),
        }
    }
}

/// Notify the runtime after Work commits a human decision. Legacy approvals
/// without an exact step binding stay in Work's own execution path.
pub async fn resume_resolved_step(scope: &WorkspaceScope, approval: &str) -> laravel::Result<bool> {
    let Some(row) = scope.find::<RuntimeApproval>(approval.to_owned()).await? else {
        return Ok(false);
    };
    let Some(id) = row.run_id() else {
        return Ok(false);
    };
    if !matches!(row.status.as_str(), "approved" | "rejected")
        || !valid_human_decision(scope, &row).await?
    {
        return Ok(false);
    }
    let Some(run) = crate::models::runtime::find_run(scope, id).await? else {
        return Ok(false);
    };
    if run.agent_id.as_deref() != Some(row.requester_id.as_str())
        || run.channel_id != row.channel_id
    {
        return Ok(false);
    }
    ProcessAgentRun::queue_approval_resume(scope, id).await
}

/// Recheck that the recorded responder is an authorized human in this
/// workspace. Legacy orphaned or manually forged non-human decisions fail shut.
async fn valid_human_decision(
    scope: &WorkspaceScope,
    row: &RuntimeApproval,
) -> laravel::Result<bool> {
    let Some(responder) = row
        .responded_by_id
        .as_ref()
        .filter(|_| row.responded_at.is_some())
    else {
        return Ok(false);
    };
    let Some((workspace, role)) = global_tables::workspace_facts(responder, scope.id()).await?
    else {
        return Ok(false);
    };
    let request = Request {
        workspace: Some(workspace.id.clone()),
        actor: Some(responder.clone()),
        action: "approval.resolve".into(),
        ..Request::default()
    };
    let facts = Facts {
        resource: Some(Resource {
            id: row.id.clone(),
            workspace_id: Some(workspace.id.clone()),
            kind: ResourceKind::Approval {
                requester_id: Some(row.requester_id.clone()),
            },
        }),
        workspace,
        now: None,
        actors: [(
            responder.clone(),
            Actor::Human(Human {
                workspace_role: Some(role),
                ..Human::default()
            }),
        )]
        .into(),
        context: Default::default(),
    };
    Ok(opencompany_authz::decide(&request, &facts).effect == Effect::Allow)
}
