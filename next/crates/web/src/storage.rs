//! Workspace cache identity and app-owned storage interfaces.

use serde::Serialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::{
    JsonMap, WebCapability, WebError, WebFetchResponse, WebSearchResponse,
    php_compat::{json::php_json_encode, rtrim},
    transport::WebFuture,
};

/// Resolve a setting inside the application's workspace boundary.
/// Applications using async persistence supply a settings snapshot for the operation.
pub trait WorkspaceSettings: Send + Sync {
    /// Return an explicit override when one exists.
    fn get(&self, workspace_id: Option<&str>, key: &str) -> Option<Value>;
}

/// Cached search and fetch responses with their fields intact.
#[derive(Clone)]
pub enum CachedResponse {
    /// Results of a search.
    Search(WebSearchResponse),
    /// An extracted page, including raw HTML when available.
    Fetch(Box<WebFetchResponse>),
}

/// Application-owned transient result cache.
pub trait WebCache: Send + Sync {
    /// Get a response by its tenant-scoped key.
    fn get<'a>(&'a self, key: &'a str) -> WebFuture<'a, Option<CachedResponse>>;

    /// Store a response for the given number of seconds.
    fn put<'a>(
        &'a self,
        key: &'a str,
        value: CachedResponse,
        ttl_seconds: u64,
    ) -> WebFuture<'a, ()>;
}

/// Audit event attributes. The application adds identity and timestamp for the event itself.
#[derive(Debug, Serialize)]
pub struct WebUsageEvent {
    /// Workspace whose request was processed.
    pub workspace_id: Option<String>,
    /// Agent requesting it.
    pub agent_id: Option<String>,
    /// Human the agent acts for.
    pub user_id: Option<String>,
    /// Requested capability.
    pub capability: WebCapability,
    /// Attempted or successful provider.
    pub provider: String,
    /// SHA-256 of the normalized request payload.
    pub request_hash: String,
    /// Query when the capability is search.
    pub query: Option<String>,
    /// Target when the capability is fetch.
    pub url: Option<String>,
    /// Final page URL when the fetch succeeded.
    pub final_url: Option<String>,
    /// Page status when available.
    pub status_code: Option<u16>,
    /// Page content type when known.
    pub content_type: Option<String>,
    /// Search result count.
    pub result_count: Option<usize>,
    /// Fetched bytes when reported by the provider.
    pub bytes: Option<u64>,
    /// Whether this returned cached data.
    pub cache_hit: bool,
    /// Whether the attempt succeeded.
    pub success: bool,
    /// Bounded failure message.
    pub error: Option<String>,
    /// Provider diagnostics, with response bodies and headers removed.
    pub metadata: Option<JsonMap>,
}

impl WebUsageEvent {
    /// Start an attempt with a stable request identity and no response data.
    pub(crate) fn new(
        capability: WebCapability,
        provider: &str,
        payload: &Value,
        workspace_id: &Option<String>,
        agent_id: &Option<String>,
        user_id: &Option<String>,
    ) -> Self {
        Self {
            workspace_id: workspace_id.clone(),
            agent_id: agent_id.clone(),
            user_id: user_id.clone(),
            capability,
            provider: provider.to_owned(),
            request_hash: request_hash(payload),
            query: payload["query"].as_str().map(str::to_owned),
            url: payload["url"].as_str().map(str::to_owned),
            final_url: None,
            status_code: None,
            content_type: None,
            result_count: None,
            bytes: None,
            cache_hit: false,
            success: false,
            error: None,
            metadata: None,
        }
    }

    /// Keep a bounded single error for audit storage.
    pub(crate) fn failed(mut self, error: &WebError) -> Self {
        let message = error.message();
        self.error = Some(if message.chars().count() > 2000 {
            rtrim(&message.chars().take(2000).collect::<String>()).to_owned()
        } else {
            message.to_owned()
        });
        self
    }

    /// Record a successful response with projected diagnostics.
    pub(crate) fn searched(mut self, response: &WebSearchResponse) -> Self {
        self.success = true;
        self.cache_hit = response.cache_hit;
        self.provider.clone_from(&response.provider);
        self.result_count = Some(response.results.len());
        self.metadata = Some(safe_metadata(&response.metadata));
        self
    }

    /// Record a successful page without storing its text or HTML.
    pub(crate) fn fetched(mut self, response: &WebFetchResponse) -> Self {
        self.success = true;
        self.cache_hit = response.cache_hit;
        self.provider.clone_from(&response.provider);
        self.final_url.clone_from(&response.final_url);
        self.status_code = response.status_code;
        self.content_type.clone_from(&response.content_type);
        self.bytes = response.meta.get("bytes").and_then(Value::as_u64);
        self.metadata = Some(safe_metadata(&response.meta));
        self
    }
}

/// Best-effort application audit sink. Storage errors must not fail the web operation.
pub trait WebUsageRecorder: Send + Sync {
    /// Persist one attempt, or discard it when the storage is unavailable.
    fn record(&self, event: WebUsageEvent) -> WebFuture<'_, ()>;
}

/// SHA-256 of the exact PHP JSON bytes used for usage identity.
pub fn request_hash(payload: &Value) -> String {
    use std::fmt::Write;
    let mut hash = String::with_capacity(64);
    for byte in Sha256::digest(php_json_encode(payload, 0).as_bytes()) {
        let _ = write!(hash, "{byte:02x}");
    }
    hash
}

/// Tenant-scoped cache identity. Only calls without a workspace use the global scope.
pub fn cache_key(
    capability: WebCapability,
    provider: &str,
    payload: &Value,
    workspace_id: Option<&str>,
) -> String {
    let identity = json!({
        "workspace_id": workspace_id.unwrap_or("global"), "capability": capability.as_str(),
        "provider": provider, "payload": payload
    });
    format!("web:{}", request_hash(&identity))
}

/// Strip diagnostics that may contain full pages or provider response bodies.
fn safe_metadata(metadata: &JsonMap) -> JsonMap {
    metadata
        .iter()
        .filter(|(key, _)| {
            !matches!(
                key.as_str(),
                "headers" | "raw" | "raw_response" | "content" | "html" | "body"
            )
        })
        .map(|(key, value)| (key.clone(), value.clone()))
        .collect()
}
