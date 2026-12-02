//! Hybrid retrieval and private agent memory access. The caller supplies
//! already authorized document candidates, then rechecks before returning IDs.

use std::collections::BTreeMap;

use memory_core::{
    config::SearchConfig,
    scope::can_use_memory_tools,
    search::{self, ScoredHit},
};
use sha2::{Digest, Sha256};

use super::{
    Settings,
    indexing::valid_vector,
    models::{self, embedding_model},
};
use crate::{
    domains::chat::ChatAccess,
    models::{
        agents::{self, find_agent},
        docs::Document,
        memory::{
            self,
            index::{self, Hit},
        },
        workspace_scope::WorkspaceScope,
    },
};

/// Fuse bounded lexical and vector candidate lists using PHP's scoring.
/// Callers choose a set of currently readable source IDs before any ranking.
pub(crate) async fn search(
    scope: &WorkspaceScope,
    allowed: &[String],
    query: &str,
    limit: usize,
    cutoff: f64,
) -> laravel::Result<Vec<Hit>> {
    if allowed.is_empty() || query.trim().is_empty() {
        return Ok(Vec::new());
    }
    let config = SearchConfig::default();
    let limit = limit.clamp(1, config.max_limit);
    let cap = i64::try_from(limit)?;
    let allowed = serde_json::to_string(allowed)?;
    let settings = Settings::for_scope(scope).await?;
    let mut vector = Vec::new();
    if let Some(embedder) = embedding_model(scope, &settings).await {
        let hash = hex::encode(Sha256::digest(query));
        let key = embedder.space().cache_key(&hash);
        let input = match index::cached(scope, &key).await? {
            Some(input) => Some(input),
            None => embedder
                .embed(scope, &[query.to_owned()])
                .await
                .ok()
                .and_then(|mut response| response.pop()),
        };
        if let Some(input) = input.filter(|input| valid_vector(input)) {
            vector =
                index::vector(scope, &allowed, &embedder.space().key, &input, cutoff, cap).await?;
        }
    }
    let lexical = index::lexical(scope, &allowed, query, cap).await?;
    let score = |rows: &[Hit]| {
        rows.iter()
            .map(|hit| ScoredHit {
                id: hit.id.clone(),
                similarity: hit.similarity,
            })
            .collect()
    };
    let ranked = search::fuse(score(&vector), score(&lexical), limit, &config);
    let mut rows = vector
        .into_iter()
        .chain(lexical)
        .map(|row| (row.id.clone(), row))
        .collect::<BTreeMap<_, _>>();
    let mut rows: Vec<_> = ranked
        .into_iter()
        .filter_map(|hit| {
            let mut row = rows.remove(&hit.id)?;
            row.similarity = hit.similarity;
            Some(row)
        })
        .collect();
    if rows.len() > 1
        && let Some(brain) = settings.reranking()
    {
        // Bound optional model work. Reranking only moves the judged prefix;
        // every hybrid candidate remains eligible for the final response.
        let documents = rows
            .iter()
            .take(10)
            .map(|hit| hit.content.clone())
            .collect::<Vec<_>>();
        let ranked = tokio::time::timeout(
            std::time::Duration::from_secs(8),
            models::rerank(scope, brain, query, &documents),
        )
        .await
        .ok()
        .flatten();
        if let Some(ranked) = ranked {
            let mut prefix = rows.drain(..documents.len()).map(Some).collect::<Vec<_>>();
            let mut reordered = Vec::with_capacity(prefix.len() + rows.len());
            for hit in ranked {
                if let Some(mut row) = prefix.get_mut(hit.index).and_then(Option::take) {
                    row.similarity = hit.score.clamp(0.0, 1.0);
                    reordered.push(row);
                }
            }
            reordered.extend(prefix.into_iter().flatten());
            reordered.append(&mut rows);
            return Ok(reordered);
        }
    }
    Ok(rows)
}

/// Verify conversation visibility for the agent and its represented human,
/// then apply the memory channel scope. No tool argument selects a principal.
pub(crate) async fn agent_memory_allowed(
    scope: &WorkspaceScope,
    agent: &str,
    human: Option<&str>,
    channel: Option<&str>,
) -> laravel::Result<bool> {
    let settings = Settings::for_scope(scope).await?;
    let access = ChatAccess::for_agent(scope, agent, human).await?;
    let channel = match channel {
        Some(id) => Some(access.readable_channel(id).await?),
        None => None,
    };
    Ok(can_use_memory_tools(
        settings.scope(),
        channel.as_ref().map(|row| row.r#type.as_str()),
    ))
}

/// Stable core and peer notes are only injected into an authorized private
/// context, and arrive in the prompt frame as untrusted memory data.
pub(crate) async fn prompt_memory(
    scope: &WorkspaceScope,
    agent: &str,
    human: Option<&str>,
    channel: Option<&str>,
) -> laravel::Result<Vec<String>> {
    if !agent_memory_allowed(scope, agent, human, channel).await? {
        return Ok(Vec::new());
    }
    let Some(channel) = channel else {
        return Ok(Vec::new());
    };
    let access = ChatAccess::for_agent(scope, agent, human).await?;
    let channel = access.readable_channel(channel).await?;
    if !matches!(channel.r#type.as_str(), "dm" | "external") {
        return Ok(Vec::new());
    }
    let Some(agent) = find_agent(scope, agent).await? else {
        return Ok(Vec::new());
    };
    let peer = human.map(|human| format!("{human}.md"));
    let files = memory::files(scope, &agent, |path| {
        path.last()
            .is_some_and(|file| file == "MEMORY.md" || Some(file) == peer.as_ref())
    })
    .await?;
    let core = core_file(&files).map(|(_, doc)| doc.content.clone());
    let peer = human
        .and_then(|human| peer_file(&files, human))
        .map(|(_, doc)| doc.content.clone());
    Ok(core.into_iter().chain(peer).collect())
}

/// Prefer the current core path; old workspaces may still use identity/MEMORY.md.
pub(super) fn core_file(files: &[(Vec<String>, Document)]) -> Option<&(Vec<String>, Document)> {
    files
        .iter()
        .find(|(path, _)| path == &["memory", "MEMORY.md"])
        .or_else(|| {
            files
                .iter()
                .find(|(path, _)| path == &["identity", "MEMORY.md"])
        })
}

pub(super) fn peer_file<'a>(
    files: &'a [(Vec<String>, Document)],
    peer: &str,
) -> Option<&'a (Vec<String>, Document)> {
    let name = format!("{peer}.md");
    ["users", "agents"].iter().find_map(|kind| {
        files
            .iter()
            .find(|(path, _)| path == &["memory", "peers", kind, name.as_str()])
    })
}

/// Clear the governed memory files while leaving identity and shared Docs
/// untouched. The workspace-admin command records the actor and outcome.
pub(crate) async fn reset_memory(scope: &WorkspaceScope) -> laravel::Result<()> {
    for agent in agents::resident_agents(scope).get().await? {
        for (_, doc) in memory::files(scope, &agent, |_| true).await? {
            memory::replace_content(scope, &doc.id, "").await?;
            index::replace(scope, &doc, "memory", Some(&agent.id), None, &[], false).await?;
        }
    }
    crate::models::workspace_admin::operations::clear_cache(scope).await?;
    Ok(())
}
