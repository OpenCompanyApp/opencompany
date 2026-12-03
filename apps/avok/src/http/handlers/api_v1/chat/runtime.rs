//! Project runtime-owned response tasks into the authorized chat API.
//!
//! Manual channel compaction and context accounting require an application
//! binding for memory and model providers. Add the compaction operation when
//! that binding can produce the summary and token counts in the contract.

use axum::extract::{Query, rejection::QueryRejection};
use laravel::{
    http::{Json, NoContent},
    routing::Params,
    str::Uuid,
    time::Timestamp,
};
use opencompany_authz::{
    Effect, Request, decide,
    facts::{Resource, ResourceKind},
};
use serde::Deserialize;
use serde_json::{Map, Value, json};

use crate::{
    domains::chat::{self, ChatAccess},
    http::{
        api_v1::CursorPage,
        auth::{AuthorizedWorkspace, Principal},
    },
    models::{
        chat as repository,
        runtime::{self, RunTask, ToolStep},
        workspace_scope::WorkspaceScope,
        workspaces::{list_participants, participant, participants},
    },
};

use super::{ChannelPath, PageQuery, pagination, parse_query, resources};

#[derive(Deserialize)]
pub(crate) struct TaskPath {
    channel: String,
    task: Uuid,
}

/// List only response tasks bound to this readable channel.
pub(crate) async fn response_tasks(
    workspace: AuthorizedWorkspace,
    principal: Principal,
    Params(path): Params<ChannelPath>,
    query: Result<Query<PageQuery>, QueryRejection>,
) -> laravel::Result<Json<CursorPage<Value>>> {
    let query = parse_query(query)?;
    let limit = u64::from(query.limit()?);
    let cursor = query.cursor.as_deref();
    pagination::validate_timestamp_cursor(cursor, "tasks", true)?;
    let access = ChatAccess::human(&workspace, principal.id());
    access.readable_channel(&path.channel).await?;
    let scope = access.scope();
    let page = runtime::response_tasks(scope, &path.channel, limit)
        .cursor(cursor)
        .await?;
    let meta = pagination::metadata(&page);
    let mut data = Vec::with_capacity(page.items().len());
    for task in page.into_items() {
        data.push(response(scope, &task).await?);
    }
    Ok(Json(CursorPage { data, meta }))
}

/// Cancel only through the runtime's scoped, retry-safe task transition.
pub(crate) async fn cancel_response_task(
    workspace: AuthorizedWorkspace,
    principal: Principal,
    Params(path): Params<TaskPath>,
) -> laravel::Result<NoContent> {
    let access = ChatAccess::human(&workspace, principal.id());
    chat::cancel_response_task(&access, &path.channel, path.task).await?;
    Ok(NoContent)
}

/// List pending inline approval cards from this readable channel. The Work
/// policy decides whether the caller can resolve a card after channel access.
pub(crate) async fn approval_cards(
    workspace: AuthorizedWorkspace,
    principal: Principal,
    Params(path): Params<ChannelPath>,
    query: Result<Query<PageQuery>, QueryRejection>,
) -> laravel::Result<Json<CursorPage<Value>>> {
    let query = parse_query(query)?;
    let limit = u64::from(query.limit()?);
    let cursor = query.cursor.as_deref();
    pagination::validate_timestamp_cursor(cursor, "approval_requests", false)?;
    let access = ChatAccess::human(&workspace, principal.id());
    access.readable_channel(&path.channel).await?;
    let scope = access.scope();
    let page = runtime::approval_cards(scope, &path.channel, limit)
        .cursor(cursor)
        .await?;
    let meta = pagination::metadata(&page);
    let mut data = Vec::with_capacity(page.items().len());
    for card in page.into_items() {
        let decisions = crate::models::work::approvals::decisions(scope, &card.id).await?;
        let can_resolve = approval_allowed(&workspace, &principal, &card.id, &card.requester_id)
            && !decisions
                .iter()
                .any(|decision| decision.actor_id == principal.id());
        let decisions =
            crate::domains::work::approvals::project_decisions(scope, &card, decisions).await?;
        let requester = participant(scope, &card.requester_id)
            .await?
            .as_ref()
            .map(resources::person);
        let amount = card
            .amount
            .as_ref()
            .map(|value| value.to_string().parse::<f64>())
            .transpose()
            .map_err(|_| laravel::Error::msg("Invalid approval amount."))?;
        let created_at = card
            .created_at
            .or(card.updated_at)
            .unwrap_or(Timestamp::UNIX_EPOCH);
        data.push(json!({
            "can_resolve": can_resolve,
            "status": card.effective_status(),
            "required_approvals": card.required_approvals,
            "decisions": decisions,
            "id": card.id,
            "type": card.kind,
            "title": card.title,
            "description": card.description,
            "requester": requester,
            "amount": amount,
            "created_at": created_at.to_string(),
        }));
    }
    Ok(Json(CursorPage { data, meta }))
}

/// Project a permission hint for a visible card. Resolving it still goes
/// through the Work endpoint and its own authorization at write time.
fn approval_allowed(
    workspace: &AuthorizedWorkspace,
    principal: &Principal,
    id: &str,
    requester: &str,
) -> bool {
    let mut facts = workspace.facts().clone();
    facts.resource = Some(Resource {
        id: id.into(),
        workspace_id: Some(workspace.scope().id().to_string()),
        kind: ResourceKind::Approval {
            requester_id: Some(requester.into()),
        },
    });
    let request = Request {
        workspace: Some(workspace.scope().id().to_string()),
        actor: Some(principal.id().into()),
        action: "approval.resolve".into(),
        ..Request::default()
    };
    decide(&request, &facts).effect == Effect::Allow
}

#[derive(Deserialize)]
pub(crate) struct StatusQuery {
    channel_id: Option<String>,
}

/// Report the workspace's chat-visible activity and optional conversation
/// diagnostics without loading message contents into the response.
pub(crate) async fn status(
    workspace: AuthorizedWorkspace,
    principal: Principal,
    query: Result<Query<StatusQuery>, QueryRejection>,
) -> laravel::Result<Json<Value>> {
    let query = parse_query(query)?;
    let access = ChatAccess::human(&workspace, principal.id());
    let scope = access.scope();
    if let Some(channel) = &query.channel_id {
        access.readable_channel(channel).await?;
    }
    let readable = access
        .readable_channels(None, None)
        .await?
        .into_iter()
        .map(|channel| channel.id)
        .collect::<Vec<_>>();
    let today = Timestamp::from_second(Timestamp::now().as_second().div_euclid(86_400) * 86_400)
        .map_err(|_| laravel::Error::msg("Invalid chat status date."))?;
    let counts = repository::status_counts(scope, &readable, today).await?;
    let mut agents = list_participants(scope)
        .await?
        .into_iter()
        .filter(|person| person.kind == "agent")
        .collect::<Vec<_>>();
    agents.sort_by_key(|agent| match agent.status.as_str() {
        "working" => 0,
        "idle" => 1,
        _ => 2,
    });
    let agents_online = agents
        .iter()
        .filter(|agent| matches!(agent.status.as_str(), "working" | "idle"))
        .count();
    let mut roster = Vec::with_capacity(agents.len());
    for agent in &agents {
        roster.push(json!({
            "id": agent.id,
            "name": agent.name,
            "status": agent.status,
            "current_task": repository::current_task_title(scope, &readable, &agent.id).await?,
        }));
    }
    let conversation = if let Some(channel) = query.channel_id {
        Some(conversation_status(scope, &channel).await?)
    } else {
        None
    };
    Ok(Json(json!({
        "agents": roster, "agents_online": agents_online, "agents_total": agents.len(),
        "tasks_active": counts.tasks_active, "tasks_completed": counts.tasks_completed,
        "tasks_today": counts.tasks_today, "tasks_failed": counts.tasks_failed,
        "pending_approvals": counts.pending_approvals,
        "messages_total": counts.messages_total, "messages_today": counts.messages_today,
        "conversation": conversation,
    })))
}

/// The runtime owns model and compaction accounting. Report the persisted
/// task diagnostics when present, and leave genuinely unavailable values null.
async fn conversation_status(scope: &WorkspaceScope, channel: &str) -> laravel::Result<Value> {
    let members = repository::members(scope, channel)
        .await?
        .into_iter()
        .map(|member| member.user_id)
        .collect::<Vec<_>>();
    let agent = participants(scope, &members)
        .await?
        .into_iter()
        .find(|person| person.kind == "agent")
        .map(|person| person.id);
    let task = repository::latest_response_task(scope, channel, agent.as_deref()).await?;
    let messages = repository::message_count(scope, channel).await?;
    let result = task.as_ref().and_then(|task| task.result.as_ref());
    let last_run = task.as_ref().map(|task| json!({
        "id": task.id, "title": task.title, "status": task.status,
        "started_at": task.started_at.map(|timestamp| timestamp.to_string()),
        "completed_at": task.completed_at.map(|timestamp| timestamp.to_string()),
        "updated_at": task.updated_at.map(|timestamp| timestamp.to_string()),
        "token_breakdown": result.and_then(|payload| payload.get("token_breakdown")).filter(|value| value.is_object()),
        "result": {
            "prompt_tokens": result.and_then(|payload| payload.get("prompt_tokens")),
            "completion_tokens": result.and_then(|payload| payload.get("completion_tokens")),
            "tool_calls_count": result.and_then(|payload| payload.get("tool_calls_count")),
            "generation_time_ms": result.and_then(|payload| payload.get("generation_time_ms")),
        },
    }));
    Ok(json!({
        "channel_id": channel, "agent_id": agent,
        "provider": result.and_then(|payload| payload.get("provider")).and_then(Value::as_str),
        "model": result.and_then(|payload| payload.get("model")).and_then(Value::as_str),
        "context": null,
        "messages_total": messages,
        "messages_in_budget": if agent.is_some() { messages } else { 0 },
        "summary": null, "last_run": last_run,
    }))
}

async fn response(scope: &WorkspaceScope, task: &RunTask) -> laravel::Result<Value> {
    let agent = match &task.agent_id {
        Some(id) => participant(scope, id)
            .await?
            .as_ref()
            .map(resources::person),
        None => None,
    };
    let steps = runtime::response_steps(scope, task.id).await?;
    let created = task
        .created_at
        .or(task.updated_at)
        .unwrap_or(Timestamp::UNIX_EPOCH);
    let updated = task.updated_at.unwrap_or(created);
    Ok(json!({
        "id": task.id,
        "title": task.title,
        "status": task.status,
        "agent": agent,
        "trigger_message_id": task.trigger_message_id,
        "created_at": created.to_string(),
        "updated_at": updated.to_string(),
        "started_at": task.started_at.map(|timestamp| timestamp.to_string()),
        "completed_at": task.completed_at.map(|timestamp| timestamp.to_string()),
        "steps": steps.iter().map(step).collect::<Vec<_>>(),
        "result": select(task.result.as_ref(), &[
            "prompt_tokens", "completion_tokens", "total_prompt_tokens", "total_completion_tokens",
            "tool_calls_count", "generation_time_ms", "tokens_per_second", "cache_read_tokens",
            "cache_write_tokens", "error",
        ]),
    }))
}

fn step(step: &ToolStep) -> Value {
    let mut metadata = select(
        step.metadata.as_ref(),
        &[
            "tool",
            "tool_name",
            "icon",
            "arguments",
            "result",
            "code_meta",
            "duration_ms",
        ],
    );
    if !metadata.contains_key("duration_ms")
        && let Some(duration) = step
            .metadata
            .as_ref()
            .and_then(|value| value.get("durationMs"))
    {
        metadata.insert("duration_ms".into(), duration.clone());
    }
    json!({
        "id": step.id,
        "description": step.description,
        "status": step.status,
        "step_type": step.step_type,
        "metadata": metadata,
    })
}

fn select(value: Option<&Value>, keys: &[&str]) -> Map<String, Value> {
    let Some(value) = value else {
        return Map::new();
    };
    keys.iter()
        .filter_map(|key| value.get(*key).map(|value| ((*key).into(), value.clone())))
        .collect()
}
