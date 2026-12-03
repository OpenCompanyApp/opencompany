//! Project authorized log events into the SPA timeline. The public timeline
//! contains subject captions and identities, with message content omitted.

use laravel::str::Uuid;
use serde_json::{Value, json};

use crate::{
    domains::events::EventRoute,
    models::{chat, work::activity::ActivityEvent, work::tasks, workspaces::participant},
};

use super::{WorkAccess, approvals::redact, resolve_actor};

/// Project a recognized log row after checking the current governing resource
/// as well as the audience filter that selected it.
pub(crate) async fn resource(
    access: &WorkAccess<'_>,
    readable: &[String],
    row: ActivityEvent,
) -> laravel::Result<Option<Value>> {
    let scope = access.scope();
    let payload = row.public_payload.unwrap_or_default();
    let route = row
        .route
        .and_then(|route| serde_json::from_value::<EventRoute>(route).ok());
    let can_read = |channel: Option<&str>| {
        channel.is_none_or(|id| readable.iter().any(|visible| id == visible))
    };
    let (kind, prefix, subject, id, label, amount) = match row.kind.as_str() {
        "message.posted" => {
            let Some(EventRoute::Message { channel_id }) = route else {
                return Ok(None);
            };
            let channel_id = channel_id.as_str();
            if !can_read(Some(channel_id))
                || row.audience.as_ref().and_then(|a| a["channel_id"].as_str()) != Some(channel_id)
            {
                return Ok(None);
            }
            let Some(channel) = chat::channel(scope, channel_id).await? else {
                return Ok(None);
            };
            (
                "message",
                "Sent message in #",
                "channel",
                channel.id,
                channel.name,
                None,
            )
        }
        "task.updated" | "run.started" | "run.completed" | "run.failed" => {
            let (kind, prefix) = match payload["action"].as_str().unwrap_or(&row.kind) {
                "started" | "run.started" => ("task_started", "Started working on: "),
                "completed" | "run.completed" => ("task_completed", "Completed task: "),
                "failed" | "run.failed" => ("task_failed", "Task failed: "),
                _ => return Ok(None),
            };
            let task = match route {
                Some(EventRoute::Task { task_id }) => task_id.as_str().parse::<Uuid>().ok(),
                Some(EventRoute::Run { .. }) => {
                    payload["task_id"].as_str().and_then(|id| id.parse().ok())
                }
                _ => None,
            };
            let Some(task) = task else {
                return Ok(None);
            };
            let Some(task) = tasks::find_task(scope, task).await? else {
                return Ok(None);
            };
            if !can_read(task.channel_id.as_deref()) {
                return Ok(None);
            }
            (
                kind,
                prefix,
                "task",
                task.id.to_string(),
                redact(&task.title),
                None,
            )
        }
        "approval.updated" | "approval.requested" => {
            let Some(EventRoute::Approval { approval_id }) = route else {
                return Ok(None);
            };
            let approval = match super::approvals::visible(access, approval_id.as_str()).await {
                Ok(row) => row,
                Err(error)
                    if matches!(
                        error.status(),
                        laravel::http::StatusCode::NOT_FOUND | laravel::http::StatusCode::FORBIDDEN
                    ) =>
                {
                    return Ok(None);
                }
                Err(error) => return Err(error),
            };
            if !can_read(approval.channel_id.as_deref()) {
                return Ok(None);
            }
            let (kind, prefix) = match payload["approval"]["status"].as_str().unwrap_or("pending") {
                "pending" => ("approval_needed", "Approval request: "),
                "approved" => ("approval_granted", "Approved: "),
                "rejected" => ("approval_rejected", "Rejected: "),
                _ => return Ok(None),
            };
            let amount = approval
                .amount
                .and_then(|value| value.to_string().parse::<f64>().ok());
            (
                kind,
                prefix,
                "approval",
                approval.id,
                redact(&approval.title),
                amount,
            )
        }
        "agent.created" | "agent.spawned" => {
            let Some(id) = payload["agent_id"].as_str().or(row.actor_id.as_deref()) else {
                return Ok(None);
            };
            let Some(agent) = participant(scope, id)
                .await?
                .filter(|agent| agent.kind == "agent")
            else {
                return Ok(None);
            };
            (
                "agent_spawned",
                "Agent ",
                "agent",
                agent.id,
                agent.name,
                None,
            )
        }
        _ => return Ok(None),
    };
    let suffix = if kind == "agent_spawned" {
        " was created"
    } else {
        ""
    };
    Ok(Some(json!({
        "id": row.id, "type": kind, "description": format!("{prefix}{label}{suffix}"),
        "actor_id": row.actor_id, "actor": resolve_actor(scope, row.actor_id.as_deref()).await?,
        "occurred_at": row.occurred_at.to_string(), "subject": {"type":subject,"id":id,"label":label},
        "amount": amount,
    })))
}
