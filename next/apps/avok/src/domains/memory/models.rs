//! App-owned embedding and reranking transport. Resolves credentials and
//! endpoints through the runtime provider resolver and never returns secrets.

use std::sync::Arc;

use async_trait::async_trait;
use memory_core::rerank::{self, RankedDocument};
use opencompany_ai::{ApiFormat, ChatRequest, Message, StopReason};
use sha2::{Digest, Sha256};

use crate::{
    domains::runtime::{app_host::AppHost, providers::ResolvedProvider},
    models::workspace_scope::WorkspaceScope,
};

/// Resolved embedding space. The opaque key prevents cross-model comparison
/// even for equal dimensions and separates differently configured endpoints.
pub struct Space {
    /// Persisted provider identity.
    pub provider: String,
    /// Persisted embedding model identity.
    pub model: String,
    /// Opaque identifier shared by vectors in the same model space.
    pub key: String,
}

impl Space {
    pub(super) fn cache_key(&self, content_hash: &str) -> String {
        hex::encode(Sha256::digest(format!("{}:{content_hash}", self.key)))
    }
}

/// Optional application-supplied embedding transport. The host resolves the
/// workspace's selected model unless an installation binds this service.
#[async_trait]
pub trait Embedder: Send + Sync {
    /// Model identity for scoping similarity and caching.
    fn space(&self) -> &Space;

    /// Embed the ordered inputs for the given workspace, or fail the batch.
    async fn embed(
        &self,
        scope: &WorkspaceScope,
        texts: &[String],
    ) -> laravel::Result<Vec<Vec<f32>>>;
}

pub(super) async fn embedding_model(
    scope: &WorkspaceScope,
    settings: &super::Settings,
) -> Option<Arc<dyn Embedder>> {
    if !settings.embeddings_enabled() {
        return None;
    }
    if let Ok(embedder) = laravel::resolve::<dyn Embedder>().await {
        return Some(embedder.into());
    }
    let (brain, dimensions) = settings.embedding()?;
    Some(Arc::new(
        EmbeddingClient::resolve(scope, brain, dimensions).await?,
    ))
}

struct EmbeddingClient {
    provider: ResolvedProvider,
    dimensions: Option<u32>,
    space: Space,
}

impl EmbeddingClient {
    /// An absent or disabled provider leaves a working text-only index.
    pub async fn resolve(
        scope: &WorkspaceScope,
        brain: &str,
        dimensions: Option<u32>,
    ) -> Option<Self> {
        let host = laravel::resolve::<AppHost>().await.ok()?;
        let provider = host
            .provider_resolver()
            .resolve_memory_model(scope, brain)
            .await
            .ok()?;
        let info = provider.client.provider().info();
        if info.supports_embeddings == Some(false) {
            return None;
        }
        let key = hex::encode(Sha256::digest(format!(
            "{}\n{}\n{}\n{dimensions:?}",
            info.id, provider.endpoint, provider.model
        )));
        let space = Space {
            provider: info.id.clone(),
            model: provider.model.clone(),
            key,
        };
        Some(Self {
            provider,
            dimensions,
            space,
        })
    }
}

#[async_trait]
impl Embedder for EmbeddingClient {
    fn space(&self) -> &Space {
        &self.space
    }

    async fn embed(&self, _: &WorkspaceScope, texts: &[String]) -> laravel::Result<Vec<Vec<f32>>> {
        self.provider
            .client
            .embed(&self.space.model, texts, self.dimensions)
            .await
            .map(|response| response.vectors)
            .map_err(|_| laravel::Error::msg("Memory embedding request failed."))
    }
}

/// Rerank already authorized content. A partial failure discards the whole
/// rerank to preserve hybrid order and avoids mixing incompatible scores.
pub(super) async fn rerank(
    scope: &WorkspaceScope,
    brain: &str,
    query: &str,
    documents: &[String],
) -> Option<Vec<RankedDocument>> {
    let host = laravel::resolve::<AppHost>().await.ok()?;
    let provider = host
        .provider_resolver()
        .resolve_memory_model(scope, brain)
        .await
        .ok()?;
    if provider.client.provider().info().api_format == ApiFormat::Cohere {
        let rows = provider
            .client
            .rerank(&provider.model, query, documents, Some(documents.len()))
            .await
            .ok()?;
        if rows.len() != documents.len() || rows.iter().any(|row| !row.score.is_finite()) {
            return None;
        }
        return Some(
            rows.into_iter()
                .map(|row| RankedDocument {
                    index: row.index,
                    document: documents[row.index].clone(),
                    score: row.score,
                })
                .collect(),
        );
    }

    let mut ranked = Vec::with_capacity(documents.len());
    for (index, content) in documents.iter().enumerate() {
        let mut request = ChatRequest::new(
            &provider.model,
            vec![
                Message::System {
                    text: rerank::POINTWISE_SYSTEM_PROMPT.into(),
                },
                Message::user(rerank::pointwise_user_message(query, content)),
            ],
        );
        request.options.max_output_tokens = Some(16);
        let answer = provider.client.generate(&request).await.ok()?;
        let text = answer.text();
        if answer.stop_reason != StopReason::Stop
            || !matches!(text.trim().to_ascii_lowercase().as_str(), "yes" | "no")
        {
            return None;
        }
        ranked.push(RankedDocument {
            index,
            document: content.clone(),
            score: rerank::score_judgement(&text),
        });
    }
    Some(rerank::order_by_score(ranked, documents.len()))
}
