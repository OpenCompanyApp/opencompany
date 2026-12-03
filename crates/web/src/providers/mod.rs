//! Provider contracts and built-in adapters.

mod direct;
mod fetch;
mod search;
mod zai;

use serde_json::Value;

use crate::{
    JsonMap, WebCapability, WebError, WebFetchRequest, WebFetchResponse, WebSearchRequest,
    WebSearchResponse,
    php_compat::utf8::utf8_to_utf8,
    registry::{CredentialStore, ProviderConfig},
    safety::{PublicTargets, WebAccessPolicy},
    transport::{Egress, HttpRequest, HttpResponse, WebFuture},
};

/// Identity and readiness shared by provider implementations.
pub trait WebProvider: Send + Sync {
    /// Stable provider identifier.
    fn id(&self) -> &str;
    /// Display name from the app-owned catalog.
    fn label(&self) -> &str;
    /// Whether this adapter advertises the capability.
    fn supports(&self, capability: WebCapability) -> bool;
    /// Whether the app and workspace have configured this provider.
    fn is_available(&self, workspace_id: Option<&str>) -> bool;
}

/// A provider that can execute a normalized search request.
pub trait WebSearchProvider: WebProvider {
    /// Search once using this provider's protocol.
    fn search<'a>(
        &'a self,
        request: &'a WebSearchRequest,
    ) -> WebFuture<'a, Result<WebSearchResponse, WebError>>;
}

/// A provider that can fetch or extract a normalized page request.
pub trait WebFetchProvider: WebProvider {
    /// Fetch once using this provider's protocol.
    fn fetch<'a>(
        &'a self,
        request: &'a WebFetchRequest,
    ) -> WebFuture<'a, Result<WebFetchResponse, WebError>>;
}

/// Options scoped to direct page fetching.
#[derive(Clone)]
pub struct DirectOptions {
    /// Timeout in seconds when no request override exists.
    pub timeout_seconds: i64,
    /// Maximum compressed and decoded page body size.
    pub max_bytes: u64,
    /// User agent sent to the page server.
    pub user_agent: String,
}

impl Default for DirectOptions {
    fn default() -> Self {
        Self {
            timeout_seconds: 30,
            max_bytes: 10 * 1024 * 1024,
            user_agent: "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/135.0.0.0 Safari/537.36".to_owned(),
        }
    }
}

/// A configured built-in adapter. Provider API traffic and direct navigation
/// use separate transports so direct-fetch exemptions cannot open provider egress.
pub struct Provider<'a> {
    config: &'a ProviderConfig,
    credentials: &'a dyn CredentialStore,
    egress: &'a dyn Egress,
    direct_egress: &'a dyn Egress,
    targets: &'a PublicTargets,
    policy: &'a WebAccessPolicy,
    direct_options: DirectOptions,
}

impl<'a> Provider<'a> {
    /// Bind an adapter to the app's workspace interfaces. The provider API
    /// transport should use the default public-only policy.
    pub fn new(
        config: &'a ProviderConfig,
        credentials: &'a dyn CredentialStore,
        egress: &'a dyn Egress,
        direct_egress: &'a dyn Egress,
        targets: &'a PublicTargets,
        policy: &'a WebAccessPolicy,
    ) -> Self {
        Self {
            config,
            credentials,
            egress,
            direct_egress,
            targets,
            policy,
            direct_options: DirectOptions::default(),
        }
    }

    /// Apply workspace-specific direct-fetch limits.
    pub fn with_direct_options(mut self, options: DirectOptions) -> Self {
        self.direct_options = options;
        self
    }

    /// Retrieve the required key without putting it into errors.
    fn required_key(&self, workspace_id: Option<&str>) -> Result<String, WebError> {
        let key = self.config.api_key(self.credentials, workspace_id);
        if key.is_empty() {
            Err(WebError::provider(format!(
                "{} API key is not configured.",
                self.config.label
            )))
        } else {
            Ok(key)
        }
    }

    /// Read the configured URL or return the label-specific error.
    fn endpoint(&self, workspace: Option<&str>, setting: &str) -> Result<String, WebError> {
        let endpoint = self
            .config
            .base_url(self.credentials, workspace, setting)
            .filter(|value| !value.is_empty())
            .ok_or_else(|| {
                WebError::provider(format!("{} base URL is not configured.", self.config.label))
            })?;
        let url = crate::safety::page_url(&endpoint)?;
        if url.query().is_some() || url.fragment().is_some() {
            return Err(WebError::provider(
                "Provider endpoint must not contain a query or fragment.",
            ));
        }
        Ok(endpoint)
    }

    /// Create a request to a provider API with a fixed maximum response size.
    fn request(&self, url: String, timeout: Option<i64>) -> HttpRequest {
        HttpRequest::get(url, timeout.unwrap_or(30), 10 * 1024 * 1024)
    }

    /// Send only the credentials permitted for the exact provider origin.
    async fn send(&self, request: HttpRequest) -> Result<HttpResponse, WebError> {
        if let Some(key) = self
            .config
            .options
            .get("api_key")
            .and_then(Value::as_str)
            .map(crate::php_compat::trim)
            .filter(|key| !key.is_empty())
            && request.headers.iter().any(|(name, value)| {
                is_credential_header(name)
                    && (value == key || value.strip_prefix("Bearer ") == Some(key))
            })
        {
            let origin = crate::safety::page_url(&request.url)?.origin();
            let trusted = ["base_url", "remote_url", "search_url", "reader_url"]
                .iter()
                .any(|name| {
                    self.config
                        .options
                        .get(*name)
                        .and_then(Value::as_str)
                        .and_then(|value| net::Url::parse(value).ok())
                        .is_some_and(|url| url.origin() == origin)
                });
            if !trusted {
                return Err(WebError::provider(
                    "Provider endpoint override requires a workspace API key.",
                ));
            }
        }
        let secrets: Vec<_> = request
            .headers
            .iter()
            .filter(|(name, _)| is_credential_header(name))
            .map(|(_, value)| value.strip_prefix("Bearer ").unwrap_or(value).to_owned())
            .filter(|value| !value.is_empty())
            .collect();
        let mut response = self.egress.send(request).await?;
        if !response.successful() && !secrets.is_empty() {
            let mut diagnostic = error_body(&response);
            for secret in secrets {
                diagnostic = diagnostic.replace(&secret, "[redacted]");
            }
            response.body = diagnostic.into_bytes();
        }
        Ok(response)
    }

    /// Receive an object or array and map API errors to recoverable failures.
    async fn json_response(&self, request: HttpRequest) -> Result<Value, WebError> {
        let response = self.send(request).await?;
        self.check_response(&response)?;
        decode_json(&response.body).ok_or_else(|| {
            WebError::provider(format!("{} returned invalid JSON.", self.config.label))
        })
    }

    /// Convert a provider HTTP status into the adapter's error shape.
    fn check_response(&self, response: &HttpResponse) -> Result<(), WebError> {
        if response.successful() {
            return Ok(());
        }
        Err(WebError::provider(format!(
            "{} request failed with HTTP {}: {}",
            self.config.label,
            response.status,
            error_body(response)
        )))
    }
}

impl WebProvider for Provider<'_> {
    fn id(&self) -> &str {
        &self.config.id
    }

    fn label(&self) -> &str {
        &self.config.label
    }

    fn supports(&self, capability: WebCapability) -> bool {
        self.config.capabilities.contains(&capability)
    }

    fn is_available(&self, workspace_id: Option<&str>) -> bool {
        self.config.available(self.credentials, workspace_id)
    }
}

impl WebSearchProvider for Provider<'_> {
    fn search<'a>(
        &'a self,
        request: &'a WebSearchRequest,
    ) -> WebFuture<'a, Result<WebSearchResponse, WebError>> {
        Box::pin(async move { self.search_builtin(request).await })
    }
}

impl WebFetchProvider for Provider<'_> {
    fn fetch<'a>(
        &'a self,
        request: &'a WebFetchRequest,
    ) -> WebFuture<'a, Result<WebFetchResponse, WebError>> {
        Box::pin(async move { self.fetch_builtin(request).await })
    }
}

/// Decode container-shaped JSON, as accepted by PHP's provider base class.
fn decode_json(body: &[u8]) -> Option<Value> {
    serde_json::from_slice::<Value>(body)
        .ok()
        .filter(is_container)
        .map(php_array_shapes)
}

/// PHP converts decoded objects with sequential numeric keys to lists.
fn php_array_shapes(value: Value) -> Value {
    match value {
        Value::Array(values) => Value::Array(values.into_iter().map(php_array_shapes).collect()),
        Value::Object(fields)
            if fields
                .keys()
                .enumerate()
                .all(|(index, key)| *key == index.to_string()) =>
        {
            Value::Array(fields.into_values().map(php_array_shapes).collect())
        }
        Value::Object(fields) => Value::Object(
            fields
                .into_iter()
                .map(|(key, value)| (key, php_array_shapes(value)))
                .collect(),
        ),
        other => other,
    }
}

/// PHP uses arrays for both decoded objects and lists.
fn is_container(value: &Value) -> bool {
    value.is_array() || value.is_object()
}

/// Values from an array, including PHP's associative-array representation.
fn items(value: &Value) -> Box<dyn Iterator<Item = &Value> + '_> {
    match value {
        Value::Array(values) => Box::new(values.iter()),
        Value::Object(values) => Box::new(values.values()),
        _ => Box::new(std::iter::empty()),
    }
}

/// Keep ordered metadata fields, including numeric keys when present.
fn map(value: &Value) -> JsonMap {
    match value {
        Value::Object(map) => map.clone(),
        Value::Array(list) => list
            .iter()
            .enumerate()
            .map(|(i, v)| (i.to_string(), v.clone()))
            .collect(),
        _ => JsonMap::new(),
    }
}

/// Read at most the PHP diagnostic byte limit, repairing cut UTF-8.
fn error_body(response: &HttpResponse) -> String {
    utf8_to_utf8(&response.body[..response.body.len().min(1000)]).into_owned()
}

/// Merge an authorization scheme with a resolved key.
fn bearer(key: &str) -> String {
    format!("Bearer {key}")
}

/// Credential headers used by the built-in adapters.
fn is_credential_header(name: &str) -> bool {
    ["Authorization", "x-api-key", "X-Subscription-Token"]
        .iter()
        .any(|header| name.eq_ignore_ascii_case(header))
}
