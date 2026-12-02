//! Append disclosure-safe run and task state events from their write transaction.

use laravel::str::Uuid;
use opencompany_stream::Id;
use serde_json::{Value, json};

use crate::{
    domains::events::{
        Actor, ActorType, Causality, EventAudience, EventEnvelope, EventLog, EventRoute,
    },
    models::workspace_scope::WorkspaceScope,
};

use super::AgentRun;

/// Publish the run state and a task update when that transition affected the
/// visible task. The parent's transaction commits or rolls back both entries.
pub(super) async fn transition(
    scope: &WorkspaceScope,
    run: &AgentRun,
    state: &str,
    task_state: Option<&str>,
) -> laravel::Result<()> {
    let identity = Uuid::new_v4();
    let payload = json!({"run_id": run.id, "task_id": run.task_id, "status": state});
    append(scope, run, &format!("run.{state}"), payload, identity, None).await?;
    if let Some(task_state) = task_state {
        let payload = json!({"id": run.task_id, "status": task_state, "run_id": run.id});
        append(
            scope,
            run,
            "task.updated",
            payload,
            identity,
            Some(EventRoute::Task {
                task_id: run.task_id.to_string().parse()?,
            }),
        )
        .await?;
    }
    Ok(())
}

/// Record a tool's durable checkpoint without its arguments, outputs or
/// provider replay data.
pub(super) async fn tool_completed(
    scope: &WorkspaceScope,
    run: &AgentRun,
    id: Uuid,
    name: &str,
    sequence: i32,
) -> laravel::Result<()> {
    let payload = json!({"run_id": run.id, "tool": name, "sequence": sequence});
    append(scope, run, "run.tool_completed", payload, id, None).await
}

/// Record a pending approval without exposing arguments or secret-bearing data.
pub(super) async fn approval_requested(
    scope: &WorkspaceScope,
    run: &AgentRun,
    approval: Uuid,
    tool: &str,
) -> laravel::Result<()> {
    let payload = json!({"run_id": run.id, "id": approval, "tool": tool, "status": "pending"});
    let route = EventRoute::Approval {
        approval_id: approval.to_string().parse()?,
    };
    append(
        scope,
        run,
        "approval.requested",
        payload,
        approval,
        Some(route),
    )
    .await
}

/// Validate routing identifiers and use the shared event-log transaction API.
async fn append(
    scope: &WorkspaceScope,
    run: &AgentRun,
    event_type: &str,
    payload: Value,
    event_key: Uuid,
    route: Option<EventRoute>,
) -> laravel::Result<()> {
    let actor_id = run.agent_id.as_deref().and_then(|id| id.parse::<Id>().ok());
    let actor = Actor {
        kind: if actor_id.is_some() {
            ActorType::Agent
        } else {
            ActorType::System
        },
        id: actor_id,
    };
    let channel = run.channel_id.as_deref().and_then(|id| id.parse().ok());
    let audience = if let Some(channel_id) = channel {
        EventAudience::Channel { channel_id }
    } else if let Some(user_id) = run
        .on_behalf_of_user_id
        .as_deref()
        .and_then(|id| id.parse().ok())
    {
        EventAudience::Recipient { user_id }
    } else {
        EventAudience::Internal
    };
    let mut envelope = EventEnvelope::new(
        event_type.parse()?,
        "agent-runtime".parse()?,
        actor,
        audience,
    );
    let run_id: Id = run.id.to_string().parse()?;
    envelope.run_id = Some(run.id);
    envelope.source_ref = Some(run_id.clone());
    envelope.causality = Causality::from_event(
        run.causality_id.unwrap_or(run.id),
        u32::try_from(run.causality_depth)?,
        None,
    );
    envelope.idempotency_key = Some(format!("runtime:{event_type}:{event_key}"));
    envelope.route = Some(route.unwrap_or(EventRoute::Run { run_id }));
    envelope.payload = Some(payload.clone());
    envelope.public_payload = Some(payload);
    laravel::resolve::<EventLog>()
        .await?
        .append_current(scope, envelope)
        .await?;
    Ok(())
}

/// Publish the roster's working/idle transition in the same commit as the
/// routine lease. Preserve the agent's current task label and omit routine
/// instructions and channel details from the workspace-wide roster event.
pub(super) async fn routine_agent_status(
    scope: &WorkspaceScope,
    run: &AgentRun,
    agent: &crate::models::agents::Agent,
    status: &str,
) -> laravel::Result<()> {
    use crate::models::agents::{self, ProfileChanges};
    let agent = agents::write_profile(
        scope,
        agent,
        ProfileChanges {
            status: Some(status.into()),
            ..Default::default()
        },
    )
    .await?;
    let mut event = EventEnvelope::new(
        "agent.status.updated".parse()?,
        "agent-runtime".parse()?,
        Actor {
            kind: ActorType::Agent,
            id: Some(agent.id.parse()?),
        },
        EventAudience::Workspace,
    );
    let payload =
        json!({"id": agent.id, "status": agent.status, "current_task": agent.current_task});
    event.causality = Causality::from_event(
        run.causality_id.unwrap_or(run.id),
        u32::try_from(run.causality_depth)?,
        None,
    );
    event.run_id = Some(run.id);
    event.route = Some(EventRoute::AgentStatus);
    event.payload = Some(payload.clone());
    event.public_payload = Some(payload);
    laravel::resolve::<EventLog>()
        .await?
        .append_current(scope, event)
        .await?;
    Ok(())
}
