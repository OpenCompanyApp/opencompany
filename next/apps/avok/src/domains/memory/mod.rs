//! Derived document search and durable agent memory. The docs and runtime
//! domains own caller authorization. This service owns indexing and ranking.

mod indexing;
mod models;
mod recall;
pub(crate) mod tools;

use laravel::config::Env;
use memory_core::config::{ChunkingConfig, ScopeMode};
use serde_json::Value;

use crate::models::{memory, workspace_scope::WorkspaceScope};

pub(crate) use indexing::{queue_document, reindex, reset_index};
pub use models::{Embedder, Space};
pub(crate) use recall::{agent_memory_allowed, prompt_memory, reset_memory, search};

/// Use the local trigram index for exact VFS search hints. The Docs domain
/// supplies authorized IDs and the shell confirms matches in current content.
pub(crate) async fn literal_documents(
    scope: &WorkspaceScope,
    allowed: &[&str],
    needle: &str,
    ignore_case: bool,
    limit: usize,
) -> laravel::Result<Vec<String>> {
    memory::index::literal_documents(scope, allowed, needle, ignore_case, limit).await
}

/// Installation fallback settings. A provider and model must be selected by
/// the operator or workspace before any embedding/reranking request is sent.
pub(crate) struct Defaults {
    embedding: Option<String>,
    dimensions: Option<u32>,
    embeddings_enabled: bool,
    reranking: Option<String>,
    reranking_enabled: bool,
    scope: ScopeMode,
    chunking: ChunkingConfig,
    pub(crate) flush_enabled: bool,
}

impl Defaults {
    pub(crate) fn from_env(env: &Env) -> Self {
        Self {
            embedding: pair(
                env.get("MEMORY_EMBEDDING_PROVIDER"),
                env.get("MEMORY_EMBEDDING_MODEL"),
            ),
            dimensions: env.get("MEMORY_EMBEDDING_DIMENSIONS"),
            embeddings_enabled: env.get("MEMORY_EMBEDDINGS_ENABLED").unwrap_or(true),
            reranking: pair(
                env.get("MEMORY_RERANKING_PROVIDER"),
                env.get("MEMORY_RERANKING_MODEL"),
            ),
            reranking_enabled: env.get("MEMORY_RERANKING_ENABLED").unwrap_or(true),
            scope: env
                .get::<String>("MEMORY_SCOPE_DEFAULT")
                .as_deref()
                .map(ScopeMode::parse)
                .unwrap_or_default(),
            chunking: ChunkingConfig {
                max_chunk_size: env.get("MEMORY_CHUNK_SIZE").unwrap_or(512).max(1),
                chunk_overlap: env.get("MEMORY_CHUNK_OVERLAP").unwrap_or(64).max(0),
                ..ChunkingConfig::default()
            },
            flush_enabled: env.get("MEMORY_FLUSH_ENABLED").unwrap_or(true),
        }
    }
}

fn pair(provider: Option<String>, model_name: Option<String>) -> Option<String> {
    Some(format!("{}:{}", provider?, model_name?))
}

struct Settings {
    defaults: laravel::container::Inject<Defaults>,
    workspace: Value,
}

impl Settings {
    async fn for_scope(scope: &WorkspaceScope) -> laravel::Result<Self> {
        Ok(Self {
            defaults: laravel::resolve::<Defaults>().await?,
            workspace: memory::settings(scope).await?,
        })
    }

    fn embeddings_enabled(&self) -> bool {
        self.workspace["memory_embeddings_enabled"]
            .as_bool()
            .unwrap_or(self.defaults.embeddings_enabled)
    }

    fn embedding(&self) -> Option<(&str, Option<u32>)> {
        let dimensions = self.workspace["memory_embedding_dimensions"]
            .as_u64()
            .and_then(|value| u32::try_from(value).ok())
            .or(self.defaults.dimensions);
        Some((
            self.workspace["memory_embedding_model"]
                .as_str()
                .or(self.defaults.embedding.as_deref())?,
            dimensions,
        ))
    }

    fn reranking(&self) -> Option<&str> {
        self.workspace["memory_reranking_enabled"]
            .as_bool()
            .unwrap_or(self.defaults.reranking_enabled)
            .then(|| {
                self.workspace["memory_reranking_model"]
                    .as_str()
                    .or(self.defaults.reranking.as_deref())
            })
            .flatten()
    }

    fn scope(&self) -> ScopeMode {
        self.workspace["memory_scope"]
            .as_str()
            .map(ScopeMode::parse)
            .unwrap_or_else(|| self.defaults.scope.clone())
    }
}
