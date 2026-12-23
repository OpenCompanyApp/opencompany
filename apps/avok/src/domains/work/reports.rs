//! Workspace usage and activity counters. Usage consumes the same durable
//! normalized ledger the worker writes on every completed turn.

use std::collections::BTreeMap;

use laravel::time::Timestamp;
use serde_json::{Value, json};

use crate::models::{
    chat,
    runtime::UsageRow,
    work::{approvals::pending_count, usage},
    workspaces::list_participants,
};

use super::WorkAccess;

/// Workspace counters include only work and channel data the caller may see.
pub(crate) async fn status(access: &WorkAccess<'_>) -> laravel::Result<Value> {
    let readable = access.readable().await?;
    let scope = access.scope();
    let today = Timestamp::from_second(Timestamp::now().as_second().div_euclid(86_400) * 86_400)?;
    let counts = chat::status_counts(scope, &readable, today).await?;
    let pending = pending_count(
        scope,
        &readable,
        &super::trash::hidden(access.workspace, access.principal.id()).await?,
    )
    .await?;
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
    let online = agents
        .iter()
        .filter(|agent| matches!(agent.status.as_str(), "working" | "idle"))
        .count();
    let mut roster = Vec::with_capacity(agents.len());
    for agent in agents {
        roster.push(json!({
            "id": agent.id, "name": agent.name, "status": agent.status,
            "current_task": chat::current_task_title(scope, &readable, &agent.id).await?,
        }));
    }
    Ok(json!({
        "agents": roster, "agents_online": online, "agents_total": roster.len(),
        "tasks_active": counts.tasks_active, "tasks_completed": counts.tasks_completed,
        "tasks_today": counts.tasks_today, "tasks_failed": counts.tasks_failed,
        "pending_approvals": pending,
        "messages_total": counts.messages_total, "messages_today": counts.messages_today,
    }))
}

#[derive(Default)]
struct Metrics {
    count: u64,
    prompt: u64,
    completion: u64,
    cache_read: u64,
    cache_write: u64,
    tools: u64,
    elapsed: u64,
    measured: u64,
    estimated: f64,
    actual: f64,
    cost: Option<f64>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Bucket {
    Summary,
    Daily,
    Agent,
    Model,
    Source,
}

impl Metrics {
    /// Accumulate the ledger's persisted numeric fields without retaining raw usage.
    fn add(&mut self, row: &UsageRow) {
        let int = |v| u64::try_from(v).unwrap_or_default();
        let money = |v: Option<&laravel::numeric::Decimal>| {
            v.and_then(|value| value.to_string().parse::<f64>().ok())
        };
        self.count += 1;
        self.prompt = self.prompt.saturating_add(int(row.prompt_tokens));
        self.completion = self.completion.saturating_add(int(row.completion_tokens));
        self.cache_read = self.cache_read.saturating_add(int(row.cache_read_tokens));
        self.cache_write = self.cache_write.saturating_add(int(row.cache_write_tokens));
        self.tools = self.tools.saturating_add(int(row.tool_calls_count));
        if let Some(elapsed) = row.generation_time_ms.filter(|n| *n > 0) {
            self.measured += 1;
            self.elapsed = self.elapsed.saturating_add(int(elapsed));
        }
        let estimated = money(row.estimated_cost_usd.as_ref());
        let actual = money(row.actual_cost_usd.as_ref());
        self.estimated += estimated.unwrap_or_default();
        self.actual += actual.unwrap_or_default();
        // Some providers bill an amount and have no catalog price, others are
        // the reverse. Count each record once, and keep "unknown" apart from free.
        if let Some(cost) = actual.or(estimated) {
            *self.cost.get_or_insert_default() += cost;
        }
    }

    fn tokens(&self) -> u64 {
        self.prompt.saturating_add(self.completion)
    }

    /// The API uses null for metrics PHP does not provide in some groupings.
    fn wire(&self, bucket: Bucket, mut keys: Value) -> Value {
        let speed = matches!(bucket, Bucket::Summary | Bucket::Agent | Bucket::Model);
        let extended = bucket == Bucket::Summary;
        keys["count"] = json!(self.count);
        keys["prompt_tokens"] = json!(self.prompt);
        keys["completion_tokens"] = json!(self.completion);
        keys["cache_read_tokens"] = json!((bucket != Bucket::Source).then_some(self.cache_read));
        keys["cache_write_tokens"] = json!(extended.then_some(self.cache_write));
        keys["tool_calls"] = json!(extended.then_some(self.tools));
        keys["avg_generation_time_ms"] = json!(speed.then(|| {
            if self.measured == 0 {
                0
            } else {
                (self.elapsed as f64 / self.measured as f64).round() as u64
            }
        }));
        keys["avg_tokens_per_second"] = json!(speed.then_some(0.0));
        keys["estimated_cost_usd"] = json!(self.estimated);
        keys["actual_cost_usd"] = json!(self.actual);
        keys["cost_usd"] = json!(self.cost);
        keys
    }
}

/// Compute the usage report for one rolling window ending at the request time.
pub(crate) async fn token_usage(
    access: &WorkAccess<'_>,
    days: Option<i64>,
) -> laravel::Result<Value> {
    let now = Timestamp::now();
    let lower = days
        .map(|days| Timestamp::from_second(now.as_second() - days * 86_400))
        .transpose()?;
    let scope = access.scope();
    let mut summary = Metrics::default();
    let mut dates = BTreeMap::<String, Metrics>::new();
    let mut agents = BTreeMap::<String, Metrics>::new();
    let mut models = BTreeMap::<(Option<String>, Option<String>), Metrics>::new();
    let mut sources = BTreeMap::<String, Metrics>::new();
    let mut after = None;
    loop {
        let batch = usage::batch(scope, lower, now, after).await?;
        let Some(last) = batch.last() else {
            break;
        };
        after = Some(last.id);
        for row in &batch {
            summary.add(row);
            let time = row.occurred_at.to_string();
            dates
                .entry(time.split('T').next().unwrap_or(&time).to_owned())
                .or_default()
                .add(row);
            if let Some(id) = row.agent_id.as_ref() {
                agents.entry(id.clone()).or_default().add(row);
            }
            models
                .entry((
                    row.resolved_model
                        .as_ref()
                        .or(row.requested_model.as_ref())
                        .cloned(),
                    row.resolved_provider
                        .as_ref()
                        .or(row.requested_provider.as_ref())
                        .cloned(),
                ))
                .or_default()
                .add(row);
            sources.entry(row.purpose.clone()).or_default().add(row);
        }
    }
    let people = list_participants(scope).await?;
    let mut agents = by_tokens(agents).into_iter().filter_map(|(id, totals)| {
        let person = people.iter().find(|person| person.id == id && person.kind == "agent")?;
        Some(totals.wire(Bucket::Agent, json!({
            "agent_id": id, "agent_name": person.name, "agent_avatar": person.avatar, "agent_type": person.agent_type,
        })))
    });
    let models = by_tokens(models)
        .into_iter()
        .map(|((model, provider), totals)| {
            totals.wire(Bucket::Model, json!({"model":model, "provider":provider}))
        });
    let sources = by_tokens(sources)
        .into_iter()
        .map(|(source, totals)| totals.wire(Bucket::Source, json!({"source":source})));
    let daily = dates
        .into_iter()
        .map(|(date, totals)| totals.wire(Bucket::Daily, json!({"date":date})));
    Ok(json!({
        "summary": summary.wire(Bucket::Summary, json!({})),
        "daily": daily.collect::<Vec<_>>(), "agents": agents.by_ref().collect::<Vec<_>>(),
        "models": models.collect::<Vec<_>>(), "sources": sources.collect::<Vec<_>>(),
    }))
}

fn by_tokens<K: Ord>(buckets: BTreeMap<K, Metrics>) -> Vec<(K, Metrics)> {
    let mut buckets: Vec<_> = buckets.into_iter().collect();
    buckets.sort_by_key(|(_, totals)| std::cmp::Reverse(totals.tokens()));
    buckets
}
