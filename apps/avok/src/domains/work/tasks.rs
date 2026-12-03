//! Task summaries, manual lifecycle, and read-only views of runtime evidence.

use super::{WorkAccess, approvals::redact, conflict, resolve_actor, timestamp};
use crate::{
    domains::{chat::not_found, events::EventRoute},
    models::{
        runtime::{self, AgentRun, RunKind, RunTask, ToolStep},
        work::tasks::{self as repository, TaskDraft},
        workspaces::participant,
    },
};
use laravel::str::Uuid;
use serde_json::{Value, json};

/// Resolve a Work task through both tenant and channel policy.
pub(crate) async fn visible(access: &WorkAccess<'_>, task: Uuid) -> laravel::Result<RunTask> {
    let row = repository::find_task(access.scope(), task)
        .await?
        .ok_or_else(not_found)?;
    access.require_visible(row.channel_id.as_deref()).await?;
    Ok(row)
}

/// Validate every supplied foreign key before returning a replay receipt.
pub(crate) async fn references(access: &WorkAccess<'_>, draft: &TaskDraft) -> laravel::Result<()> {
    let scope = access.scope();
    if let Some(Some(agent)) = draft.agent.as_ref()
        && !participant(scope, agent)
            .await?
            .is_some_and(|p| p.kind == "agent")
    {
        return Err(not_found());
    }
    access
        .require_visible(draft.channel.as_ref().and_then(|id| id.as_deref()))
        .await?;
    if let Some(parent) = draft.parent {
        visible(access, parent).await?;
    }
    if let Some(id) = draft.item.as_deref() {
        let item = repository::list_item(scope, id)
            .await?
            .ok_or_else(not_found)?;
        access.require_visible(item.channel_id.as_deref()).await?;
    }
    Ok(())
}

/// Apply reassignment fences under the workspace's runtime lock.
pub(crate) async fn edit_task(
    access: &WorkAccess<'_>,
    id: Uuid,
    draft: &TaskDraft,
) -> laravel::Result<RunTask> {
    let scope = access.scope();
    scope
        .serialize(async || {
            let row = visible(access, id).await?;
            references(access, draft).await?;
            if (draft.agent.is_some() || draft.channel.is_some())
                && (row.source.as_deref() != Some("manual")
                    || row.status != "pending"
                    || repository::task_run(scope, id).await?.is_some())
            {
                return Err(conflict(
                    "Only a pending manual task without a run may be reassigned.",
                ));
            }
            let row = repository::update_task(scope, id, draft).await?;
            emit(access, &row, "updated").await?;
            Ok(row)
        })
        .await
}

/// Delete only when no live or queueable run can be lost.
pub(crate) async fn remove_task(access: &WorkAccess<'_>, id: Uuid) -> laravel::Result<()> {
    let scope = access.scope();
    scope
        .serialize(async || {
            let row = visible(access, id).await?;
            if let Some(run) = repository::task_run(scope, id).await?
                && !terminal(&run.status)
            {
                return Err(conflict(
                    "Running or queued agent tasks must be cancelled before deletion.",
                ));
            }
            repository::delete_task(scope, id).await?;
            emit(access, &row, "deleted").await
        })
        .await
}

/// Apply the Work transition inside a serialized repository transaction.
/// Return a run to publish only after the caller commits this mutation.
pub(crate) async fn transition(
    access: &WorkAccess<'_>,
    id: Uuid,
    action: &str,
    result: Option<Value>,
) -> laravel::Result<(RunTask, Option<Uuid>)> {
    let scope = access.scope();
    let task = visible(access, id).await?;
    let (state, event) = match action {
        "start" | "resume" => ("active", "started"),
        "pause" => ("paused", "paused"),
        "complete" => ("completed", "completed"),
        "fail" => ("failed", "failed"),
        "cancel" => ("cancelled", "cancelled"),
        _ => return Err(conflict("Unknown transition.")),
    };
    if task.status == state && !matches!(action, "start" | "resume" | "pause") {
        return Ok((task, None));
    }
    if terminal(&task.status)
        || (action == "start" && task.status != "pending")
        || (action == "resume" && !matches!(task.status.as_str(), "pending" | "paused"))
    {
        return Err(conflict(
            "This transition is unavailable in the current task state.",
        ));
    }
    let run = repository::task_run(scope, id).await?;
    let runtime_settles = run.is_some() && matches!(action, "complete" | "fail");
    let mut dispatch = None;
    // Keep nested runtime transactions out of the transition state machine.
    match (action, run) {
        ("pause", Some(run)) => {
            if !Box::pin(runtime::pause(scope, run.id)).await? && task.status != "paused" {
                return Err(conflict("This run cannot pause."));
            }
        }
        ("cancel", _) => Box::pin(cancel_tree(access, task.id)).await?,
        ("complete" | "fail", Some(run)) => {
            if !Box::pin(runtime::finish_from_work(
                scope,
                run.id,
                action == "complete",
                result,
            ))
            .await?
            {
                return Err(conflict(
                    "The run has an active lease or is already terminal.",
                ));
            }
        }
        ("start" | "resume", Some(run)) => {
            let queued = matches!(run.status.as_str(), "queued" | "retrying")
                && run.cancel_requested_at.is_none();
            if !queued && !Box::pin(runtime::resume(scope, run.id)).await? {
                return Err(conflict("This run cannot resume."));
            }
            dispatch = Some(run.id);
            repository::set_state(scope, &task, state, result).await?;
        }
        ("start" | "resume", None) if task.agent_id.is_some() => {
            // An imported chat or routine without a run cannot be safely
            // reconstructed as a new manual intent.
            if task.source.as_deref() != Some("manual") {
                return Err(conflict("This task has no resumable execution context."));
            }
            references(
                access,
                &TaskDraft {
                    agent: Some(task.agent_id.clone()),
                    channel: Some(task.channel_id.clone()),
                    parent: task.parent_task_id,
                    item: task.list_item_id.clone(),
                    ..Default::default()
                },
            )
            .await?;
            dispatch = Some(
                Box::pin(runtime::ensure_run(
                    scope,
                    id,
                    RunKind::AssignedTask,
                    Uuid::new_v4(),
                ))
                .await?,
            );
            repository::set_state(scope, &task, state, result).await?;
        }
        _ => repository::set_state(scope, &task, state, result).await?,
    }
    let row = visible(access, id).await?;
    // The runtime records the start at admission and terminal events when it
    // settles a run. Keep one activity entry for each actual transition.
    if !runtime_settles {
        emit(
            access,
            &row,
            if dispatch.is_some() { "queued" } else { event },
        )
        .await?;
    }
    Ok((row, dispatch))
}

/// Cancel descendants cooperatively through the runtime. Never cross into an
/// unreadable channel even if a historical record shares the same parent.
async fn cancel_tree(access: &WorkAccess<'_>, id: Uuid) -> laravel::Result<()> {
    let scope = access.scope();
    let readable = access.readable().await?;
    let mut pending = vec![id];
    let mut seen = std::collections::BTreeSet::new();
    while let Some(id) = pending.pop() {
        if !seen.insert(id) {
            continue;
        }
        let row = visible(access, id).await?;
        if terminal(&row.status) {
            continue;
        }
        if let Some(run) = repository::task_run(scope, id).await? {
            Box::pin(runtime::cancel(scope, run.id)).await?;
        } else {
            repository::set_state(scope, &row, "cancelled", None).await?;
        }
        pending.extend(
            repository::child_tasks(scope, &readable, id)
                .await?
                .into_iter()
                .map(|child| child.id),
        );
    }
    Ok(())
}

fn terminal(status: &str) -> bool {
    matches!(status, "completed" | "failed" | "cancelled")
}

/// Publish only task metadata. A channel-bound task retains its channel scope.
pub(crate) async fn emit(
    access: &WorkAccess<'_>,
    row: &RunTask,
    action: &str,
) -> laravel::Result<()> {
    let event_type = if action == "deleted" {
        "task.deleted"
    } else {
        "task.updated"
    };
    access.append(event_type, EventRoute::Task {task_id: row.id.to_string().parse()?},
        row.channel_id.as_deref(), json!({
            "action": action,
            "task": {"id": row.id, "status": row.status, "title": redact(&row.title), "parent_task_id": row.parent_task_id},
        })).await
}

/// Project progress and related actors through the same visibility boundary.
pub(crate) async fn summary(
    access: &WorkAccess<'_>,
    readable: &[String],
    task: &RunTask,
) -> laravel::Result<Value> {
    let scope = access.scope();
    let (subtasks, steps, completed_steps) = repository::progress(scope, readable, task.id).await?;
    Ok(json!({
        "id": task.id, "title": task.title, "description": task.description, "type": task.r#type,
        "status": task.status, "priority": task.priority, "source": task.source,
        "agent_id": task.agent_id, "requester_id": task.requester_id, "channel_id": task.channel_id,
        "list_item_id": task.list_item_id, "parent_task_id": task.parent_task_id,
        "created_at": timestamp(task.created_at), "updated_at": timestamp(task.updated_at),
        "started_at": timestamp(task.started_at), "completed_at": timestamp(task.completed_at),
        "due_at": timestamp(task.due_at), "agent": resolve_actor(scope, task.agent_id.as_deref()).await?,
        "requester": resolve_actor(scope, Some(&task.requester_id)).await?,
        "subtask_count": subtasks,
        "step_count": steps,
        "completed_step_count": completed_steps,
    }))
}

/// Follow same-workspace relationships and expose the allowed run fields.
pub(crate) async fn detail(access: &WorkAccess<'_>, task: RunTask) -> laravel::Result<Value> {
    let scope = access.scope();
    let readable = access.readable().await?;
    let mut value = summary(access, &readable, &task).await?;
    let mut subtasks = Vec::new();
    for child in repository::child_tasks(scope, &readable, task.id).await? {
        subtasks.push(summary(access, &readable, &child).await?);
    }
    let parent = if let Some(parent) = task.parent_task_id {
        match repository::related_task(scope, &readable, parent).await? {
            Some(row) => summary(access, &readable, &row).await?,
            None => Value::Null,
        }
    } else {
        Value::Null
    };
    let channel = match task.channel_id.as_deref() {
        Some(id) => {
            let channel = access.chat.readable_channel(id).await?;
            json!({"id":channel.id,"name":channel.name})
        }
        None => Value::Null,
    };
    let item = match task.list_item_id.as_deref() {
        Some(id) => repository::list_item(scope, id).await?,
        None => None,
    }
    .filter(|item| {
        item.channel_id
            .as_ref()
            .is_none_or(|id| readable.contains(id))
    })
    .map(|item| json!({"id":item.id,"title":item.title}));
    let run = repository::related_run(scope, &readable, task.id).await?;
    let steps = runtime::response_steps(scope, task.id).await?;
    value["channel"] = channel;
    value["list_item"] = json!(item);
    value["parent_task"] = parent;
    value["subtasks"] = json!(subtasks);
    value["steps"] = json!(steps.iter().map(step_resource).collect::<Vec<_>>());
    value["run"] = json!(run.as_ref().map(run_resource));
    value["context"] = super::trace::context(task.context);
    value["result"] = super::trace::result(task.result);
    Ok(value)
}

/// Public task step fields. Ownership and execution bindings stay server-side.
pub(crate) fn step_resource(step: &ToolStep) -> Value {
    json!({
        "id": step.id, "task_id": step.task_id, "description": redact(&step.description),
        "status": step.status, "step_type": step.step_type, "metadata": super::trace::step(step.metadata.clone()),
        "created_at": timestamp(step.created_at), "updated_at": timestamp(step.updated_at),
        "started_at": timestamp(step.started_at), "completed_at": timestamp(step.completed_at),
    })
}

/// Public run status excludes lease state, journal and represented principal.
pub(crate) fn run_resource(run: &AgentRun) -> Value {
    json!({
        "id": run.id, "task_id": run.task_id, "agent_id": run.agent_id, "channel_id": run.channel_id,
        "kind": run.kind, "status": run.status, "attempt_count": run.attempt_count, "max_attempts": run.max_attempts,
        "created_at": timestamp(run.created_at), "updated_at": timestamp(run.updated_at),
        "started_at": timestamp(run.started_at), "finished_at": timestamp(run.finished_at),
        "cancel_requested_at": timestamp(run.cancel_requested_at), "heartbeat_at": timestamp(run.heartbeat_at),
    })
}
