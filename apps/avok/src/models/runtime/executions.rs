//! Ordered, durable claims for calls that may produce side effects.

use laravel::{
    model::{Column, model},
    str::Uuid,
    time::Timestamp,
};

use crate::models::workspace_scope::{
    Direct, OwnedThrough, ScopedChanges, ScopedModel, Through, WorkspaceOwned, WorkspaceScope,
};

use super::runs::{AgentRun, Lease, RunTask, find_run, task_for, task_override};

/// An execution row belongs directly to its workspace. The repository also
/// verifies its run on every write because the legacy foreign keys are separate.
#[model(table = "agent_tool_executions")]
struct Execution {
    id: Uuid,
    workspace_id: Uuid,
    agent_run_id: Uuid,
    surface: String,
    sequence: i32,
    tool_name: String,
    signature: String,
    tool_invocation_id: Option<String>,
    status: String,
    result_payload: Option<String>,
    error: Option<String>,
    started_at: Option<Timestamp>,
    finished_at: Option<Timestamp>,
    created_at: Option<Timestamp>,
    updated_at: Option<Timestamp>,
}

impl ScopedModel for Execution {
    type Owner = Direct;
}

impl WorkspaceOwned for Execution {
    const WORKSPACE: Column<Self, Uuid> = Self::workspace_id;
}

/// Display evidence is scoped through its parent task. It is committed with
/// the execution outcome, leaving no window before writing the checkpoint.
#[model(table = "task_steps")]
pub struct ToolStep {
    pub id: Uuid,
    pub task_id: Uuid,
    pub description: String,
    pub status: String,
    pub step_type: String,
    pub metadata: Option<serde_json::Value>,
    pub tool_invocation_id: Option<String>,
    pub started_at: Option<Timestamp>,
    pub completed_at: Option<Timestamp>,
    pub created_at: Option<Timestamp>,
    pub updated_at: Option<Timestamp>,
}

impl ScopedModel for ToolStep {
    type Owner = Through<RunTask>;
}

impl OwnedThrough<RunTask> for ToolStep {
    const PARENT_KEY: Column<Self, Uuid> = Self::task_id;
}

/// List the step timeline through the owning task. The chat caller authorizes
/// the channel and task before exposing these rows.
pub async fn response_steps(scope: &WorkspaceScope, task: Uuid) -> laravel::Result<Vec<ToolStep>> {
    scope
        .query::<ToolStep>()
        .filter(ToolStep::task_id.eq(task))
        .order_by(ToolStep::created_at.asc())
        .order_by(ToolStep::id.asc())
        .get()
        .await
}

/// Ordered call metadata from the trusted runtime. Raw arguments are omitted
/// so the ledger never needs to hold their unencrypted contents.
#[derive(Clone, Copy)]
pub struct ToolPosition<'a> {
    pub surface: &'a str,
    pub sequence: i32,
    pub name: &'a str,
    pub signature: &'a str,
    pub invocation: &'a str,
}

/// One pre-call decision. Only Fresh lets the worker enter the tool.
#[derive(Debug, Eq, PartialEq)]
pub enum Claim {
    Fresh(Uuid),
    Replay(String),
    Ambiguous,
    Inactive,
}

/// Claim a slot or recover its encrypted result. The lease and workspace
/// predicate are checked inside the same transaction that writes the claim.
pub async fn claim_tool(
    scope: &WorkspaceScope,
    lease: Lease,
    call: ToolPosition<'_>,
) -> laravel::Result<Claim> {
    scope
        .serialize(async || {
            let now = Timestamp::now();
            let Some((run, _)) = live_task(scope, lease, now).await? else {
                return Ok(Claim::Inactive);
            };
            if let Some(previous) = existing_tool(scope, run.id, &call).await? {
                return Ok(previous);
            }
            let id = Uuid::new_v4();
            WorkspaceScope::create::<Execution>(
                scope,
                id,
                (),
                ScopedChanges::default()
                    .set(Execution::agent_run_id, run.id)?
                    .set(Execution::surface, call.surface)?
                    .set(Execution::sequence, call.sequence)?
                    .set(Execution::tool_name, call.name)?
                    .set(Execution::signature, call.signature)?
                    .set(Execution::tool_invocation_id, call.invocation)?
                    .set(Execution::started_at, now)?
                    .set(Execution::created_at, now)?
                    .set(Execution::updated_at, now)?,
            )
            .await?;
            Ok(Claim::Fresh(id))
        })
        .await
}

/// Recover an earlier claim without creating a new one. The caller must
/// check its lease and hold the workspace transition lock.
pub(crate) async fn existing_tool(
    scope: &WorkspaceScope,
    run: Uuid,
    call: &ToolPosition<'_>,
) -> laravel::Result<Option<Claim>> {
    let Some(previous) = scope
        .query::<Execution>()
        .filter(Execution::agent_run_id.eq(run))
        .filter(Execution::surface.eq(call.surface))
        .filter(Execution::sequence.eq(call.sequence))
        .first()
        .await?
    else {
        return Ok(None);
    };
    if previous.signature == call.signature
        && previous.tool_name == call.name
        && previous.status == "completed"
        && let Some(result) = previous.result_payload
    {
        return Ok(Some(Claim::Replay(result)));
    }
    mark_ambiguous(scope, previous.id, Timestamp::now()).await?;
    Ok(Some(Claim::Ambiguous))
}

/// Release a provider or standalone VFS claim before staged effects publish. The caller has
/// parked a nested shell command or persisted a frozen change-set approval.
/// Other started claims remain ambiguous.
pub(crate) async fn release_parked_tool(
    scope: &WorkspaceScope,
    lease: Lease,
    id: Uuid,
    position: &ToolPosition<'_>,
) -> laravel::Result<bool> {
    scope
        .serialize(async || {
            let Some(run) = find_run(scope, lease.run_id()).await? else {
                return Ok(false);
            };
            if !lease.holds(&run, Timestamp::now()) {
                return Ok(false);
            }
            let Some(execution) = scope.find::<Execution>(id).await? else {
                return Ok(false);
            };
            if execution.agent_run_id != run.id
                || execution.status != "running"
                || !matches!(execution.surface.as_str(), "provider" | "vfs")
                || execution.surface != position.surface
                || execution.sequence != position.sequence
                || execution.tool_name != position.name
                || execution.signature != position.signature
                || execution.tool_invocation_id.as_deref() != Some(position.invocation)
            {
                return Ok(false);
            }
            Ok(WorkspaceScope::delete::<Execution>(scope, id).await? == 1)
        })
        .await
}

/// Commit encrypted replay data and human-visible evidence together, or flag an
/// ambiguous outcome when the tool did not return a definitive result.
pub async fn finish_tool(
    scope: &WorkspaceScope,
    lease: Lease,
    id: Uuid,
    ciphertext: Option<String>,
) -> laravel::Result<bool> {
    scope
        .serialize(async || {
            let now = Timestamp::now();
            // A control request prevents new calls, but the live owner must
            // retain the definitive result of a side effect it already began.
            let Some(run) = find_run(scope, lease.run_id()).await? else {
                return Ok(false);
            };
            if !lease.holds(&run, now) {
                return Ok(false);
            }
            let task = task_for(scope, &run).await?;
            let Some(execution) = scope.find::<Execution>(id).await? else {
                return Ok(false);
            };
            if execution.agent_run_id != run.id || execution.status != "running" {
                return Ok(false);
            }
            let Some(ciphertext) = ciphertext else {
                mark_ambiguous(scope, id, now).await?;
                return Ok(true);
            };
            WorkspaceScope::update::<Execution>(
                scope,
                id,
                ScopedChanges::default()
                    .set(Execution::status, "completed")?
                    .set(Execution::result_payload, ciphertext)?
                    .set(Execution::finished_at, now)?
                    .set(Execution::updated_at, now)?,
            )
            .await?;
            let step = ScopedChanges::default()
                .set(
                    ToolStep::description,
                    format!("Executed {}", execution.tool_name),
                )?
                .set(ToolStep::status, "completed")?
                .set(ToolStep::step_type, "tool_call")?
                .set(ToolStep::tool_invocation_id, execution.tool_invocation_id)?
                .set(ToolStep::started_at, execution.started_at)?
                .set(ToolStep::completed_at, now)?
                .set(ToolStep::created_at, now)?
                .set(ToolStep::updated_at, now)?;
            if WorkspaceScope::create::<ToolStep>(scope, Uuid::new_v4(), task.id, step)
                .await?
                .is_none()
            {
                return Err(laravel::Error::msg("Tool step task is unavailable."));
            }
            super::events::tool_completed(
                scope,
                &run,
                id,
                &execution.tool_name,
                execution.sequence,
            )
            .await?;
            Ok(true)
        })
        .await
}

/// Recheck the run and its task while the caller owns the workspace lock.
pub(crate) async fn live_task(
    scope: &WorkspaceScope,
    lease: Lease,
    now: Timestamp,
) -> laravel::Result<Option<(AgentRun, RunTask)>> {
    let Some(run) = find_run(scope, lease.run_id()).await? else {
        return Ok(None);
    };
    if !lease.holds(&run, now) {
        return Ok(None);
    }
    let task = task_for(scope, &run).await?;
    if task_override(&run, &task).is_some() {
        return Ok(None);
    }
    Ok(Some((run, task)))
}

/// Record uncertainty using a fixed diagnostic that cannot expose tool data.
async fn mark_ambiguous(scope: &WorkspaceScope, id: Uuid, now: Timestamp) -> laravel::Result<()> {
    WorkspaceScope::update::<Execution>(
        scope,
        id,
        ScopedChanges::default()
            .set(Execution::status, "ambiguous")?
            .set(
                Execution::error,
                "The tool outcome could not be safely replayed.",
            )?
            .set(Execution::finished_at, now)?
            .set(Execution::updated_at, now)?,
    )
    .await?;
    Ok(())
}
