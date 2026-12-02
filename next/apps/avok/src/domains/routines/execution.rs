//! Durable run handoff from scheduled slots and manual commands. A trigger
//! supplies causality only. The persisted owner is the run's principal.

use laravel::{str::Uuid, time::Timestamp};
use opencompany_authz::{Effect, Request};
use serde_json::{Value, json};

use crate::{
    domains::{
        chat::{self, MessageActor, MessageDraft},
        events::{Actor, ActorType, Causality, EventAudience, EventEnvelope, EventLog},
        runtime::worker::ProcessAgentRun,
    },
    models::{
        agents,
        chat::{self as channels, ChannelKind, ChannelRole},
        global_tables,
        routines::{self, Routine, RoutineWrite},
        runtime::{self, AgentRun, RunKind, RunState, RunTask},
        workspace_scope::WorkspaceScope,
    },
};

use super::{digest, invalid, schedule::occurrences};

mod script;
pub(crate) use script::run_script;

/// Queue one routine under the current workspace transaction. The returned
/// logical run is publishable after commit and recoverable by the runtime.
pub(crate) async fn dispatch(
    scope: &WorkspaceScope,
    routine: &Routine,
    causality: Causality,
    scheduled: bool,
) -> laravel::Result<Option<Uuid>> {
    let kind = match routine.kind.as_str() {
        "agent" => RunKind::RoutineAgent,
        "script" => RunKind::RoutineScript,
        "builtin" => {
            laravel::resolve::<super::builtins::BuiltinRegistry>()
                .await?
                .stage(scope, routine, causality)
                .await?;
            return Ok(None);
        }
        _ => return Err(invalid("routine", "Unknown routine kind.")),
    };
    let owner = routine
        .created_by_id
        .as_deref()
        .ok_or_else(owner_unavailable)?;
    if !owner_can_run(scope, owner, &routine.mode).await? {
        return Err(owner_unavailable());
    }
    let agent = routine.agent_id.as_deref().ok_or_else(agent_unavailable)?;
    if agents::find_agent(scope, agent).await?.is_none() {
        return Err(agent_unavailable());
    }
    let channel = output_channel(scope, routine, owner, agent).await?;
    let number = routine.run_count.saturating_add(1);
    let context = json!({
        "routine_id": routine.id, "routine_kind": routine.kind,
        "routine_version": routine.version, "run_number": number,
        "mode": routine.mode, "schedule": routine.cron_expression, "timezone": routine.timezone,
        "trigger_event_id": causality.parent_event_id(), "scheduled": scheduled,
        "source_receipt": source_receipt(routine),
        "keep_history": routine.keep_history
    });
    let task =
        routines::create_task(scope, routine, owner, &channel, number, causality, context).await?;
    // Keep runtime transaction state out of the parent slot or HTTP transaction.
    Box::pin(runtime::ensure_run(scope, task, kind, Uuid::new_v4()))
        .await
        .map(Some)
}

/// Validate the current owner's workspace authority before execution. Runtime
/// tool and resource operations still apply the actor/owner intersection.
async fn owner_can_run(scope: &WorkspaceScope, owner: &str, mode: &str) -> laravel::Result<bool> {
    use opencompany_authz::facts::{Actor, Human, Resource, ResourceKind};
    let Some((workspace, role)) = global_tables::workspace_facts(owner, scope.id()).await? else {
        return Ok(false);
    };
    let action = if mode == "read_only" {
        "workspace.read"
    } else {
        "workspace.write"
    };
    let facts = opencompany_authz::Facts {
        resource: Some(Resource {
            id: workspace.id.clone(),
            workspace_id: Some(workspace.id.clone()),
            kind: ResourceKind::Workspace,
        }),
        workspace,
        actors: [(
            owner.to_owned(),
            Actor::Human(Human {
                workspace_role: Some(role),
                ..Human::default()
            }),
        )]
        .into(),
        now: None,
        context: Default::default(),
    };
    let request = Request {
        actor: Some(owner.into()),
        workspace: Some(scope.id().to_string()),
        action: action.into(),
        ..Default::default()
    };
    Ok(opencompany_authz::decide(&request, &facts).effect == Effect::Allow)
}

/// Bind the exact runtime and both digests before handing work to the queue.
fn source_receipt(routine: &Routine) -> Value {
    json!({
        "runtime": routine.script_runtime,
        "source_digest": routine.script_digest,
        "engine_digest": routine.script_engine_digest,
    })
}

fn owner_unavailable() -> laravel::Error {
    invalid(
        "routine",
        "The routine owner no longer has permission to run it.",
    )
}

fn agent_unavailable() -> laravel::Error {
    invalid("agent_id", "The routine agent is unavailable.")
}

/// Keep legacy output channels if they are internal and workspace-owned. A
/// fresh routine gets a private conversation for its owner and assigned agent.
async fn output_channel(
    scope: &WorkspaceScope,
    routine: &Routine,
    owner: &str,
    agent: &str,
) -> laravel::Result<String> {
    if let Some(channel) = &routine.channel_id {
        let row = channels::channel(scope, channel)
            .await?
            .filter(|row| row.r#type != ChannelKind::External.as_str())
            .ok_or_else(|| invalid("routine", "The routine output channel is unavailable."))?;
        return Ok(row.id);
    }
    let name: String = format!("Routine: {}", routine.name)
        .chars()
        .take(100)
        .collect();
    let channel = channels::insert_channel(scope, &name, ChannelKind::Private, None, owner).await?;
    channels::insert_member(scope, &channel.id, owner, ChannelRole::Admin).await?;
    channels::insert_member(scope, &channel.id, agent, ChannelRole::Member).await?;
    routines::save(
        scope,
        &routine.id,
        RoutineWrite {
            channel_id: Some(Some(channel.id.clone())),
            ..Default::default()
        },
        false,
    )
    .await?;
    Ok(channel.id)
}

/// Scan tenant scopes with candidate slots. A commit containing an event,
/// durable task/run and next schedule is the only successful slot claim.
pub(crate) async fn tick(now: Timestamp) -> laravel::Result<usize> {
    let mut dispatched = 0;
    let mut first_error = None;
    for workspace in global_tables::due_routine_workspaces(now).await? {
        let scope = WorkspaceScope::new(workspace);
        for candidate in routines::due(&scope, now).await? {
            let claim = scope
                .serialize(async || claim_slot(&scope, &candidate.id, now).await)
                .await;
            match claim {
                Ok(Some(run)) => {
                    dispatched += 1;
                    if let Err(error) = Box::pin(ProcessAgentRun::publish(&scope, run)).await {
                        // The scheduler's existing run reconciliation can publish
                        // this committed logical run if the transport is down.
                        first_error.get_or_insert(error);
                    }
                }
                Ok(None) => {}
                Err(error) => {
                    first_error.get_or_insert(error);
                }
            }
        }
    }
    first_error.map_or(Ok(dispatched), Err)
}

/// Skip backlog like PHP. Recheck the slot and activity under the lock before
/// appending, so overlapping ticks cannot produce another run for this slot.
async fn claim_slot(
    scope: &WorkspaceScope,
    id: &str,
    now: Timestamp,
) -> laravel::Result<Option<Uuid>> {
    let Some(routine) = routines::definition(scope, id, true)
        .await?
        .filter(|r| r.deleted_at.is_none() && r.is_active)
    else {
        return Ok(None);
    };
    let Some(slot) = routine.next_run_at.filter(|slot| *slot <= now) else {
        return Ok(None);
    };
    let events = laravel::resolve::<EventLog>().await?;
    let mut event = EventEnvelope::new(
        "routine.triggered".parse()?,
        "scheduler".parse()?,
        Actor {
            kind: ActorType::System,
            id: None,
        },
        EventAudience::Workspace,
    );
    let scheduled_at = slot.to_string();
    event.occurred_at = Some(scheduled_at.parse()?);
    // Match the PHP scheduler's UTC spelling so an imported event also
    // consumes its slot. Use a digest only for legacy IDs that exceed the key budget.
    let slot_key = format!("routine:{id}:{}+00:00", scheduled_at.trim_end_matches('Z'));
    event.idempotency_key = Some(if slot_key.len() <= 255 {
        slot_key
    } else {
        format!("routine:slot:{}", digest(slot_key.as_bytes()))
    });
    event.subject = Some(format!("/routines/{id}"));
    event.source_ref = id.parse().ok();
    let payload = json!({
        "routine_id": id, "routine_kind": routine.kind, "routine_version": routine.version,
        "scheduled_at": scheduled_at, "cron_expression": routine.cron_expression, "timezone": routine.timezone
    });
    event.payload = Some(payload.clone());
    event.public_payload = Some(payload);
    let root = event.causality;
    let appended = events.append_current(scope, event).await?;
    let [next] = match occurrences(&routine.cron_expression, &routine.timezone, now) {
        Ok(next) => next,
        Err(_) => {
            reject_slot(scope, &routine, "The routine schedule is invalid.", None).await?;
            return Ok(None);
        }
    };
    if !appended.inserted {
        routines::save(
            scope,
            id,
            RoutineWrite {
                next_run_at: Some(Some(next)),
                ..Default::default()
            },
            false,
        )
        .await?;
        return Ok(None);
    }
    let chain = root.next(&events, Some(appended.id))?;
    let run = match Box::pin(dispatch(scope, &routine, chain, true)).await {
        Ok(run) => run,
        Err(error) if error.status() == laravel::http::StatusCode::UNPROCESSABLE_ENTITY => {
            reject_slot(
                scope,
                &routine,
                "The routine is unavailable for dispatch.",
                Some(next),
            )
            .await?;
            return Ok(None);
        }
        Err(error) => return Err(error),
    };
    routines::save(
        scope,
        id,
        RoutineWrite {
            next_run_at: Some(Some(next)),
            ..Default::default()
        },
        false,
    )
    .await?;
    Ok(run)
}

async fn reject_slot(
    scope: &WorkspaceScope,
    routine: &Routine,
    error: &str,
    next: Option<Timestamp>,
) -> laravel::Result<()> {
    let failures = routine.consecutive_failures.saturating_add(1);
    routines::save(
        scope,
        &routine.id,
        RoutineWrite {
            last_run_at: Some(Timestamp::now()),
            last_result: Some(json!({"error": error})),
            run_count: Some(routine.run_count.saturating_add(1)),
            consecutive_failures: Some(failures),
            is_active: Some(next.is_some() && failures < 5),
            next_run_at: Some(next),
            ..Default::default()
        },
        false,
    )
    .await?;
    Ok(())
}

/// Check that dequeued work still belongs to the owner, the assigned agent,
/// and the appropriate lifecycle state. A queue payload carries no authority.
pub(crate) async fn live_definition(
    scope: &WorkspaceScope,
    run: &AgentRun,
    task: &RunTask,
) -> laravel::Result<Option<Routine>> {
    let Some(context) = task.context.as_ref() else {
        return Ok(None);
    };
    let Some(id) = context["routine_id"].as_str() else {
        return Ok(None);
    };
    let Some(routine) = routines::definition(scope, id, false).await?.filter(|r| {
        r.deleted_at.is_none()
            && (r.is_active || context["scheduled"] != true)
            && r.agent_id == run.agent_id
            && r.created_by_id == run.on_behalf_of_user_id
            && context["routine_kind"] == r.kind
            && (r.kind != "script" || context["source_receipt"] == source_receipt(r))
    }) else {
        return Ok(None);
    };
    let Some(owner) = run.on_behalf_of_user_id.as_deref() else {
        return Ok(None);
    };
    if owner_can_run(scope, owner, &routine.mode).await? {
        Ok(Some(routine))
    } else {
        Ok(None)
    }
}

/// Apply notify policy without changing the saved task output. Repeated
/// success is compared against the last delivered normalized output.
fn should_notify(policy: &str, previous: Option<&str>, current: &str, failed: bool) -> bool {
    match policy {
        "on_failure" => failed,
        "if_new" => failed || previous != Some(current),
        _ => true,
    }
}

/// Project terminal runtime outcomes into the source definition and deliver
/// through the governed messenger. This executes once in the run transaction.
pub(crate) async fn record_outcome(
    scope: &WorkspaceScope,
    run: &AgentRun,
    task: &RunTask,
    state: RunState,
    error: Option<&str>,
    now: Timestamp,
) -> laravel::Result<()> {
    if !matches!(state, RunState::Completed | RunState::Failed) {
        return Ok(());
    }
    let Some(id) = task
        .context
        .as_ref()
        .and_then(|ctx| ctx["routine_id"].as_str())
    else {
        return Ok(());
    };
    let Some(routine) = routines::definition(scope, id, true)
        .await?
        .filter(|r| r.deleted_at.is_none())
    else {
        return Ok(());
    };
    let failed = state == RunState::Failed;
    let result = task.result.as_ref().unwrap_or(&Value::Null);
    let output = result["output"]
        .as_str()
        .or_else(|| result["response"].as_str())
        .unwrap_or("");
    let summary = error.unwrap_or(output).trim();
    let failures = if failed {
        routine.consecutive_failures.saturating_add(1)
    } else {
        0
    };
    let mut changes = RoutineWrite {
        last_run_at: Some(now),
        last_result: Some(json!({
            "task_id": task.id, "run_id": run.id, "error": error,
            "output": output.chars().take(200).collect::<String>()
        })),
        consecutive_failures: Some(failures),
        is_active: Some(routine.is_active && failures < 5),
        ..Default::default()
    };
    let hash = digest(summary.as_bytes());
    if !summary.is_empty()
        && should_notify(
            &routine.notify,
            routine.last_output_digest.as_deref(),
            &hash,
            failed,
        )
        && let (Some(channel), Some(agent)) = (run.channel_id.as_deref(), run.agent_id.as_deref())
        && let Some(live) = live_definition(scope, run, task).await?
        && live.channel_id.as_deref() == Some(channel)
    {
        let text: String = summary
            .chars()
            .filter(|ch| *ch != '\0')
            .take(100_000)
            .collect();
        if let Ok(draft) = MessageDraft::new(&text, None, &[]) {
            let events = laravel::resolve::<EventLog>().await?;
            let delivery = Box::pin(chat::post_message(
                &events,
                MessageActor::Agent {
                    workspace: scope,
                    agent_id: agent,
                    on_behalf_of: run.on_behalf_of_user_id.as_deref(),
                    run_id: Some(run.id),
                },
                channel,
                draft,
            ))
            .await;
            match delivery {
                Ok(_) => {
                    changes.last_output_digest = Some(hash);
                }
                Err(error) if matches!(error.status().as_u16(), 401 | 403 | 404 | 422) => {}
                Err(error) => return Err(error),
            }
        }
    }
    routines::save(scope, id, changes, false).await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::should_notify;
    #[test]
    fn failure_is_visible_and_identical_success_is_suppressed_only_for_if_new() {
        assert!(should_notify("if_new", Some("x"), "x", true));
        assert!(!should_notify("if_new", Some("x"), "x", false));
        assert!(should_notify("if_new", Some("x"), "y", false));
        assert!(should_notify("always", Some("x"), "x", false));
        assert!(should_notify("on_failure", None, "x", true));
        assert!(!should_notify("on_failure", None, "x", false));
    }
}
