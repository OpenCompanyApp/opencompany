//! Provider selection, workspace policy, cache and per-attempt usage.

use serde_json::{Value, json};

use crate::{
    JsonMap, WebCapability, WebError, WebFetchRequest, WebFetchResponse, WebSearchRequest,
    WebSearchResponse,
    extraction::MarkdownPageExtractor,
    php_compat::{
        strings::{int_cast, string_cast},
        trim,
    },
    providers::{DirectOptions, Provider, WebFetchProvider, WebSearchProvider},
    registry::{CredentialStore, ProviderConfig, WebProviderRegistry},
    safety::{PublicTargets, WebAccessPolicy},
    storage::{
        CachedResponse, WebCache, WebUsageEvent, WebUsageRecorder, WorkspaceSettings, cache_key,
    },
    transport::Egress,
};

/// App-level web settings, using dotted keys from the provider configuration.
pub type WebDefaults = JsonMap;

/// Search and fetch orchestration. The app supplies only workspace-scoped storage.
pub struct WebManagers<'a> {
    /// Provider catalog and endpoint defaults.
    pub registry: &'a WebProviderRegistry,
    /// Deployment-wide settings.
    pub defaults: &'a WebDefaults,
    /// Workspace policy and provider selection settings.
    pub settings: &'a dyn WorkspaceSettings,
    /// Scoped integration settings.
    pub credentials: &'a dyn CredentialStore,
    /// Transient result store.
    pub cache: &'a dyn WebCache,
    /// Best-effort usage sink.
    pub usage: &'a dyn WebUsageRecorder,
    /// Public provider API transport.
    pub egress: &'a dyn Egress,
    /// Page transport with any operator-configured exemptions.
    pub direct_egress: &'a dyn Egress,
    /// Public target validation for external readers.
    pub targets: &'a PublicTargets,
}

impl WebManagers<'_> {
    /// Search by explicit override or workspace order. Filter before returning any result.
    pub async fn search(&self, request: &WebSearchRequest) -> Result<WebSearchResponse, WebError> {
        let request = request.normalized();
        if request.query.is_empty() {
            return Err(WebError::provider("Search query is required."));
        }
        let ws = request.workspace_id.as_deref();
        let policy = self.policy(ws);
        let payload = request.cache_payload();
        let mut errors = Vec::new();
        let capability = WebCapability::Search;
        for id in self.order(ws, request.provider.as_deref(), capability, "auto") {
            let event = WebUsageEvent::new(
                capability,
                &id,
                &payload,
                &request.workspace_id,
                &request.agent_id,
                &request.user_id,
            );
            match self.search_one(&id, &request, &payload, &policy).await {
                Ok(response) => {
                    self.usage.record(event.searched(&response)).await;
                    return Ok(response);
                }
                Err(error) => {
                    errors.push(format!("{id}: {error}"));
                    self.usage.record(event.failed(&error)).await;
                }
            }
        }
        Err(WebError::provider(format!(
            "All web search providers failed: {}",
            errors.join("; ")
        )))
    }

    /// Resolve a candidate before using its cache. Reapply current policy to hits.
    async fn search_one(
        &self,
        id: &str,
        r: &WebSearchRequest,
        payload: &Value,
        policy: &WebAccessPolicy,
    ) -> Result<WebSearchResponse, WebError> {
        let ws = r.workspace_id.as_deref();
        let config = self.available(id, WebCapability::Search, ws)?;
        let key = self.key(WebCapability::Search, &config.id, payload, ws, r.no_cache);
        let cached = if let Some(key) = &key {
            self.cache.get(key).await
        } else {
            None
        };
        let mut response = if let Some(CachedResponse::Search(response)) = cached {
            response.with_cache_hit(true)
        } else {
            self.provider(config, policy).search(r).await?
        };
        response.results.retain(|result| {
            let host = net::Url::parse(&result.url).ok();
            let host = host
                .as_ref()
                .and_then(net::Url::host_str)
                .unwrap_or_default();
            policy.allows_host(host, &r.allowed_domains, &r.blocked_domains)
        });
        response.results.truncate(r.max_results as usize);
        if !response.cache_hit
            && let Some(key) = &key
        {
            self.cache
                .put(key, CachedResponse::Search(response.clone()), self.ttl(ws))
                .await;
        }
        Ok(response)
    }

    /// Fetch with a workspace and network policy, ordered fallback, and cached page reuse.
    pub async fn fetch(&self, request: &WebFetchRequest) -> Result<WebFetchResponse, WebError> {
        let request = request.normalized();
        if request.url.is_empty() {
            return Err(WebError::provider("URL is required."));
        }
        let ws = request.workspace_id.as_deref();
        let policy = self.policy(ws);
        let payload = request.cache_payload();
        let capability = WebCapability::Fetch;
        let event_for = |id: &str| {
            WebUsageEvent::new(
                capability,
                id,
                &payload,
                &request.workspace_id,
                &request.agent_id,
                &request.user_id,
            )
        };
        if let Err(error) = policy.check(&request.url) {
            self.usage
                .record(event_for(request.provider.as_deref().unwrap_or("policy")).failed(&error))
                .await;
            return Err(error);
        }

        let mut errors = Vec::new();
        for id in self.order(
            ws,
            request.provider.as_deref(),
            capability,
            &request.strategy,
        ) {
            let event = event_for(&id);
            match self.fetch_one(&id, &request, &payload, &policy).await {
                Ok(response) => {
                    self.usage.record(event.fetched(&response)).await;
                    return Ok(response);
                }
                Err(error) => {
                    self.usage.record(event.failed(&error)).await;
                    if error.is_permanent() {
                        return Err(error);
                    }
                    errors.push(format!("{id}: {error}"));
                }
            }
        }
        Err(WebError::provider(format!(
            "All web fetch providers failed: {}",
            errors.join("; ")
        )))
    }

    /// Enforce external reader permission and final URL policy on both cache hits and misses.
    async fn fetch_one(
        &self,
        id: &str,
        r: &WebFetchRequest,
        payload: &Value,
        policy: &WebAccessPolicy,
    ) -> Result<WebFetchResponse, WebError> {
        let ws = r.workspace_id.as_deref();
        let config = self.available(id, WebCapability::Fetch, ws)?;
        if config.id != "direct"
            && !truthy(&self.setting(
                ws,
                "web_fetch_allow_external",
                "web.fetch.allow_external",
                json!(false),
            ))
        {
            return Err(WebError::provider(
                "External web fetch providers are disabled for this workspace.",
            ));
        }
        let key = self.key(WebCapability::Fetch, &config.id, payload, ws, r.no_cache);
        if let Some(key) = &key
            && let Some(CachedResponse::Fetch(response)) = self.cache.get(key).await
        {
            if let Some(url) = &response.final_url {
                policy.check(url)?;
            }
            return Ok(response.with_cache_hit(true));
        }
        let defaults = DirectOptions::default();
        let direct_options = DirectOptions {
            timeout_seconds: int_cast(&self.setting(
                ws,
                "web_fetch_timeout_seconds",
                "web.fetch.timeout_seconds",
                json!(defaults.timeout_seconds),
            )),
            max_bytes: int_cast(&self.setting(
                ws,
                "web_fetch_max_bytes",
                "web.fetch.max_bytes",
                json!(defaults.max_bytes),
            ))
            .max(1) as u64,
            user_agent: string_cast(&self.setting(
                ws,
                "web_fetch_user_agent",
                "web.fetch.user_agent",
                json!(defaults.user_agent),
            ))
            .unwrap_or_default(),
        };
        let mut response = self
            .provider(config, policy)
            .with_direct_options(direct_options)
            .fetch(r)
            .await?;
        if let Some(url) = &response.final_url {
            policy.check(url)?;
        }
        if response.outline.is_empty() && !trim(&response.content).is_empty() {
            let page = MarkdownPageExtractor.extract(
                &response.content,
                response.title.as_deref(),
                &response.metadata,
            );
            response.content = page.full_content;
            response.sections = page.sections;
            response.outline = page.outline;
        }
        if let Some(key) = &key {
            self.cache
                .put(
                    key,
                    CachedResponse::Fetch(Box::new(response.clone())),
                    self.ttl(ws),
                )
                .await;
        }
        Ok(response)
    }

    /// List enabled and configured providers for the caller's workspace.
    pub fn available_provider_ids(
        &self,
        capability: WebCapability,
        workspace: Option<&str>,
    ) -> Vec<String> {
        self.registry
            .available(capability, self.credentials, workspace)
    }

    /// Resolve a provider and verify its readiness before any cache or network operation.
    fn available(
        &self,
        id: &str,
        capability: WebCapability,
        workspace: Option<&str>,
    ) -> Result<&ProviderConfig, WebError> {
        let config = self.registry.get(id, capability)?;
        if !config.available(self.credentials, workspace) {
            return Err(WebError::provider(format!(
                "{} is not configured.",
                config.label
            )));
        }
        Ok(config)
    }

    /// Bind one attempt to the request's current access policy.
    fn provider<'a>(
        &'a self,
        config: &'a ProviderConfig,
        policy: &'a WebAccessPolicy,
    ) -> Provider<'a> {
        Provider::new(
            config,
            self.credentials,
            self.egress,
            self.direct_egress,
            self.targets,
            policy,
        )
    }

    /// Provider order preserves the first configured spelling, normalizing aliases for deduplication.
    fn order(
        &self,
        ws: Option<&str>,
        provider: Option<&str>,
        capability: WebCapability,
        strategy: &str,
    ) -> Vec<String> {
        if let Some(provider) = provider {
            return vec![provider.to_owned()];
        }
        if strategy == "direct_only" {
            return vec!["direct".to_owned()];
        }
        let (default, fallbacks) = if capability == WebCapability::Search {
            (
                self.setting(
                    ws,
                    "web_search_default_provider",
                    "web.search.default_provider",
                    json!("tavily"),
                ),
                self.setting(
                    ws,
                    "web_search_fallback_providers",
                    "web.search.fallback_providers",
                    json!([]),
                ),
            )
        } else {
            (
                self.setting(
                    ws,
                    "web_fetch_default_provider",
                    "web.fetch.default_provider",
                    json!("direct"),
                ),
                self.setting(
                    ws,
                    "web_fetch_fallback_providers",
                    "web.fetch.fallback_providers",
                    json!(["jina"]),
                ),
            )
        };
        let mut ordered = Vec::new();
        let mut seen = std::collections::HashSet::new();
        for id in default.as_str().into_iter().chain(
            fallbacks
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str),
        ) {
            let canonical = crate::value_objects::normalize_provider(id);
            if (strategy != "provider_only" || canonical != "direct") && seen.insert(canonical) {
                ordered.push(id.to_owned());
            }
        }
        ordered
    }

    /// Read a workspace override before the deployment default.
    pub(crate) fn setting(
        &self,
        workspace: Option<&str>,
        key: &str,
        default_key: &str,
        fallback: Value,
    ) -> Value {
        workspace
            .and_then(|id| self.settings.get(Some(id), key))
            .or_else(|| self.defaults.get(default_key).cloned())
            .unwrap_or(fallback)
    }

    /// Resolve lists from current workspace settings for this operation.
    fn policy(&self, workspace: Option<&str>) -> WebAccessPolicy {
        let list = |setting, config| match self.setting(workspace, setting, config, json!([])) {
            Value::Array(values) => values
                .into_iter()
                .filter_map(|value| value.as_str().map(str::to_owned))
                .collect::<Vec<_>>(),
            _ => Vec::new(),
        };
        WebAccessPolicy::new(
            &list("web_allowed_domains", "web.policy.allowed_domains"),
            &list("web_blocked_domains", "web.policy.blocked_domains"),
        )
    }

    /// Disable both cache reads and writes for bypass requests.
    fn key(
        &self,
        capability: WebCapability,
        provider: &str,
        payload: &Value,
        workspace: Option<&str>,
        bypass: bool,
    ) -> Option<String> {
        (!bypass && self.defaults.get("web.cache.enabled").is_none_or(truthy))
            .then(|| cache_key(capability, provider, payload, workspace))
    }

    /// Cache TTL is a nonnegative deployment or workspace setting.
    fn ttl(&self, workspace: Option<&str>) -> u64 {
        int_cast(&self.setting(
            workspace,
            "web_cache_ttl_seconds",
            "web.cache.ttl_seconds",
            json!(900),
        ))
        .max(0) as u64
    }
}

/// PHP boolean conversion used by the app setting reads.
fn truthy(value: &Value) -> bool {
    match value {
        Value::Null | Value::Bool(false) => false,
        Value::String(value) => !value.is_empty() && value != "0",
        Value::Number(_) => value.as_f64() != Some(0.0),
        Value::Array(values) => !values.is_empty(),
        Value::Object(values) => !values.is_empty(),
        Value::Bool(true) => true,
    }
}
