//! Built-in memory tools. Arguments select a slot within the executing
//! agent's memory tree, never the workspace, agent or conversation.

use std::{collections::BTreeSet, sync::Arc};

use async_trait::async_trait;
use laravel::time::Timestamp;
use opencompany_ai::ToolDefinition;
use opencompany_authz::{Effect, Facts, Request, policy::ActionClass};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::{
    agent_memory_allowed, queue_document,
    recall::{core_file, peer_file},
    search,
};
use crate::{
    domains::{
        events::{Actor, ActorType, EventAudience, EventEnvelope, EventLog},
        runtime::tools::{Tool, ToolContext, ToolRegistry, ToolSource, ToolSpec},
    },
    http::auth::runtime_facts,
    models::{
        agents::{find_agent, identity},
        memory,
        workspace_scope::WorkspaceScope,
    },
};

/// Publish both memory tools through the runtime's usual governance gate.
pub(crate) fn register(registry: &mut ToolRegistry) -> laravel::Result<()> {
    registry.register(Arc::new(RecallMemory))?;
    registry.register(Arc::new(SaveMemory))
}

struct RecallMemory;
struct SaveMemory;

#[derive(Default, Deserialize)]
struct RecallInput {
    query: Option<String>,
    date: Option<String>,
    topic: Option<String>,
    peer: Option<String>,
    limit: Option<i64>,
    max_chars: Option<i64>,
}

/// PHP recall argument names and optionality. Recall handles mode precedence.
pub(crate) fn recall_spec() -> ToolSpec {
    spec(
        "recall_memory",
        "Search long-term memory or load a topic, peer file, or daily log.",
        json!({
            "query":{"type":"string","description":"Search topics, peer notes and logs."},
            "date":{"type":"string","description":"Browse a daily log by YYYY-MM-DD."},
            "topic":{"type":"string","description":"Load a topic by slug."},
            "peer":{"type":"string","description":"Load peer notes by user or agent ID."},
            "limit":{"type":"integer","description":"Maximum number of search results. Default: 6."},
            "max_chars":{"type":"integer","description":"Maximum characters to return. Default: 4000."}
        }),
        &[],
        ActionClass::Read,
    )
}

/// PHP save argument names and optionality, also used in the silent flush.
pub(crate) fn save_spec() -> ToolSpec {
    spec(
        "save_memory",
        "Save a durable memory to the core file, a topic, a daily log, or peer notes.",
        json!({
            "content":{"type":"string","description":"Memory content, including relevant context."},
            "target":{"type":"string","description":"core, topic, log (default), or peer."},
            "category":{"type":"string","description":"preference, decision, learning, fact, or general (default)."},
            "topic":{"type":"string","description":"Topic slug for target topic."},
            "peer_id":{"type":"string","description":"User or agent ID for target peer."},
            "peer_type":{"type":"string","description":"user or agent for target peer."}
        }),
        &["content"],
        ActionClass::ReversibleEdit,
    )
}

fn spec(
    name: &str,
    description: &str,
    properties: Value,
    required: &[&str],
    action_class: ActionClass,
) -> ToolSpec {
    ToolSpec {
        definition: ToolDefinition {
            name: name.into(),
            description: description.into(),
            parameters: json!({"type":"object","properties":properties,"required":required,"additionalProperties":false}),
        },
        action_class,
        source: ToolSource::BuiltIn,
        model_visible: true,
        definition_revision: None,
    }
}

#[async_trait]
impl Tool for RecallMemory {
    fn spec(&self) -> ToolSpec {
        recall_spec()
    }

    async fn execute(&self, context: &ToolContext<'_>, arguments: Value) -> laravel::Result<Value> {
        let agent = active_agent(context)?;
        if !allowed(context, agent).await? {
            return Ok(json!(memory_core::scope::denial_message("recall_memory")));
        }
        let input: RecallInput = serde_json::from_value(arguments)?;
        Ok(json!(recall(context.scope, agent, input).await?))
    }
}

#[async_trait]
impl Tool for SaveMemory {
    fn spec(&self) -> ToolSpec {
        save_spec()
    }

    async fn execute(&self, context: &ToolContext<'_>, arguments: Value) -> laravel::Result<Value> {
        let agent = active_agent(context)?;
        let channel = context.run.channel_id.as_deref();
        if !allowed(context, agent).await? {
            return Ok(json!(memory_core::scope::denial_message("save_memory")));
        }
        let input = match parse_save(arguments, false) {
            Ok(input) => input,
            Err(error) => return Ok(json!(error)),
        };
        let scope = context.scope;
        Ok(json!(
            scope
                .serialize(async || {
                    // The grant and active channel may have changed since registration.
                    if !allowed(context, agent).await? {
                        return Ok(memory_core::scope::denial_message("save_memory"));
                    }
                    // Agent tool authorization intersects the represented
                    // human's current workspace ability before a durable write.
                    if let Some(human) = context.on_behalf_of {
                        let facts = runtime_facts(scope, agent, Some(human)).await?;
                        if !represented_can_write(scope, human, &facts) {
                            return Ok("The represented user cannot save workspace memory.".into());
                        }
                    }
                    Box::pin(save(scope, agent, channel, input)).await
                })
                .await?
        ))
    }
}

/// Require the represented human's current workspace write capability for
/// both a normal tool call and a silent compaction turn.
pub(crate) fn represented_can_write(scope: &WorkspaceScope, human: &str, facts: &Facts) -> bool {
    let request = Request {
        workspace: Some(scope.id().to_string()),
        actor: Some(human.to_owned()),
        on_behalf_of: None,
        action: "workspace.write".into(),
    };
    opencompany_authz::decide(&request, facts).effect == Effect::Allow
}

fn active_agent<'a>(context: &'a ToolContext<'_>) -> laravel::Result<&'a str> {
    context
        .run
        .agent_id
        .as_deref()
        .filter(|_| context.run.workspace_id == context.scope.id())
        .ok_or_else(|| laravel::abort(404))
}

async fn allowed(context: &ToolContext<'_>, agent: &str) -> laravel::Result<bool> {
    agent_memory_allowed(
        context.scope,
        agent,
        context.on_behalf_of,
        context.run.channel_id.as_deref(),
    )
    .await
}

/// Return direct loads immediately, and use the indexed results plus direct
/// lexical fallback for agent files that have not passed through the queue.
async fn recall(
    scope: &WorkspaceScope,
    agent: &str,
    input: RecallInput,
) -> laravel::Result<String> {
    let Some(agent) = find_agent(scope, agent).await? else {
        return Err(laravel::abort(404));
    };
    let files = memory::files(scope, &agent, |_| true).await?;
    let max = input.max_chars.unwrap_or(4000).clamp(0, 24_000) as usize;
    if let Some(topic) = input.topic.filter(|value| !value.is_empty()) {
        let name = format!("{topic}.md");
        return Ok(files
            .iter()
            .find(|(path, _)| path == &["memory", "topics", name.as_str()])
            .filter(|(_, doc)| !doc.content.trim().is_empty())
            .map_or_else(
                || {
                    format!(
                        "Topic '{topic}' not found. Check MEMORY.md index for available topics."
                    )
                },
                |(_, doc)| format!("[Topic: {name}]\n\n{}", bounded(&doc.content, max)),
            ));
    }
    if let Some(peer) = input.peer.filter(|value| !value.is_empty()) {
        return Ok(peer_file(&files, &peer)
            .filter(|(_, doc)| !doc.content.trim().is_empty())
            .map_or_else(
                || format!("No peer memory found for '{peer}'."),
                |(_, doc)| format!("[Peer memory: {peer}]\n\n{}", bounded(&doc.content, max)),
            ));
    }
    if let Some(date) = input.date.filter(|value| !value.is_empty()) {
        if date.len() != 10 || date.parse::<laravel::time::civil::Date>().is_err() {
            return Ok("Error: Invalid date format. Use YYYY-MM-DD (e.g., \"2026-02-14\").".into());
        }
        let name = format!("{date}.md");
        let doc = files
            .iter()
            .find(|(path, _)| path == &["memory", "logs", name.as_str()])
            .or_else(|| {
                files
                    .iter()
                    .find(|(path, _)| path == &["memory", name.as_str()])
            });
        let Some((_, doc)) = doc.filter(|(_, doc)| !doc.content.trim().is_empty()) else {
            return Ok(format!("No memory log found for {date}."));
        };
        let size = doc.content.chars().count();
        let entries = doc.content.matches("---").count() + 1;
        if size <= max {
            return Ok(format!(
                "[Memory log for {date} — {entries} entries, {size} chars]\n\n{}",
                doc.content
            ));
        }
        if input.max_chars.is_none() {
            return Ok(format!(
                "Log for {date} is {size} characters (~{entries} entries). Too large to return in full.\nCall again with max_chars to truncate, e.g.: recall_memory(date: \"{date}\", max_chars: 3000)"
            ));
        }
        let snippet = bounded(&doc.content, max);
        return Ok(format!(
            "[Showing first {max} chars of {size} total — {entries} entries on this day]\n\n{snippet}...\n\n[Truncated — {} chars omitted]",
            size - max
        ));
    }
    if let Some(query) = input.query.filter(|value| !value.trim().is_empty()) {
        let limit = input.limit.unwrap_or(6).clamp(1, 50) as usize;
        let allowed = files
            .iter()
            .map(|(_, doc)| doc.id.clone())
            .collect::<Vec<_>>();
        let query = bounded(&query, 1024);
        let mut entries = Vec::new();
        let mut seen = BTreeSet::new();
        let mut remaining = max;
        let mut push = |entry: String| {
            let size = entry.chars().count() + if entries.is_empty() { 0 } else { 7 };
            if size <= remaining && entries.len() < limit {
                remaining -= size;
                entries.push(entry);
            }
        };
        for hit in search(scope, &allowed, &query, limit, 0.5).await? {
            seen.insert(hit.document_id);
            push(format!(
                "[{}] ({:.0}% match)\n{}",
                hit.collection,
                hit.similarity * 100.0,
                bounded(&hit.content, 700)
            ));
        }
        let needle = query.to_lowercase();
        for (_, doc) in files {
            if !seen.contains(&doc.id) && doc.content.to_lowercase().contains(&needle) {
                push(format!("[{}]\n{}", doc.title, bounded(&doc.content, 700)));
            }
        }
        return Ok(if entries.is_empty() {
            format!("No memories found matching '{query}'.")
        } else {
            format!(
                "Found {} memory/memories:\n\n{}",
                entries.len(),
                entries.join("\n\n---\n\n")
            )
        });
    }
    Ok(
        "Error: Provide \"query\", \"topic\", \"peer\", or \"date\" (YYYY-MM-DD) to recall memory."
            .into(),
    )
}

fn bounded(value: &str, max: usize) -> String {
    value.chars().take(max).collect()
}

#[derive(Deserialize, Serialize)]
pub(crate) struct SaveInput {
    content: String,
    target: Option<String>,
    category: Option<String>,
    topic: Option<String>,
    peer_id: Option<String>,
    peer_type: Option<String>,
}

/// Validate runtime and maintenance inputs alike. The silent turn may write
/// only the two targets explicitly authorized by the flush prompt.
pub(crate) fn parse_save(value: Value, flush: bool) -> Result<SaveInput, &'static str> {
    let input: SaveInput =
        serde_json::from_value(value).map_err(|_| "Invalid memory arguments.")?;
    if input.content.trim().is_empty()
        || input.content.len() > 24_000
        || input.content.contains('\0')
    {
        return Err("Supply memory content of at most 24000 bytes.");
    }
    let valid_name = |name: &str| {
        !name.is_empty()
            && name.len() <= 200
            && name
                .chars()
                .all(|c| c.is_alphanumeric() || matches!(c, '-' | '_' | '.'))
    };
    match input.target.as_deref().unwrap_or("log") {
        "core" | "log" => Ok(input),
        "topic" if !flush && input.topic.as_deref().is_some_and(valid_name) => Ok(input),
        "peer"
            if !flush
                && input.peer_id.as_deref().is_some_and(valid_name)
                && matches!(input.peer_type.as_deref(), Some("user" | "agent")) =>
        {
            Ok(input)
        }
        _ => Err("Invalid memory target or missing target arguments."),
    }
}

/// Persist a validated note, enqueue its index, and audit the write with no
/// private text in event data. The caller owns authorization and transaction.
pub(crate) async fn save(
    scope: &WorkspaceScope,
    agent: &str,
    channel: Option<&str>,
    input: SaveInput,
) -> laravel::Result<String> {
    let agent = find_agent(scope, agent)
        .await?
        .ok_or_else(|| laravel::abort(404))?;
    let category = input
        .category
        .as_deref()
        .filter(|value| {
            matches!(
                *value,
                "preference" | "decision" | "learning" | "fact" | "general"
            )
        })
        .unwrap_or("general");
    let target = input.target.as_deref().unwrap_or("log");
    let doc = match target {
        "core" => {
            let files = memory::files(scope, &agent, |path| {
                path.last().is_some_and(|name| name == "MEMORY.md")
            })
            .await?;
            let existing = core_file(&files).map(|(_, doc)| doc);
            let old = existing.map(|doc| doc.content.as_str()).unwrap_or_default();
            let entry = format!("### {category}\n{}", input.content);
            let body = if old.ends_with(&format!("\n\n{entry}")) {
                old.to_owned()
            } else {
                format!("{old}\n\n{entry}")
            };
            if let Some(doc) = existing {
                memory::replace_content(scope, &doc.id, &body).await?;
                memory::source(scope, &doc.id)
                    .await?
                    .ok_or_else(|| laravel::abort(404))?
            } else {
                identity::write_memory(scope, &agent, &["memory"], "MEMORY.md", &body, false)
                    .await?
            }
        }
        "topic" => {
            let name = format!("{}.md", input.topic.as_deref().unwrap_or_default());
            identity::write_memory(
                scope,
                &agent,
                &["memory", "topics"],
                &name,
                &input.content,
                false,
            )
            .await?
        }
        "peer" => {
            let peer = input.peer_id.as_deref().unwrap_or_default();
            if crate::models::workspaces::participants(scope, &[peer.to_owned()])
                .await?
                .is_empty()
            {
                return Err(laravel::abort(404));
            }
            let name = format!("{peer}.md");
            let kind = if input.peer_type.as_deref() == Some("agent") {
                "agents"
            } else {
                "users"
            };
            identity::write_memory(
                scope,
                &agent,
                &["memory", "peers", kind],
                &name,
                &input.content,
                false,
            )
            .await?
        }
        _ => {
            let now = Timestamp::now().to_string();
            let day = now
                .get(..10)
                .ok_or_else(|| laravel::Error::msg("Invalid memory log date."))?;
            let name = format!("{day}.md");
            let entry = format!("### [{category}]\n\n{}", input.content);
            identity::write_memory(scope, &agent, &["memory", "logs"], &name, &entry, true).await?
        }
    };
    queue_document(scope, &doc).await?;
    let mut event = EventEnvelope::new(
        "agent.memory.saved".parse()?,
        "internal".parse()?,
        Actor {
            kind: ActorType::Agent,
            id: agent.id.parse().ok(),
        },
        EventAudience::Internal,
    );
    event.payload = Some(
        json!({"agent_id":agent.id,"document_id":doc.id,"channel_id":channel,"target":target}),
    );
    EventLog::default().append_current(scope, event).await?;
    Ok(format!("Memory saved to {}.", doc.title))
}
