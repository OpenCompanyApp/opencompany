//! Durable run lifecycle. Queue deliveries compete for the same fenced lease
//! and only admitted semantic attempts consume the retry budget.

use crate::models::agents::find_agent as active_agent;

use laravel::{
    model::{Column, model},
    pagination::{CursorPaginator, Paginate},
    str::Uuid,
    time::Timestamp,
};

use crate::models::workspace_scope::{
    Direct, ScopedChanges, ScopedModel, WorkspaceOwned, WorkspaceScope,
};

const LEASE_SECONDS: i64 = 60;
const LEGACY_STALE_SECONDS: i64 = 1900;

/// Workspace-owned logical run, shared by every queue entry point.
#[model(table = "agent_runs")]
pub struct AgentRun {
    pub id: Uuid,
    pub workspace_id: Uuid,
    pub task_id: Uuid,
    pub agent_id: Option<String>,
    pub channel_id: Option<String>,
    pub trigger_message_id: Option<String>,
    pub kind: String,
    pub dispatch_key: Option<Uuid>,
    pub status: String,
    pub attempt_count: i32,
    pub max_attempts: i32,
    pub cancel_requested_at: Option<Timestamp>,
    pub heartbeat_at: Option<Timestamp>,
    pub started_at: Option<Timestamp>,
    pub finished_at: Option<Timestamp>,
    pub updated_at: Option<Timestamp>,
    pub created_at: Option<Timestamp>,
    pub last_error: Option<String>,
    pub lease_token: Option<Uuid>,
    pub runtime_journal: Option<String>,
    pub dispatch_lease_epoch: Option<i64>,
    pub resume_attempt: bool,
    pub lease_until_epoch: Option<i64>,
    pub causality_id: Option<Uuid>,
    pub causality_depth: i16,
    pub on_behalf_of_user_id: Option<String>,
}

impl ScopedModel for AgentRun {
    type Owner = Direct;
}

impl WorkspaceOwned for AgentRun {
    const WORKSPACE: Column<Self, Uuid> = Self::workspace_id;
}

/// The task projection needed to keep workspace-visible lifecycle in sync.
#[model(table = "tasks")]
#[derive(serde::Deserialize)]
pub struct RunTask {
    pub r#type: String,
    pub id: Uuid,
    pub workspace_id: Uuid,
    pub status: String,
    pub title: String,
    pub source: Option<String>,
    pub priority: String,
    pub created_at: Option<Timestamp>,
    pub result: Option<serde_json::Value>,
    pub description: Option<String>,
    pub requester_id: String,
    pub agent_id: Option<String>,
    pub channel_id: Option<String>,
    pub trigger_message_id: Option<String>,
    pub parent_task_id: Option<Uuid>,
    pub list_item_id: Option<String>,
    pub context: Option<serde_json::Value>,
    pub due_at: Option<Timestamp>,
    pub causality_id: Option<Uuid>,
    pub causality_depth: i16,
    pub started_at: Option<Timestamp>,
    pub completed_at: Option<Timestamp>,
    pub updated_at: Option<Timestamp>,
}

impl ScopedModel for RunTask {
    type Owner = Direct;
}

impl WorkspaceOwned for RunTask {
    const WORKSPACE: Column<Self, Uuid> = Self::workspace_id;
}

/// Check agent identity under the same workspace predicate used by admission.
pub(super) async fn agent_exists(scope: &WorkspaceScope, id: &str) -> laravel::Result<bool> {
    Ok(active_agent(scope, id).await?.is_some())
}

/// Cap the runnable sources separately from arbitrary queue input.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RunKind {
    Chat,
    AssignedTask,
    RoutineAgent,
    RoutineScript,
    Subagent,
}

impl RunKind {
    fn as_str(self) -> &'static str {
        match self {
            Self::Chat => "chat",
            Self::AssignedTask => "assigned_task",
            Self::RoutineAgent => "routine_agent",
            Self::RoutineScript => "routine_script",
            Self::Subagent => "subagent",
        }
    }

    fn max_attempts(self) -> i32 {
        match self {
            Self::RoutineAgent => 2,
            Self::RoutineScript => 1,
            _ => 3,
        }
    }
}

/// A worker's unforgeable-by-callers ownership handle, rotated on every admission.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Lease {
    run_id: Uuid,
    token: Uuid,
    attempt: i32,
}

impl Lease {
    /// Correlates tool executions and response delivery with the durable run.
    pub fn run_id(self) -> Uuid {
        self.run_id
    }

    /// The semantic attempt charged at admission.
    pub fn attempt(self) -> i32 {
        self.attempt
    }

    /// Only the current unexpired owner can renew or finalize the run.
    pub(super) fn holds(self, run: &AgentRun, now: Timestamp) -> bool {
        run.status == "running"
            && run.lease_token == Some(self.token)
            && run
                .lease_until_epoch
                .is_some_and(|until| until > now.as_second())
    }
}

/// Queue admission can decline without charging a semantic attempt.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Admission {
    Acquired(Lease),
    Busy,
    Sleeping(u64),
    Inactive,
}

/// A worker can settle only the attempt it owns. Human control wins over its outcome.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RunState {
    Completed,
    Failed,
    Retrying,
    Waiting,
    Cancelled,
}

impl RunState {
    fn as_str(self) -> &'static str {
        match self {
            Self::Completed => "completed",
            Self::Failed => "failed",
            Self::Retrying => "retrying",
            Self::Waiting => "waiting",
            Self::Cancelled => "cancelled",
        }
    }

    fn task_status(self) -> &'static str {
        match self {
            Self::Retrying => "pending",
            Self::Waiting => "paused",
            _ => self.as_str(),
        }
    }

    fn terminal(self) -> bool {
        matches!(self, Self::Completed | Self::Failed | Self::Cancelled)
    }
}

fn terminal(status: &str) -> bool {
    matches!(status, "completed" | "failed" | "cancelled")
}

/// Find the canonical logical run only inside the selected workspace.
pub async fn find_run(scope: &WorkspaceScope, id: Uuid) -> laravel::Result<Option<AgentRun>> {
    scope.find::<AgentRun>(id).await
}

/// Page the runtime tasks for a channel already authorized by the messenger.
pub fn response_tasks(
    scope: &WorkspaceScope,
    channel: &str,
    per_page: u64,
) -> Paginate<CursorPaginator<RunTask>> {
    scope
        .query::<RunTask>()
        .filter(RunTask::channel_id.eq(channel))
        .filter(RunTask::source.eq("chat"))
        .filter(RunTask::parent_task_id.is_null())
        // A cursor requires a concrete timestamp. Imported rows may have
        // NULL here, so filter them before using the qualified expression.
        .filter(RunTask::created_at.is_not_null())
        .order_by(RunTask::created_at.expr().desc())
        .order_by(RunTask::id.desc())
        .cursor_paginate(per_page)
}

/// Cancel a response task only inside the channel authorized for posting.
/// The return value describes whether that task belongs to the channel.
pub async fn cancel_response_task(
    scope: &WorkspaceScope,
    channel: &str,
    task: Uuid,
) -> laravel::Result<bool> {
    scope
        .serialize(async || {
            let Some(row) = scope.lock::<RunTask>(task).await? else {
                return Ok(false);
            };
            if row.channel_id.as_deref() != Some(channel)
                || row.source.as_deref() != Some("chat")
                || row.parent_task_id.is_some()
            {
                return Ok(false);
            }
            if !terminal(&row.status) {
                let id = ensure_run(scope, task, RunKind::Chat, Uuid::new_v4()).await?;
                cancel(scope, id).await?;
            }
            Ok(true)
        })
        .await
}

/// Chat trigger previously resolved and authorized by the messenger. Do
/// not build it directly from request payload IDs.
pub struct ChatTrigger<'a> {
    pub message: &'a str,
    pub message_id: &'a str,
    pub channel_id: &'a str,
    pub author_id: &'a str,
    pub agent_id: &'a str,
}

/// Resolve one response task for the stored message and agent pair. The lock
/// covers both task and run publication across duplicate message deliveries.
pub(crate) async fn ensure_chat_task(
    scope: &WorkspaceScope,
    trigger: &ChatTrigger<'_>,
) -> laravel::Result<Uuid> {
    scope
        .serialize(async || {
            if let Some(task) = scope
                .query::<RunTask>()
                .filter(RunTask::channel_id.eq(trigger.channel_id))
                .filter(RunTask::trigger_message_id.eq(trigger.message_id))
                .filter(RunTask::agent_id.eq(trigger.agent_id))
                .filter(RunTask::source.eq("chat"))
                .order_by(RunTask::created_at.asc())
                .order_by(RunTask::id.asc())
                .first()
                .await?
            {
                return Ok(task.id);
            }
            if !agent_exists(scope, trigger.agent_id).await? {
                return Err(laravel::Error::msg("Chat response agent is unavailable."));
            }
            let id = Uuid::new_v4();
            let now = Timestamp::now();
            let title: String = trigger.message.chars().take(80).collect();
            WorkspaceScope::create::<RunTask>(
                scope,
                id,
                (),
                ScopedChanges::default()
                    .set(RunTask::title, title)?
                    .set(RunTask::description, trigger.message)?
                    .set(RunTask::priority, "medium")?
                    .set(RunTask::source, "chat")?
                    .set(RunTask::agent_id, trigger.agent_id)?
                    .set(RunTask::requester_id, trigger.author_id)?
                    .set(RunTask::channel_id, trigger.channel_id)?
                    .set(RunTask::trigger_message_id, trigger.message_id)?
                    .set(RunTask::created_at, now)?
                    .set(RunTask::updated_at, now)?,
            )
            .await?;
            Ok(id)
        })
        .await
}

/// Return the run paired with a scoped task or create it once. The existing
/// globally unique dispatch key is a second guard against duplicate dispatch.
pub async fn ensure_run(
    scope: &WorkspaceScope,
    task: Uuid,
    kind: RunKind,
    dispatch: Uuid,
) -> laravel::Result<Uuid> {
    scope
        .serialize(async || {
            let task = scope
                .lock::<RunTask>(task)
                .await?
                .ok_or_else(|| laravel::Error::msg("Run task is unavailable."))?;
            if let Some(run) = scope
                .query::<AgentRun>()
                .filter(AgentRun::task_id.eq(task.id))
                .first()
                .await?
            {
                return Ok(run.id);
            }
            let principal = if task.source.as_deref() != Some("manual")
                && let Some(parent) = task.parent_task_id
            {
                scope
                    .query::<AgentRun>()
                    .filter(AgentRun::task_id.eq(parent))
                    .first()
                    .await?
                    .ok_or_else(|| laravel::Error::msg("Parent run is unavailable."))?
                    .on_behalf_of_user_id
            } else {
                // Validate current workspace membership again through the authz facts
                // loader at execution time. A queue payload never chooses the principal.
                Some(task.requester_id)
            };
            let id = Uuid::new_v4();
            let now = Timestamp::now();
            let run = WorkspaceScope::create::<AgentRun>(
                scope,
                id,
                (),
                ScopedChanges::default()
                    .set(AgentRun::task_id, task.id)?
                    .set(AgentRun::agent_id, task.agent_id)?
                    .set(AgentRun::channel_id, task.channel_id)?
                    .set(AgentRun::trigger_message_id, task.trigger_message_id)?
                    .set(AgentRun::kind, kind.as_str())?
                    .set(AgentRun::dispatch_key, dispatch)?
                    .set(AgentRun::dispatch_lease_epoch, 0i64)?
                    .set(AgentRun::max_attempts, kind.max_attempts())?
                    .set(AgentRun::causality_id, task.causality_id)?
                    .set(AgentRun::causality_depth, task.causality_depth)?
                    .set(AgentRun::on_behalf_of_user_id, principal)?
                    .set(AgentRun::created_at, now)?
                    .set(AgentRun::updated_at, now)?,
            )
            .await?
            .ok_or_else(|| laravel::Error::msg("Run task is unavailable."))?;
            super::events::transition(scope, &run, "queued", None).await?;
            Ok(id)
        })
        .await
}

/// Claim a physical dispatch for a logical run. A committed claim is
/// recoverable if the caller stops before it reaches the transport.
pub(crate) async fn reserve_dispatch(scope: &WorkspaceScope, id: Uuid) -> laravel::Result<bool> {
    scope
        .serialize(async || {
            let Some(run) = find_run(scope, id).await? else {
                return Ok(false);
            };
            let now = Timestamp::now().as_second();
            if !matches!(run.status.as_str(), "queued" | "retrying")
                || run.cancel_requested_at.is_some()
                || run.dispatch_lease_epoch.is_some_and(|until| until > now)
            {
                return Ok(false);
            }
            // Transport deduplication is driver-specific. This workspace claim
            // controls contention and expires so a lost publication is recoverable.
            WorkspaceScope::update::<AgentRun>(
                scope,
                id,
                ScopedChanges::default().set(AgentRun::dispatch_lease_epoch, now + 900)?,
            )
            .await?;
            Ok(true)
        })
        .await
}

/// Return only explicitly published runs eligible for recovery. Queue rows
/// left by the former PHP application stay untouched until a caller adopts them.
pub(crate) async fn dispatch_due(scope: &WorkspaceScope) -> laravel::Result<Vec<Uuid>> {
    let now = Timestamp::now().as_second();
    Ok(scope
        .query::<AgentRun>()
        .filter(AgentRun::status.eq("queued") | AgentRun::status.eq("retrying"))
        .filter(AgentRun::dispatch_lease_epoch.le(now))
        .limit(100)
        .get()
        .await?
        .into_iter()
        .map(|run| run.id)
        .collect())
}

/// Acquire an agent slot and charge one attempt in the same transaction. An
/// expired lease must be reconciled before the agent can accept more work.
pub async fn admit(scope: &WorkspaceScope, id: Uuid) -> laravel::Result<Admission> {
    scope
        .serialize(async || {
            let Some(run) = find_run(scope, id).await? else {
                return Ok(Admission::Inactive);
            };
            if run.status == "running" {
                return Ok(Admission::Busy);
            }
            if !matches!(run.status.as_str(), "queued" | "retrying")
                || run.cancel_requested_at.is_some()
            {
                return Ok(Admission::Inactive);
            }
            let task = task_for(scope, &run).await?;
            if let Some(state) = task_override(&run, &task) {
                finish(scope, &run, &task, state, None, Timestamp::now()).await?;
                return Ok(Admission::Inactive);
            }
            // Stale routine definitions cannot consume a semantic attempt.
            if is_routine(&run)
                && Box::pin(crate::domains::routines::execution::live_definition(
                    scope, &run, &task,
                ))
                .await?
                .is_none()
            {
                finish(
                    scope,
                    &run,
                    &task,
                    RunState::Cancelled,
                    None,
                    Timestamp::now(),
                )
                .await?;
                return Ok(Admission::Inactive);
            }
            let Some(agent) = run.agent_id.as_deref() else {
                finish(
                    scope,
                    &run,
                    &task,
                    RunState::Failed,
                    Some("Run has no agent."),
                    Timestamp::now(),
                )
                .await?;
                return Ok(Admission::Inactive);
            };
            let Some(record) = active_agent(scope, agent).await? else {
                finish(
                    scope,
                    &run,
                    &task,
                    RunState::Failed,
                    Some("Run agent is unavailable."),
                    Timestamp::now(),
                )
                .await?;
                return Ok(Admission::Inactive);
            };
            let now = Timestamp::now();
            // New work remains queued visibly as paused until the workspace
            // operator resumes the agent. Do not admit it on a fresh delivery.
            if matches!(record.status.as_str(), "offline" | "paused") {
                let reason = if record.status == "paused" {
                    "Agent is paused."
                } else {
                    "Agent is offline."
                };
                finish(scope, &run, &task, RunState::Waiting, Some(reason), now).await?;
                return Ok(Admission::Inactive);
            }
            if let Some(deadline) = record.sleeping_until.filter(|until| *until > now) {
                let delay = deadline.as_second().saturating_sub(now.as_second()).max(1);
                return Ok(Admission::Sleeping(u64::try_from(delay).unwrap_or(1)));
            }
            // A resumed script has no replay-safe guest continuation.
            if (run.kind == "routine_script" && run.attempt_count > 0)
                || (!run.resume_attempt && run.attempt_count >= run.max_attempts)
            {
                finish(
                    scope,
                    &run,
                    &task,
                    RunState::Failed,
                    Some("Run attempt limit reached."),
                    Timestamp::now(),
                )
                .await?;
                return Ok(Admission::Inactive);
            }
            if scope
                .query::<AgentRun>()
                .filter(AgentRun::agent_id.eq(agent))
                .filter(AgentRun::status.eq("running"))
                .exists()
                .await?
            {
                return Ok(Admission::Busy);
            }

            let now = Timestamp::now();
            let lease = Lease {
                run_id: id,
                token: Uuid::new_v4(),
                attempt: run.attempt_count + i32::from(!run.resume_attempt),
            };
            WorkspaceScope::update::<AgentRun>(
                scope,
                id,
                ScopedChanges::default()
                    .set(AgentRun::status, "running")?
                    .set(AgentRun::lease_token, lease.token)?
                    .set(AgentRun::lease_until_epoch, now.as_second() + LEASE_SECONDS)?
                    .set(AgentRun::attempt_count, lease.attempt)?
                    .set(AgentRun::resume_attempt, false)?
                    .set(AgentRun::started_at, run.started_at.unwrap_or(now))?
                    .set(AgentRun::heartbeat_at, now)?
                    .set(AgentRun::updated_at, now)?,
            )
            .await?;
            WorkspaceScope::update::<RunTask>(
                scope,
                task.id,
                ScopedChanges::default()
                    .set(RunTask::status, "active")?
                    .set(RunTask::started_at, task.started_at.unwrap_or(now))?
                    .set(RunTask::updated_at, now)?,
            )
            .await?;
            if is_routine(&run) && record.status == "idle" {
                super::events::routine_agent_status(scope, &run, &record, "working").await?;
            }
            super::events::transition(scope, &run, "started", Some("active")).await?;
            Ok(Admission::Acquired(lease))
        })
        .await
}

/// Renew a lease only when neither human control nor expiry has fenced it.
pub async fn checkpoint(scope: &WorkspaceScope, lease: Lease) -> laravel::Result<bool> {
    renew_lease(scope, lease, false).await
}

/// Keep the slot occupied while a claimed tool is still draining. Tool
/// checkpoints continue to reject starting work after a pause or cancellation.
pub(crate) async fn heartbeat_tool(scope: &WorkspaceScope, lease: Lease) -> laravel::Result<bool> {
    renew_lease(scope, lease, true).await
}

async fn renew_lease(
    scope: &WorkspaceScope,
    lease: Lease,
    draining: bool,
) -> laravel::Result<bool> {
    scope
        .serialize(async || {
            let Some(run) = find_run(scope, lease.run_id).await? else {
                return Ok(false);
            };
            let now = Timestamp::now();
            if !lease.holds(&run, now)
                || (!draining && task_override(&run, &task_for(scope, &run).await?).is_some())
            {
                return Ok(false);
            }
            WorkspaceScope::update::<AgentRun>(
                scope,
                run.id,
                ScopedChanges::default()
                    .set(AgentRun::heartbeat_at, now)?
                    .set(AgentRun::lease_until_epoch, now.as_second() + LEASE_SECONDS)?,
            )
            .await?;
            Ok(true)
        })
        .await
}

/// Record a cancellation before releasing the slot. A running worker owns
/// release until it acknowledges the cancellation or the lease expires.
pub async fn cancel(scope: &WorkspaceScope, id: Uuid) -> laravel::Result<bool> {
    scope
        .serialize(async || {
            let Some(run) = find_run(scope, id).await? else {
                return Ok(false);
            };
            if terminal(&run.status) || run.cancel_requested_at.is_some() {
                return Ok(false);
            }
            let now = Timestamp::now();
            let task = task_for(scope, &run).await?;
            if terminal(&task.status) {
                return Ok(false);
            }
            WorkspaceScope::update::<AgentRun>(
                scope,
                id,
                ScopedChanges::default()
                    .set(AgentRun::cancel_requested_at, now)?
                    .set(AgentRun::updated_at, now)?,
            )
            .await?;
            if run.status != "running" {
                finish(scope, &run, &task, RunState::Cancelled, None, now).await?;
            }
            if run.status == "running" {
                super::events::transition(scope, &run, "cancel_requested", None).await?;
            }
            Ok(true)
        })
        .await
}

/// Set the human-visible pause flag. A live worker drains before becoming
/// waiting, which prevents a resume overlapping an in-flight side effect.
pub async fn pause(scope: &WorkspaceScope, id: Uuid) -> laravel::Result<bool> {
    scope
        .serialize(async || {
            let Some(run) = find_run(scope, id).await? else {
                return Ok(false);
            };
            if terminal(&run.status) || run.cancel_requested_at.is_some() {
                return Ok(false);
            }
            let task = task_for(scope, &run).await?;
            if terminal(&task.status) {
                return Ok(false);
            }
            if task.status == "paused" && run.last_error.as_deref() != Some("approval_required") {
                return Ok(false);
            }
            let now = Timestamp::now();
            if run.status == "running" {
                WorkspaceScope::update::<RunTask>(
                    scope,
                    task.id,
                    ScopedChanges::default()
                        .set(RunTask::status, "paused")?
                        .set(RunTask::updated_at, now)?,
                )
                .await?;
                super::events::transition(scope, &run, "pause_requested", Some("paused")).await?;
            } else {
                finish(scope, &run, &task, RunState::Waiting, None, now).await?;
            }
            Ok(true)
        })
        .await
}

/// Make a waiting run queueable again. The caller must authorize the resume
/// before invoking this repository operation.
pub async fn resume(scope: &WorkspaceScope, id: Uuid) -> laravel::Result<bool> {
    resume_waiting(scope, id, false).await
}

/// A resolved approval may wake only a run waiting specifically for approval.
pub async fn resume_approval(scope: &WorkspaceScope, id: Uuid) -> laravel::Result<bool> {
    resume_waiting(scope, id, true).await
}

/// Check the reason under the same lock that makes this run queueable.
async fn resume_waiting(
    scope: &WorkspaceScope,
    id: Uuid,
    approval_only: bool,
) -> laravel::Result<bool> {
    scope
        .serialize(async || {
            let Some(run) = find_run(scope, id).await? else {
                return Ok(false);
            };
            if run.status != "waiting" || run.cancel_requested_at.is_some() {
                return Ok(false);
            }
            if approval_only && run.last_error.as_deref() != Some("approval_required") {
                return Ok(false);
            }
            let task = task_for(scope, &run).await?;
            if terminal(&task.status) {
                return Ok(false);
            }
            let now = Timestamp::now();
            WorkspaceScope::update::<AgentRun>(
                scope,
                id,
                ScopedChanges::default()
                    .set(AgentRun::status, "queued")?
                    .set(AgentRun::resume_attempt, run.attempt_count > 0)?
                    .set(AgentRun::dispatch_lease_epoch, 0i64)?
                    .set(AgentRun::updated_at, now)?,
            )
            .await?;
            WorkspaceScope::update::<RunTask>(
                scope,
                task.id,
                ScopedChanges::default()
                    .set(RunTask::status, "pending")?
                    .set(RunTask::updated_at, now)?,
            )
            .await?;
            super::events::transition(scope, &run, "resumed", Some("pending")).await?;
            Ok(true)
        })
        .await
}

/// Settle queueable or parked work at a human's request. A live lease
/// must drain through the worker; it may already be inside a side effect.
pub(crate) async fn finish_from_work(
    scope: &WorkspaceScope,
    id: Uuid,
    success: bool,
    result: Option<serde_json::Value>,
) -> laravel::Result<bool> {
    scope
        .serialize(async || {
            let Some(run) = find_run(scope, id).await? else {
                return Ok(false);
            };
            if !matches!(run.status.as_str(), "queued" | "retrying" | "waiting")
                || run.cancel_requested_at.is_some()
            {
                return Ok(false);
            }
            let task = task_for(scope, &run).await?;
            if terminal(&task.status) {
                return Ok(false);
            }
            let state = if success {
                RunState::Completed
            } else {
                RunState::Failed
            };
            finish(
                scope,
                &run,
                &task,
                state,
                (!success).then_some("task_failed"),
                Timestamp::now(),
            )
            .await?;
            WorkspaceScope::update::<RunTask>(
                scope,
                task.id,
                ScopedChanges::default().set(RunTask::result, result)?,
            )
            .await?;
            Ok(true)
        })
        .await
}

/// Finalize a live lease. Cancellation and externally changed task state take
/// precedence, including when a provider response arrived concurrently.
pub async fn settle(
    scope: &WorkspaceScope,
    lease: Lease,
    outcome: RunState,
    safe_error: Option<&str>,
) -> laravel::Result<bool> {
    settle_with(scope, lease, outcome, safe_error, async |_| Ok(())).await
}

/// Fail a live lease and tell the person in the same transaction. The callback
/// runs only when the run really ends as failed, not when a pause or a
/// cancellation takes precedence.
pub async fn fail(
    scope: &WorkspaceScope,
    lease: Lease,
    safe_error: &str,
    deliver: impl AsyncFnOnce(&AgentRun) -> laravel::Result<()>,
) -> laravel::Result<bool> {
    settle_with(scope, lease, RunState::Failed, Some(safe_error), deliver).await
}

async fn settle_with(
    scope: &WorkspaceScope,
    lease: Lease,
    outcome: RunState,
    safe_error: Option<&str>,
    deliver: impl AsyncFnOnce(&AgentRun) -> laravel::Result<()>,
) -> laravel::Result<bool> {
    scope
        .serialize(async || {
            let Some(run) = find_run(scope, lease.run_id).await? else {
                return Ok(false);
            };
            let now = Timestamp::now();
            if !lease.holds(&run, now) {
                return Ok(false);
            }
            let task = task_for(scope, &run).await?;
            // Manual pause and cancellation supersede the worker's outcome.
            if let Some(state) = task_override(&run, &task) {
                finish(scope, &run, &task, state, None, now).await?;
            } else {
                deliver(&run).await?;
                finish(scope, &run, &task, outcome, safe_error, now).await?;
            }
            Ok(true)
        })
        .await
}

/// Commit the delivery and completion under the same fence. The callback
/// may write a scoped local response and event using this transaction, and
/// must deduplicate already-delivered legacy messages by run ID.
pub async fn complete(
    scope: &WorkspaceScope,
    lease: Lease,
    text: &str,
    deliver: impl AsyncFnOnce(&AgentRun) -> laravel::Result<()>,
) -> laravel::Result<bool> {
    scope
        .serialize(async || {
            let now = Timestamp::now();
            let Some((run, mut task)) = super::executions::live_task(scope, lease, now).await?
            else {
                return Ok(false);
            };
            deliver(&run).await?;
            let mut result = task
                .result
                .as_ref()
                .and_then(serde_json::Value::as_object)
                .cloned()
                .unwrap_or_default();
            result.extend(super::journal::summarize_usage(scope, &run).await?);
            result.insert("response".into(), text.into());
            let result = serde_json::Value::Object(result);
            task.result = Some(result.clone());
            WorkspaceScope::update::<RunTask>(
                scope,
                task.id,
                ScopedChanges::default().set(RunTask::result, result)?,
            )
            .await?;
            finish(scope, &run, &task, RunState::Completed, None, now).await?;
            Ok(true)
        })
        .await
}

/// Obtain the already admitted task's input for assigned-task prompt assembly.
pub(crate) async fn task_prompt(scope: &WorkspaceScope, run: &AgentRun) -> laravel::Result<String> {
    let task = scope
        .find::<RunTask>(run.task_id)
        .await?
        .ok_or_else(|| laravel::Error::msg("Run task is unavailable."))?;
    Ok(match task.description.as_deref() {
        Some(description) if !description.is_empty() => {
            format!("{}\n\n{}", task.title, description)
        }
        _ => task.title,
    })
}

/// Fail abandoned workers in this workspace. New owners never inherit an
/// in-flight side effect from an expired owner.
pub async fn reconcile(scope: &WorkspaceScope) -> laravel::Result<usize> {
    let candidates = scope
        .query::<AgentRun>()
        .filter(AgentRun::status.eq("running"))
        .get()
        .await?;
    let mut settled = 0;
    for candidate in candidates {
        settled += usize::from(
            scope
                .serialize(async || {
                    let Some(run) = find_run(scope, candidate.id).await? else {
                        return Ok(false);
                    };
                    let now = Timestamp::now();
                    let expired = run.lease_until_epoch.map_or_else(
                        || {
                            run.heartbeat_at
                                .or(run.started_at)
                                .or(run.created_at)
                                .is_none_or(|heartbeat| {
                                    heartbeat.as_second() <= now.as_second() - LEGACY_STALE_SECONDS
                                })
                        },
                        |until| until <= now.as_second(),
                    );
                    if run.status != "running" || !expired {
                        return Ok(false);
                    }
                    let task = task_for(scope, &run).await?;
                    let state = task_override(&run, &task).unwrap_or(RunState::Failed);
                    finish(
                        scope,
                        &run,
                        &task,
                        state,
                        Some("Run worker lease expired."),
                        now,
                    )
                    .await?;
                    Ok(true)
                })
                .await?,
        );
    }
    Ok(settled)
}

/// The run foreign key alone does not establish tenant ownership.
pub(crate) async fn task_for(scope: &WorkspaceScope, run: &AgentRun) -> laravel::Result<RunTask> {
    scope
        .lock::<RunTask>(run.task_id)
        .await?
        .ok_or_else(|| laravel::Error::msg("Run task is unavailable."))
}

pub(super) fn task_override(run: &AgentRun, task: &RunTask) -> Option<RunState> {
    if run.cancel_requested_at.is_some() {
        return Some(RunState::Cancelled);
    }
    match task.status.as_str() {
        "cancelled" => Some(RunState::Cancelled),
        "paused" => Some(RunState::Waiting),
        "failed" => Some(RunState::Failed),
        "completed" => Some(RunState::Completed),
        _ if task.agent_id != run.agent_id
            || task.channel_id != run.channel_id
            || task.trigger_message_id != run.trigger_message_id =>
        {
            Some(RunState::Failed)
        }
        _ => None,
    }
}

/// Complete both halves of the control plane under the caller's workspace lock.
fn is_routine(run: &AgentRun) -> bool {
    matches!(run.kind.as_str(), "routine_agent" | "routine_script")
}

async fn finish(
    scope: &WorkspaceScope,
    run: &AgentRun,
    task: &RunTask,
    state: RunState,
    safe_error: Option<&str>,
    now: Timestamp,
) -> laravel::Result<()> {
    if is_routine(run) && !terminal(&task.status) {
        Box::pin(crate::domains::routines::execution::record_outcome(
            scope, run, task, state, safe_error, now,
        ))
        .await?;
    }
    let finished = state.terminal().then_some(now);
    WorkspaceScope::update::<AgentRun>(
        scope,
        run.id,
        ScopedChanges::default()
            .set(AgentRun::status, state.as_str())?
            .set(AgentRun::lease_token, None::<Uuid>)?
            .set(AgentRun::lease_until_epoch, None::<i64>)?
            .set(AgentRun::finished_at, finished)?
            .set(
                AgentRun::runtime_journal,
                if state.terminal() {
                    None
                } else {
                    run.runtime_journal.clone()
                },
            )?
            .set(AgentRun::last_error, safe_error.map(str::to_owned))?
            .set(AgentRun::heartbeat_at, now)?
            .set(AgentRun::updated_at, now)?,
    )
    .await?;
    if !terminal(&task.status) {
        let mut changes = ScopedChanges::default()
            .set(RunTask::status, state.task_status())?
            .set(RunTask::completed_at, finished)?
            .set(RunTask::updated_at, now)?;
        if state == RunState::Failed
            && task.result.is_none()
            && is_routine(run)
            && let Some(message) = safe_error
        {
            changes = changes.set(RunTask::result, serde_json::json!({"error": message}))?;
        }
        WorkspaceScope::update::<RunTask>(scope, task.id, changes).await?;
    }
    if is_routine(run)
        && run.status == "running"
        && let Some(agent_id) = run.agent_id.as_deref()
        && let Some(agent) = active_agent(scope, agent_id).await?
        && agent.status == "working"
    {
        super::events::routine_agent_status(scope, run, &agent, "idle").await?;
    }
    super::events::transition(
        scope,
        run,
        state.as_str(),
        (!terminal(&task.status)).then_some(state.task_status()),
    )
    .await?;
    Ok(())
}

/// Count an agent's visible tasks and fetch its ten most recent previews.
/// Private channels must be filtered before querying or aggregating tasks.
pub(crate) async fn overview_tasks(
    scope: &WorkspaceScope,
    agent_id: &str,
    channel_ids: Vec<String>,
) -> laravel::Result<(u64, u64, Vec<RunTask>)> {
    let visible = || {
        scope
            .query::<RunTask>()
            .filter(RunTask::agent_id.eq(agent_id))
            .filter(RunTask::channel_id.is_null() | RunTask::channel_id.is_in(channel_ids.clone()))
    };
    let total = visible().count().await?;
    let completed = visible()
        .filter(RunTask::status.eq("completed"))
        .count()
        .await?;
    let recent = visible()
        .order_by(RunTask::created_at.desc())
        .order_by(RunTask::id.desc())
        .limit(10)
        .get()
        .await?;
    Ok((total, completed, recent))
}
