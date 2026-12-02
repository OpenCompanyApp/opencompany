//! Scoped projections for diagnostics and operational settings commands.

use laravel::{
    Result,
    model::{Column, model},
    str::Uuid,
    time::Timestamp,
};
use serde_json::{Value, json};

use crate::models::{
    agents::{Agent, resident_agents},
    docs::Document,
    runtime::{self, AgentRun, RunKind, RunTask},
    workspace_scope::{Direct, ScopedChanges, ScopedModel, WorkspaceOwned, WorkspaceScope},
};

/// Declare direct ownership for the narrow command and diagnostics projections below.
macro_rules! workspace_owned {
    ($($model:ty),+ $(,)?) => {$(
        impl ScopedModel for $model {
            type Owner = Direct;
        }
        impl WorkspaceOwned for $model {
            const WORKSPACE: Column<Self, Uuid> = Self::workspace_id;
        }
    )+};
}

/// Compaction metrics omit conversation content.
#[model(table = "conversation_summaries")]
pub struct Summary {
    pub id: Uuid,
    pub workspace_id: Uuid,
    pub tokens_before: i32,
    pub tokens_after: i32,
    pub updated_at: Option<Timestamp>,
}

/// Scoped projection avoids decoding the vector type.
#[model(table = "document_chunks")]
pub struct Chunk {
    pub id: Uuid,
    pub workspace_id: Uuid,
}

/// Embedding cache invalidation uses only the key and workspace.
#[model(table = "embedding_cache")]
pub struct EmbeddingCache {
    pub id: String,
    pub workspace_id: Uuid,
}

/// Health projection for routines, without their script or instructions.
#[model(table = "routines")]
pub struct Routine {
    pub id: String,
    pub workspace_id: Uuid,
    pub name: String,
    pub is_active: bool,
    pub last_run_at: Option<Timestamp>,
    pub next_run_at: Option<Timestamp>,
    pub run_count: i32,
    pub consecutive_failures: i32,
    pub last_result: Option<Value>,
}

/// MCP discovery health, deliberately omitting URLs, headers and credentials.
#[model(table = "mcp_servers")]
pub struct McpHealth {
    pub id: String,
    pub workspace_id: Uuid,
    pub name: String,
    pub enabled: bool,
    pub discovered_tools: Option<Value>,
    pub tools_discovered_at: Option<Timestamp>,
}

/// Logical run operator metadata, never the global physical queue.
#[model(table = "agent_runs")]
pub struct RunHealth {
    pub id: Uuid,
    pub workspace_id: Uuid,
    pub task_id: Uuid,
    pub kind: String,
    pub status: String,
    pub attempt_count: i32,
    pub last_error: Option<String>,
    pub finished_at: Option<Timestamp>,
    pub created_at: Option<Timestamp>,
    pub metadata: Option<Value>,
}

workspace_owned!(
    Summary,
    Chunk,
    EmbeddingCache,
    Routine,
    McpHealth,
    RunHealth
);

/// Summarize the current workspace's summaries, vectors, runtime and connectors.
pub(crate) async fn diagnostics(scope: &WorkspaceScope) -> Result<Value> {
    use laravel::time::ToSpan;
    let summaries = scope.query::<Summary>().get().await?;
    let latest = summaries.iter().filter_map(|row| row.updated_at).max();
    let (sum, samples) =
        summaries
            .iter()
            .filter(|row| row.tokens_before > 0)
            .fold((0.0, 0), |(sum, n), row| {
                (
                    sum + (1.0 - f64::from(row.tokens_after) / f64::from(row.tokens_before)),
                    n + 1,
                )
            });
    let compression =
        (samples > 0 && sum != 0.0).then(|| (sum * 1000.0 / f64::from(samples)).round() / 10.0);
    // The existing schema requires an embedding for each chunk.
    let chunks = scope.query::<Chunk>().count().await?;
    let cache = scope.query::<EmbeddingCache>().count().await?;
    let routines = scope.query::<Routine>().get().await?;
    let routine_items: Vec<_> = routines.iter().map(|routine| json!({
        "name": routine.name, "is_active": routine.is_active, "last_run_at": routine.last_run_at,
        "next_run_at":routine.next_run_at, "run_count":routine.run_count,
        "consecutive_failures":routine.consecutive_failures,
        "last_error":routine.last_result.as_ref().and_then(|result| result["error"].as_str()),
    })).collect();
    let servers = scope.query::<McpHealth>().get().await?;
    let stale_at = laravel::now().timestamp().checked_sub(1.hour())?;
    let stale = |server: &McpHealth| server.tools_discovered_at.is_none_or(|at| at < stale_at);
    let server_items: Vec<_> = servers.iter().map(|server| json!({
        "name":server.name, "enabled":server.enabled, "tools_discovered_at":server.tools_discovered_at,
        "tool_count":server.discovered_tools.as_ref().and_then(Value::as_array).map_or(0, Vec::len),
        "is_stale":stale(server),
    })).collect();
    let agents = resident_agents(scope).get().await?;
    let agent_items: Vec<_> = agents
        .iter()
        .map(|agent| {
            json!({
                "name":agent.name, "status":agent.status, "last_active":agent.updated_at,
            })
        })
        .collect();
    Ok(json!({
        "compaction":{"summary_count":summaries.len(),"latest_at":latest,"avg_compression_pct":compression},
        "embedding":{"total_chunks":chunks,"indexed_chunks":chunks,"unindexed_chunks":0,"cache_entries":cache},
        "queue": queue_health(scope).await?,
        "routines":{"total":routines.len(),"active":routines.iter().filter(|row| row.is_active).count(),
            "failing":routines.iter().filter(|row| row.consecutive_failures > 0).count(),"items":routine_items},
        "mcp_servers":{"total":servers.len(),"enabled":servers.iter().filter(|row| row.enabled).count(),
            "stale":servers.iter().filter(|row| stale(row)).count(),"items":server_items},
        "agents":{"total":agents.len(),"items":agent_items},
    }))
}

/// Follow the logical run table, which is already tenant-scoped and safe to summarize.
async fn queue_health(scope: &WorkspaceScope) -> Result<Value> {
    let open = scope
        .query::<RunHealth>()
        .filter(RunHealth::status.is_in(["queued", "running", "retrying", "waiting"]));
    let count = open.count().await?;
    let oldest = open
        .order_by(RunHealth::created_at.asc())
        .first()
        .await?
        .and_then(|row| row.created_at);
    let running = scope
        .query::<RunHealth>()
        .filter(RunHealth::status.eq("running"))
        .count()
        .await?;
    let failed = failed_runs(scope)
        .order_by(RunHealth::finished_at.desc())
        .get()
        .await?;
    let failures = failed
        .iter()
        .filter(|run| !has_marker(run, "operator_dismissed_at"))
        .collect::<Vec<_>>();
    let recent: Vec<_> = failures.iter().take(5).map(|row| json!({
        "uuid":row.id,"job":row.kind,"queue":"default",
        "exception":row.last_error.as_deref().unwrap_or_default().chars().take(300).collect::<String>(),
        "failed_at":row.finished_at,"task_id":row.task_id,"attempts":row.attempt_count,
    })).collect();
    Ok(json!({
        "pending_jobs":count,"failed_jobs":failures.len(),"running_jobs":running,
        "oldest_open_at":oldest,"worker_heartbeat":null,"recent_failures":recent,
    }))
}

/// Scope the list of failed work to logical runs inside this workspace.
fn failed_runs(scope: &WorkspaceScope) -> crate::models::workspace_scope::ScopedQuery<RunHealth> {
    scope
        .query::<RunHealth>()
        .filter(RunHealth::status.eq("failed"))
}

fn has_marker(run: &RunHealth, key: &str) -> bool {
    run.metadata
        .as_ref()
        .and_then(|metadata| metadata.get(key))
        .is_some_and(|value| !value.is_null())
}

/// Mark alerts dismissed while retaining the original run and its history.
pub(crate) async fn dismiss_failures(scope: &WorkspaceScope) -> Result<usize> {
    let mut count = 0;
    for run in failed_runs(scope).get().await? {
        if !has_marker(&run, "operator_dismissed_at") {
            mark_run(
                scope,
                run,
                "operator_dismissed_at",
                json!(laravel::now().timestamp()),
                None,
            )
            .await?;
            count += 1;
        }
    }
    Ok(count)
}

/// Keep operator markers on the existing logical record. The original task
/// and run remain immutable evidence of the failed attempt.
async fn mark_run(
    scope: &WorkspaceScope,
    run: RunHealth,
    key: &str,
    value: Value,
    retry: Option<Uuid>,
) -> Result<()> {
    let mut metadata = run
        .metadata
        .and_then(|data| data.as_object().cloned())
        .unwrap_or_default();
    metadata.insert(key.into(), value);
    if let Some(retry) = retry {
        metadata.insert("retry_task_id".into(), json!(retry));
    }
    WorkspaceScope::update(
        scope,
        run.id,
        ScopedChanges::default().set(RunHealth::metadata, Some(Value::Object(metadata)))?,
    )
    .await?;
    Ok(())
}

/// Retry supported logical tasks as new runs. The scheduler dispatches the
/// durable queued work after commit so a replay cannot publish another copy.
pub(crate) async fn retry_failures(scope: &WorkspaceScope) -> Result<usize> {
    let mut count = 0;
    for run in failed_runs(scope)
        .order_by(RunHealth::created_at.asc())
        .get()
        .await?
    {
        if has_marker(&run, "operator_dismissed_at") || has_marker(&run, "retried_at") {
            continue;
        }
        // Routine retries require current routine configuration and scheduling.
        let kind = match run.kind.as_str() {
            "chat" => RunKind::Chat,
            "assigned_task" | "task" => RunKind::AssignedTask,
            "subagent" => RunKind::Subagent,
            _ => continue,
        };
        let Some(task) = scope.find::<RunTask>(run.task_id).await? else {
            continue;
        };
        let id = Uuid::new_v4();
        let now = laravel::now().timestamp();
        WorkspaceScope::create(
            scope,
            id,
            (),
            ScopedChanges::default()
                .set(RunTask::title, task.title)?
                .set(RunTask::source, task.source)?
                .set(RunTask::priority, task.priority)?
                .set(RunTask::description, task.description)?
                .set(RunTask::requester_id, task.requester_id)?
                .set(RunTask::agent_id, task.agent_id)?
                .set(RunTask::channel_id, task.channel_id)?
                .set(RunTask::parent_task_id, task.parent_task_id)?
                .set(RunTask::trigger_message_id, task.trigger_message_id)?
                .set(RunTask::causality_id, task.causality_id)?
                .set(RunTask::causality_depth, task.causality_depth)?
                .set(RunTask::created_at, Some(now))?
                .set(RunTask::updated_at, Some(now))?,
        )
        .await?;
        runtime::ensure_run(scope, id, kind, Uuid::new_v4()).await?;
        mark_run(scope, run, "retried_at", json!(now), Some(id)).await?;
        count += 1;
    }
    Ok(count)
}

/// Agent health transition requested by a settings command.
#[derive(Clone, Copy)]
pub(crate) enum AgentCommand {
    Pause,
    Resume,
    Reset,
}

/// A committed agent state change and the roster field paired with it.
pub(crate) struct AgentStatusChange {
    pub id: String,
    pub status: &'static str,
    pub current_task: Option<String>,
}

/// Apply status changes and reuse the run controller for related live work.
/// Return each changed agent for broadcasting within the same transaction.
pub(crate) async fn change_agents(
    scope: &WorkspaceScope,
    command: AgentCommand,
) -> Result<(Vec<AgentStatusChange>, usize)> {
    let (match_status, status) = match command {
        AgentCommand::Pause => (
            Agent::status.ne("offline") & Agent::status.ne("paused"),
            "paused",
        ),
        AgentCommand::Resume => (Agent::status.is_in(["paused", "sleeping"]), "idle"),
        AgentCommand::Reset => (Agent::status.ne("offline"), "idle"),
    };
    let agents = resident_agents(scope).filter(match_status).get().await?;
    let mut changed = Vec::new();
    for agent in agents {
        let mut fields = ScopedChanges::default()
            .set(Agent::status, status)?
            .set(Agent::updated_at, laravel::now().timestamp())?;
        if matches!(command, AgentCommand::Reset) {
            fields = fields
                .set(Agent::sleeping_until, None::<Timestamp>)?
                .set(Agent::sleeping_reason, None::<String>)?
                .set(Agent::awaiting_approval_id, None::<String>)?
                .set(Agent::awaiting_delegation_ids, None::<Value>)?;
        }
        WorkspaceScope::update(scope, agent.id.clone(), fields).await?;
        changed.push(AgentStatusChange {
            id: agent.id,
            status,
            current_task: agent.current_task,
        });
    }

    let mut runs = scope
        .query::<AgentRun>()
        .filter(AgentRun::agent_id.is_not_null());
    if matches!(command, AgentCommand::Reset) {
        let selected = changed
            .iter()
            .map(|agent| agent.id.clone())
            .collect::<Vec<_>>();
        if selected.is_empty() {
            return Ok((changed, 0));
        }
        runs = runs.filter(AgentRun::agent_id.is_in(selected));
    }
    let statuses: &[&str] = match command {
        AgentCommand::Pause => &["queued", "running", "retrying"],
        AgentCommand::Resume => &["waiting"],
        AgentCommand::Reset => &["queued", "running", "retrying", "waiting"],
    };
    let runs = runs
        .filter(AgentRun::status.is_in(statuses.to_vec()))
        .get()
        .await?;
    let mut tasks = 0;
    for run in runs {
        let updated = match command {
            AgentCommand::Pause => runtime::pause(scope, run.id).await?,
            AgentCommand::Resume if run.last_error.as_deref() != Some("approval_required") => {
                runtime::resume(scope, run.id).await?
            }
            AgentCommand::Resume => false,
            AgentCommand::Reset => runtime::cancel(scope, run.id).await?,
        };
        tasks += usize::from(updated);
    }
    Ok((changed, tasks))
}

/// Remove only owned vectors and optionally their cache entries.
pub(crate) async fn clear_vectors(scope: &WorkspaceScope) -> Result<u64> {
    let count =
        WorkspaceScope::delete_matching::<Chunk>(scope, Chunk::id.expr().is_not_null()).await?;
    clear_cache(scope).await?;
    Ok(count)
}

/// A cache entry is reconstructable and independent of persisted documents.
pub(crate) async fn clear_cache(scope: &WorkspaceScope) -> Result<u64> {
    WorkspaceScope::delete_matching::<EmbeddingCache>(
        scope,
        EmbeddingCache::id.expr().is_not_null(),
    )
    .await
}

/// Clear only persisted summaries. Conversation history remains available.
pub(crate) async fn clear_summaries(scope: &WorkspaceScope) -> Result<u64> {
    WorkspaceScope::delete_matching::<Summary>(scope, Summary::id.expr().is_not_null()).await
}

/// Count documents eligible for the indexing subsystem.
pub(crate) async fn indexable_documents(scope: &WorkspaceScope) -> Result<u64> {
    scope
        .query::<Document>()
        .filter(Document::is_folder.eq(false))
        .filter(Document::deleted_at.is_null())
        .filter(Document::content.ne(""))
        .count()
        .await
}

/// Check for configured MCP destinations before asking the registered discovery subsystem.
pub(crate) async fn enabled_mcp(scope: &WorkspaceScope) -> Result<bool> {
    scope
        .query::<McpHealth>()
        .filter(McpHealth::enabled.eq(true))
        .exists()
        .await
}
