//! Commit completed turns, replay state and usage under the active run fence.

use laravel::{
    model::{Column, model},
    numeric::Decimal,
    str::Uuid,
    time::Timestamp,
};
use opencompany_ai::{ResponseMetadata, Usage};

use crate::models::workspace_scope::{
    Direct, ScopedChanges, ScopedModel, WorkspaceOwned, WorkspaceScope,
};

use super::{AgentRun, Lease, executions::live_task};

/// Existing workspace usage ledger. Provider costs use the legacy fixed-scale
/// numeric columns and are retained independently of the replay buffer.
#[model(table = "llm_usage_events")]
pub(crate) struct UsageRow {
    pub(crate) id: Uuid,
    workspace_id: Uuid,
    pub(crate) agent_id: Option<String>,
    task_id: Option<String>,
    pub(crate) purpose: String,
    pub(crate) requested_provider: Option<String>,
    pub(crate) requested_model: Option<String>,
    pub(crate) resolved_provider: Option<String>,
    pub(crate) resolved_model: Option<String>,
    provider_generation_id: Option<String>,
    pub(crate) prompt_tokens: i64,
    pub(crate) completion_tokens: i64,
    pub(crate) cache_read_tokens: i64,
    pub(crate) cache_write_tokens: i64,
    reasoning_tokens: i64,
    pub(crate) tool_calls_count: i64,
    pub(crate) generation_time_ms: Option<i64>,
    pub(crate) estimated_cost_usd: Option<Decimal>,
    pub(crate) actual_cost_usd: Option<Decimal>,
    cost_source: String,
    pub(crate) occurred_at: Timestamp,
    created_at: Option<Timestamp>,
    updated_at: Option<Timestamp>,
}

impl ScopedModel for UsageRow {
    type Owner = Direct;
}

impl WorkspaceOwned for UsageRow {
    const WORKSPACE: Column<Self, Uuid> = Self::workspace_id;
}

/// Accounting for one complete provider turn. The transport's generation ID
/// is preserved for later actual-cost reconciliation.
pub struct TurnUsage<'a> {
    pub requested_provider: &'a str,
    pub requested_model: &'a str,
    pub resolved_provider: &'a str,
    pub resolved_model: &'a str,
    pub usage: Usage,
    pub metadata: &'a ResponseMetadata,
    pub tool_calls: usize,
    pub generation_time_ms: u128,
    pub estimated_cost: Option<f64>,
}

/// Commit the encrypted state before a tool executes. If present, one usage
/// row is committed with the completed assistant turn that incurred it.
pub async fn save_journal(
    scope: &WorkspaceScope,
    lease: Lease,
    ciphertext: String,
    usage: Option<TurnUsage<'_>>,
) -> laravel::Result<bool> {
    scope
        .serialize(async || {
            let now = Timestamp::now();
            let Some((run, _)) = live_task(scope, lease, now).await? else {
                return Ok(false);
            };
            WorkspaceScope::update::<AgentRun>(
                scope,
                run.id,
                ScopedChanges::default()
                    .set(AgentRun::runtime_journal, ciphertext)?
                    .set(AgentRun::updated_at, now)?,
            )
            .await?;
            if let Some(usage) = usage {
                let purpose = if run.kind == "chat" {
                    "chat_response"
                } else {
                    run.kind.as_str()
                };
                record_usage(
                    scope,
                    run.agent_id.as_deref(),
                    Some(run.task_id.to_string()),
                    purpose,
                    usage,
                    now,
                )
                .await?;
            }
            Ok(true)
        })
        .await
}

/// Aggregate normalized turn costs for existing task diagnostics. The ledger
/// remains the source of truth even after the replay journal is discarded.
pub(super) async fn summarize_usage(
    scope: &WorkspaceScope,
    run: &AgentRun,
) -> laravel::Result<serde_json::Map<String, serde_json::Value>> {
    let events = scope
        .query::<UsageRow>()
        .filter(UsageRow::task_id.eq(run.task_id.to_string()))
        .get()
        .await?;
    if events.is_empty() {
        return Ok(serde_json::Map::new());
    }
    let mut total = [0i64; 6];
    for event in events {
        for (sum, added) in total.iter_mut().zip([
            event.prompt_tokens,
            event.completion_tokens,
            event.cache_read_tokens,
            event.cache_write_tokens,
            event.tool_calls_count,
            event.generation_time_ms.unwrap_or_default(),
        ]) {
            *sum = sum.saturating_add(added);
        }
    }
    Ok([
        ("prompt_tokens", total[0]),
        ("completion_tokens", total[1]),
        ("cache_read_tokens", total[2]),
        ("cache_write_tokens", total[3]),
        ("tool_calls_count", total[4]),
        ("generation_time_ms", total[5]),
    ]
    .into_iter()
    .map(|(key, value)| (key.to_owned(), value.into()))
    .collect())
}

/// Round provider-reported money to the existing ledger's eight decimals.
/// Ignore malformed provider-reported prices without suppressing token counts.
fn cost(value: Option<f64>) -> Option<Decimal> {
    value
        .filter(|value| (0.0..999_999.999_999_99).contains(value))
        .and_then(|value| format!("{value:.8}").parse().ok())
}

/// Record a completed channel summary turn, including provider usage when a
/// newer compaction wins the eventual checkpoint.
pub(crate) async fn record_compaction_usage(
    scope: &WorkspaceScope,
    agent: &str,
    turn: TurnUsage<'_>,
) -> laravel::Result<()> {
    record_usage(
        scope,
        Some(agent),
        None,
        "compaction",
        turn,
        Timestamp::now(),
    )
    .await
}

/// Record a completed Gateway call in the same workspace ledger as agent turns.
pub(crate) async fn record_gateway_usage(
    scope: &WorkspaceScope,
    purpose: &str,
    turn: TurnUsage<'_>,
) -> laravel::Result<()> {
    record_usage(scope, None, None, purpose, turn, Timestamp::now()).await
}

/// Attribute normalized usage to the exact run, without storing prompts or responses.
async fn record_usage(
    scope: &WorkspaceScope,
    agent: Option<&str>,
    task: Option<String>,
    purpose: &str,
    turn: TurnUsage<'_>,
    now: Timestamp,
) -> laravel::Result<()> {
    let estimated = cost(turn.estimated_cost);
    let actual = cost(turn.metadata.actual_cost_usd);
    let source = if actual.is_some() {
        "provider_response"
    } else if estimated.is_some() {
        "catalog_estimate"
    } else {
        "unknown"
    };
    let count = |tokens: u64| i64::try_from(tokens).unwrap_or(i64::MAX);
    WorkspaceScope::create::<UsageRow>(
        scope,
        Uuid::new_v4(),
        (),
        ScopedChanges::default()
            .set(UsageRow::agent_id, agent.map(str::to_owned))?
            .set(UsageRow::task_id, task)?
            .set(UsageRow::purpose, purpose)?
            .set(UsageRow::requested_provider, turn.requested_provider)?
            .set(UsageRow::requested_model, turn.requested_model)?
            .set(UsageRow::resolved_provider, turn.resolved_provider)?
            .set(UsageRow::resolved_model, turn.resolved_model)?
            .set(
                UsageRow::provider_generation_id,
                turn.metadata.response_id.clone(),
            )?
            .set(UsageRow::prompt_tokens, count(turn.usage.input))?
            .set(UsageRow::completion_tokens, count(turn.usage.output))?
            .set(UsageRow::cache_read_tokens, count(turn.usage.cache_read))?
            .set(UsageRow::cache_write_tokens, count(turn.usage.cache_write))?
            .set(UsageRow::reasoning_tokens, count(turn.usage.reasoning))?
            .set(
                UsageRow::tool_calls_count,
                i64::try_from(turn.tool_calls).unwrap_or(i64::MAX),
            )?
            .set(
                UsageRow::generation_time_ms,
                i64::try_from(turn.generation_time_ms).unwrap_or(i64::MAX),
            )?
            .set(UsageRow::estimated_cost_usd, estimated)?
            .set(UsageRow::actual_cost_usd, actual)?
            .set(UsageRow::cost_source, source)?
            .set(UsageRow::occurred_at, now)?
            .set(UsageRow::created_at, now)?
            .set(UsageRow::updated_at, now)?,
    )
    .await?;
    Ok(())
}
