//! Queue delivery and transactional replacement of derived document chunks.
//! Provider work takes place outside the workspace's mutation lock.

use std::collections::{BTreeMap, BTreeSet};

use laravel::{
    queue::{Queueable, job},
    str::Uuid,
};
use memory_core::chunking::{IndexedChunk, indexed_chunks};

use super::{
    Settings,
    models::{Embedder, embedding_model},
};
use crate::models::{
    agents::find_agent,
    docs::Document,
    memory::{self, Epoch, index},
    workspace_admin::operations,
    workspace_scope::WorkspaceScope,
};

/// Queue only opaque workspace, document and reset identifiers. Laravel
/// publishes after the outer mutation commits, including admin replay writes.
#[derive(Queueable)]
struct IndexDocument {
    workspace: Uuid,
    document: String,
    epoch: Epoch,
}

/// Queue one changed document. Folder topology changes need no reindex for
/// visibility: all searches authorize against the current tree.
pub(crate) async fn queue_document(scope: &WorkspaceScope, row: &Document) -> laravel::Result<()> {
    if !row.is_folder {
        dispatch(scope, row.id.clone(), index::epoch(scope).await?).await?;
    }
    Ok(())
}

async fn dispatch(scope: &WorkspaceScope, document: String, epoch: Epoch) -> laravel::Result<()> {
    IndexDocument {
        workspace: scope.id(),
        document,
        epoch,
    }
    .dispatch()
    .await?;
    Ok(())
}

/// Invalidate pre-reset deliveries before clearing this workspace's chunks
/// and cache. The caller owns the audited workspace transaction.
pub(crate) async fn reset_index(scope: &WorkspaceScope) -> laravel::Result<u64> {
    index::advance_epoch(scope).await?;
    operations::clear_vectors(scope).await
}

/// Return the count of eligible document jobs registered for after-commit delivery.
pub(crate) async fn reindex(scope: &WorkspaceScope, fresh: bool) -> laravel::Result<usize> {
    if fresh {
        reset_index(scope).await?;
    }
    let documents = memory::indexable(scope).await?;
    let count = documents.len();
    let epoch = index::epoch(scope).await?;
    for document in documents {
        dispatch(scope, document, epoch).await?;
    }
    Ok(count)
}

#[job(name = "opencompany.memory.index_document", tries = 3, backoff = [10.seconds(), 30.seconds()])]
impl IndexDocument {
    /// Index the latest live source. Old deliveries are harmless, and a
    /// configured provider failure leaves text searchable while the job retries.
    async fn handle(self) -> laravel::Result<()> {
        let scope = WorkspaceScope::new(self.workspace);
        let settings = Settings::for_scope(&scope).await?;
        let embedder = embedding_model(&scope, &settings).await;
        index_document(
            &scope,
            &self.document,
            self.epoch,
            &settings.defaults.chunking,
            embedder.as_deref(),
        )
        .await
    }
}

/// Generate unique cache misses, then recheck the document and reset epoch
/// before publishing any provider output. A newer delivery owns new content.
async fn index_document(
    scope: &WorkspaceScope,
    id: &str,
    epoch: Epoch,
    config: &memory_core::config::ChunkingConfig,
    embedder: Option<&dyn Embedder>,
) -> laravel::Result<()> {
    let Some(source) = memory::source(scope, id).await? else {
        return Ok(());
    };
    if source.is_folder || index::epoch(scope).await? != epoch {
        return Ok(());
    }
    let chunks = if source.deleted_at.is_some() {
        Vec::new()
    } else {
        indexed_chunks(&index_text(&source.content, &source.content_format), config)?
    };
    let vectors = match embedder {
        Some(embedder) => load_vectors(scope, embedder, &chunks).await,
        None => Ok(BTreeMap::new()),
    };
    let failed = vectors.is_err();
    let vectors = vectors.unwrap_or_default();
    let published = scope
        .serialize(async || {
            let Some(current) = memory::source(scope, id).await? else {
                return Ok(false);
            };
            if current.content != source.content
                || current.content_format != source.content_format
                || current.deleted_at != source.deleted_at
                || current.is_folder
                || index::epoch(scope).await? != epoch
            {
                return Ok(false);
            }
            let (collection, agent) = collection(scope, &current).await?;
            let space = embedder.map(Embedder::space);
            let chunks = chunks
                .into_iter()
                .map(|chunk| {
                    let vector = vectors.get(&chunk.content_hash).cloned();
                    (chunk, vector)
                })
                .collect::<Vec<_>>();
            Box::pin(index::replace(
                scope,
                &current,
                collection,
                agent.as_deref(),
                space.map(|entry| entry.key.as_str()),
                &chunks,
                failed,
            ))
            .await?;
            if let Some(space) = space {
                for (hash, vector) in &vectors {
                    index::remember(
                        scope,
                        &space.cache_key(hash),
                        &space.provider,
                        &space.model,
                        vector,
                    )
                    .await?;
                }
            }
            Ok(true)
        })
        .await?;
    if published && failed {
        return Err(laravel::Error::msg(
            "Memory embedding request did not complete.",
        ));
    }
    Ok(())
}

/// Deduplicate by content hash before inference and validate the entire
/// ordered provider response before writing any vectors.
async fn load_vectors(
    scope: &WorkspaceScope,
    embedder: &dyn Embedder,
    chunks: &[IndexedChunk],
) -> laravel::Result<BTreeMap<String, Vec<f32>>> {
    let mut vectors = BTreeMap::new();
    let mut misses = BTreeMap::new();
    for chunk in chunks {
        if vectors.contains_key(&chunk.content_hash) || misses.contains_key(&chunk.content_hash) {
            continue;
        }
        match index::cached(scope, &embedder.space().cache_key(&chunk.content_hash)).await? {
            Some(vector) if valid_vector(&vector) => {
                vectors.insert(chunk.content_hash.clone(), vector);
            }
            _ => {
                misses.insert(chunk.content_hash.clone(), chunk.content.clone());
            }
        }
    }
    let misses = misses.into_iter().collect::<Vec<_>>();
    for batch in misses.chunks(32) {
        let texts = batch
            .iter()
            .map(|(_, text)| text.clone())
            .collect::<Vec<_>>();
        let output = embedder.embed(scope, &texts).await?;
        if output.len() != batch.len() || output.iter().any(|vector| !valid_vector(vector)) {
            return Err(laravel::Error::msg(
                "Embedding provider returned invalid vectors.",
            ));
        }
        vectors.extend(batch.iter().map(|(hash, _)| hash.clone()).zip(output));
    }
    if let Some(first) = vectors.values().next()
        && vectors.values().any(|vector| vector.len() != first.len())
    {
        return Err(laravel::Error::msg(
            "Embedding provider returned inconsistent dimensions.",
        ));
    }
    Ok(vectors)
}

pub(super) fn valid_vector(vector: &[f32]) -> bool {
    (1..=16_000).contains(&vector.len())
        && vector.iter().all(|value| value.is_finite())
        && vector.iter().any(|value| *value != 0.0)
}

/// Resolve the stored collection from the trusted agent root, never from a
/// title supplied by a user or an agent argument. Search independently checks
/// current paths and access so old metadata cannot grant visibility.
async fn collection(
    scope: &WorkspaceScope,
    source: &Document,
) -> laravel::Result<(&'static str, Option<String>)> {
    let mut path = Vec::new();
    let mut seen = BTreeSet::new();
    let mut parent = source.parent_id.clone();
    while let Some(id) = parent {
        if !seen.insert(id.clone()) {
            return Ok(("general", None));
        }
        let Some(folder) = memory::source(scope, &id).await? else {
            return Ok(("general", None));
        };
        parent = folder.parent_id.clone();
        path.push(folder);
    }
    if let [base, root, tail @ ..] = path.iter().rev().collect::<Vec<_>>().as_slice()
        && base.title == "agents"
        && root.is_system
        && let Some(agent) = find_agent(scope, &root.author_id).await?
        && agent
            .docs_folder_id
            .as_deref()
            .is_none_or(|id| id == root.id)
    {
        let kind = match tail {
            [first, ..] if first.title == "identity" && source.title != "MEMORY.md" => "identity",
            [_, second, ..] if second.title == "topics" => "topic",
            [_, second, ..] if second.title == "peers" => "peer",
            _ => "memory",
        };
        return Ok((kind, Some(agent.id)));
    }
    Ok(("general", None))
}

/// Render HTML text nodes with block boundaries and decoded entities.
fn index_text(content: &str, format: &str) -> String {
    if format != "html" {
        return content.to_owned();
    }
    let html = scraper::Html::parse_fragment(content);
    let mut output = String::new();
    for node in html.tree.root().descendants() {
        if let Some(element) = node.value().as_element() {
            match element.name() {
                "p" | "div" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "li" | "tr"
                | "blockquote" => output.push_str("\n\n"),
                "br" => output.push('\n'),
                _ => {}
            }
        }
        if let Some(text) = node.value().as_text()
            && !node.ancestors().any(|parent| {
                parent
                    .value()
                    .as_element()
                    .is_some_and(|element| matches!(element.name(), "style" | "script"))
            })
        {
            output.push_str(text);
        }
    }
    output
}
