//! HTTP entry points. Authentication is materialized only for the selected provider.
//! The application supplies client policy and credentials, including redirect and SSRF checks.

use crate::budget::PendingBudget;
use crate::framing::Framing;
use crate::{wire, *};
use futures_core::Stream;
use futures_util::StreamExt;
use reqwest::header::{ACCEPT, CONTENT_TYPE, HeaderValue};
use reqwest::{Client, Response, Url};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

/// Credentials scoped to one configured endpoint. This type has no debug representation.
#[derive(Clone)]
pub enum Credentials {
    None,
    ApiKey(String),
    Codex { bearer: String, account_id: String },
}

/// One workspace-resolved provider. Caller owns credential lookup and OAuth token rotation.
#[derive(Clone)]
pub struct Provider {
    info: ProviderInfo,
    credentials: Credentials,
    url: Url,
}

impl Provider {
    /// Combine catalog metadata and caller-supplied credentials with a default or
    /// configured HTTP(S) endpoint. This validates shape, not network access policy.
    pub fn new(
        info: ProviderInfo,
        credentials: Credentials,
        base_url: Option<&str>,
    ) -> Result<Self, AiError> {
        match (&credentials, info.auth) {
            (Credentials::None, AuthMode::None) => {}
            (Credentials::ApiKey(key), AuthMode::ApiKey | AuthMode::None)
                if !key.trim().is_empty() => {}
            (Credentials::Codex { bearer, account_id }, AuthMode::Oauth)
                if !bearer.trim().is_empty() && !account_id.trim().is_empty() => {}
            _ => return Err(AiError::Auth),
        }

        let base_url = base_url
            .or(info.default_url.as_deref())
            .ok_or(AiError::InvalidRequest("provider has no base URL"))?;
        let mut url = Url::parse(base_url)
            .map_err(|_| AiError::InvalidRequest("invalid provider base URL"))?;
        if !matches!(url.scheme(), "http" | "https")
            || url.host().is_none()
            || !url.username().is_empty()
            || url.password().is_some()
            || url.fragment().is_some()
            || url.query().is_some()
        {
            return Err(AiError::InvalidRequest(
                "provider base URL must be an HTTP(S) URL without credentials, query, or fragment",
            ));
        }
        let mut path = url.path().trim_end_matches('/');
        if info.api_format == ApiFormat::Ollama {
            // Existing settings may contain the OpenAI-compatible /v1 base.
            // Native chat and embeddings use /api, including behind a reverse proxy.
            path = path
                .strip_suffix("/v1")
                .or_else(|| path.strip_suffix("/api"))
                .unwrap_or(path);
        }
        url.set_path(&format!("{path}/"));
        Ok(Self {
            info,
            credentials,
            url,
        })
    }

    /// Access catalog metadata for capability checks and cost estimation.
    pub fn info(&self) -> &ProviderInfo {
        &self.info
    }
}

/// Transport durations applied to the entire HTTP response, including streamed bytes.
#[derive(Clone, Copy, Debug)]
pub struct Timeouts {
    pub chat: Duration,
    pub embeddings: Duration,
    pub rerank: Duration,
}

impl Default for Timeouts {
    fn default() -> Self {
        Self {
            chat: Duration::from_secs(300),
            embeddings: Duration::from_secs(30),
            rerank: Duration::from_secs(30),
        }
    }
}

/// A cancellable stream. Dropping it drops the underlying response body.
pub type ChatStream = Pin<Box<dyn Stream<Item = Result<Event, AiError>> + Send>>;

/// Single-turn chat, embedding and reranking client for one configured provider.
#[derive(Clone)]
pub struct ChatClient {
    http: Client,
    provider: Provider,
    timeouts: Timeouts,
    budget: Option<Arc<dyn BudgetHook>>,
}

impl ChatClient {
    /// Use the caller's client. Apply the same outbound URL policy to provider base URLs
    /// as to other configurable egress. Disable redirects on credential-bearing requests,
    /// or enforce an equivalent same-origin redirect policy.
    pub fn new(http: Client, provider: Provider) -> Self {
        Self {
            http,
            provider,
            timeouts: Timeouts::default(),
            budget: None,
        }
    }

    /// Replace the default per-operation deadlines with application configuration.
    pub fn with_timeouts(mut self, timeouts: Timeouts) -> Self {
        self.timeouts = timeouts;
        self
    }

    /// Bind admission and usage settlement to the caller's workspace and run.
    pub fn with_budget_hook(mut self, hook: Arc<dyn BudgetHook>) -> Self {
        self.budget = Some(hook);
        self
    }

    /// Return the configured provider metadata.
    pub fn provider(&self) -> &Provider {
        &self.provider
    }

    /// Run one turn and collect the completed assistant reply. Codex requires SSE on
    /// the wire even when the caller requests a collected response.
    pub async fn generate(&self, turn: &ChatRequest) -> Result<ChatResponse, AiError> {
        let mut stream = self.open_turn(turn, false).await?;
        let mut response = ResponseCollector::default();
        while let Some(event) = stream.next().await {
            response.push(&event?);
        }
        response.complete().ok_or(AiError::Interrupted)
    }

    /// Run one turn with incremental events. Callers may consult catalog streaming
    /// support to choose generate(); this explicit method can probe a known endpoint.
    pub async fn stream(&self, turn: &ChatRequest) -> Result<ChatStream, AiError> {
        self.open_turn(turn, true).await
    }

    /// Negotiate framing and decode the body lazily so cancellation drops it.
    async fn open_turn(&self, turn: &ChatRequest, stream: bool) -> Result<ChatStream, AiError> {
        let info = &self.provider.info;
        let request = wire::request(info, turn, stream)?;
        let format = info.api_format;
        let accept = if request.frames {
            if format == ApiFormat::Ollama {
                "application/x-ndjson"
            } else {
                "text/event-stream"
            }
        } else {
            "application/json"
        };
        let model = info.model(&turn.model);
        let output = if format == ApiFormat::Responses {
            model.max_output_tokens
        } else {
            turn.options
                .max_output_tokens
                .unwrap_or(model.max_output_tokens)
        };
        // Media costs depend on provider-side dimensions or content the transport cannot see.
        let text_only = turn.messages.iter().all(|message| match message {
            Message::User { content } => content
                .iter()
                .all(|part| matches!(part, InputPart::Text { .. })),
            _ => true,
        });
        let mut budget = self.reserve(
            BudgetOperation::Chat,
            &turn.model,
            text_only.then_some((&request.body, output)),
        )?;
        let response = self
            .post(&request.path, &request.body, self.timeouts.chat, accept)
            .await?;
        let header = |name: &str| {
            response
                .headers()
                .get(name)
                .and_then(|value| value.to_str().ok())
                .filter(|id| !id.is_empty())
                .map(str::to_owned)
        };
        let request_id = ["x-request-id", "request-id", "x-goog-request-id"]
            .into_iter()
            .find_map(header);
        // OpenRouter repeats the generation ID used for billing in a header. It is
        // the fallback when stream records carry no id of their own.
        let response_id = header("x-generation-id");
        let content_type = response
            .headers()
            .get(CONTENT_TYPE)
            .and_then(|value| value.to_str().ok())
            .unwrap_or_default();
        // Some Ollama versions use application/json for streamed NDJSON.
        let streamed = content_type.starts_with("text/event-stream")
            || (request.frames
                && (format == ApiFormat::Ollama || !content_type.starts_with("application/json")));

        let metadata = ResponseMetadata {
            request_id,
            response_id,
            actual_cost_usd: None,
        };
        if let Some(budget) = &mut budget {
            budget.actual.metadata = metadata.clone();
        }
        Ok(Box::pin(async_stream::try_stream! {
            let mut budget = budget;
            let mut decoder = wire::Decoder::new(format, metadata);
            if streamed {
                let mut framing = Framing::new(format == ApiFormat::Ollama);
                let mut bytes = response.bytes_stream();
                while !decoder.is_terminal() {
                    let Some(chunk) = bytes.next().await else {
                        if let Some(frame) = framing.finish()? {
                            for event in decoder.payload(&frame, true, budget.as_mut())? { yield event; }
                        }
                        break;
                    };
                    for frame in framing.push(&chunk.map_err(AiError::transport)?)? {
                        for event in decoder.payload(&frame, true, budget.as_mut())? { yield event; }
                        if decoder.is_terminal() { break; }
                    }
                }
            } else {
                let body = response.bytes().await.map_err(AiError::transport)?;
                for event in decoder.payload(&body, false, budget.as_mut())? { yield event; }
            }
            let events = decoder.finish()?;
            if let Some(budget) = budget.take() {
                budget.complete();
            }
            for event in events { yield event; }
        }))
    }

    /// Embed the inputs in order. Dimensions are optional because some compatible
    /// APIs, including fixed-dimension models, do not accept that request field.
    pub async fn embed(
        &self,
        model: &str,
        inputs: &[String],
        dimensions: Option<u32>,
    ) -> Result<EmbeddingResponse, AiError> {
        if inputs.is_empty() {
            return Ok(EmbeddingResponse {
                vectors: Vec::new(),
                usage: Usage::default(),
            });
        }
        let info = &self.provider.info;
        if info.supports_embeddings == Some(false) {
            return Err(AiError::InvalidRequest(
                "provider does not expose embeddings",
            ));
        }
        if model.trim().is_empty() || dimensions == Some(0) {
            return Err(AiError::InvalidRequest(
                "embedding model and positive dimensions required",
            ));
        }
        let (path, body) = wire::embedding_request(info.api_format, model, inputs, dimensions)?;
        let mut budget = self.reserve(BudgetOperation::Embedding, model, Some((&body, 0)))?;
        let response = self
            .post(&path, &body, self.timeouts.embeddings, "application/json")
            .await?;
        let data = response_json(response).await?;
        let usage = wire::embedding_usage(info.api_format, &data);
        if let Some(budget) = &mut budget {
            budget.actual.usage = usage;
        }
        let result = wire::embeddings(
            info.api_format,
            data,
            inputs.len(),
            usage.unwrap_or_default(),
        )?;
        if let Some(budget) = budget {
            budget.complete();
        }
        Ok(result)
    }

    /// Rerank documents using the selected Cohere endpoint and return original indexes.
    pub async fn rerank(
        &self,
        model: &str,
        query: &str,
        documents: &[String],
        limit: Option<usize>,
    ) -> Result<Vec<RankedDocument>, AiError> {
        if self.provider.info.api_format != ApiFormat::Cohere {
            return Err(AiError::InvalidRequest(
                "provider does not expose reranking",
            ));
        }
        if documents.is_empty() {
            return Ok(Vec::new());
        }
        if model.trim().is_empty() || query.trim().is_empty() || limit == Some(0) {
            return Err(AiError::InvalidRequest(
                "reranking requires a model, query and positive limit",
            ));
        }
        let mut body = json!({"model":model,"query":query,"documents":documents});
        if let Some(limit) = limit {
            body["top_n"] = json!(limit);
        }
        let mut budget = self.reserve(BudgetOperation::Rerank, model, None)?;
        let response = self
            .post("rerank", &body, self.timeouts.rerank, "application/json")
            .await?;
        let data = response_json(response).await?;
        if let Some(budget) = &mut budget {
            budget.actual.search_units = data["meta"]["billed_units"]["search_units"].as_u64();
        }
        let results: Vec<RankedDocument> =
            decode(data.get("results").cloned().unwrap_or_default())?;
        let mut seen = std::collections::BTreeSet::new();
        if results
            .iter()
            .any(|result| result.index >= documents.len() || !seen.insert(result.index))
        {
            return Err(AiError::Protocol("invalid reranking result index"));
        }
        if let Some(budget) = budget {
            budget.complete();
        }
        Ok(results)
    }

    /// Estimate text input from encoded bytes and reserve against the requested or
    /// catalog output allowance. This is a heuristic, not a provider token count.
    /// Non-token pricing and multimodal inputs require caller-side estimation.
    fn reserve(
        &self,
        operation: BudgetOperation,
        model: &str,
        token_input: Option<(&Value, u32)>,
    ) -> Result<Option<PendingBudget>, AiError> {
        let Some(hook) = &self.budget else {
            return Ok(None);
        };
        let info = &self.provider.info;
        let pricing = info.model(model).pricing;
        let cost_usd = token_input.and_then(|(body, output)| {
            pricing.as_ref()?.estimate(Usage {
                input: body.to_string().len().div_ceil(4) as u64,
                output: u64::from(output),
                ..Usage::default()
            })
        });
        let estimate = BudgetEstimate {
            operation,
            provider: info.id.clone(),
            model: model.to_owned(),
            cost_usd,
        };
        let reservation = hook
            .before_request(&estimate)
            .map_err(|BudgetDenied| AiError::BudgetDenied)?;
        Ok(Some(PendingBudget::new(reservation, pricing)))
    }

    /// Stream a pull from the configured Ollama server. The application
    /// authorizes the operation before this method starts the download.
    pub async fn pull_ollama_model(&self, model: &str) -> Result<PullStream, AiError> {
        if self.provider.info.api_format != ApiFormat::Ollama {
            return Err(AiError::InvalidRequest("model pull requires Ollama"));
        }
        let response = self
            .post(
                "api/pull",
                &json!({"model": model, "stream": true}),
                Duration::from_secs(600),
                "application/x-ndjson",
            )
            .await?;
        Ok(crate::ollama_pull::progress(response))
    }

    /// Discover model IDs at this provider's existing, authenticated endpoint.
    /// The caller decides which workspace settings to persist and expose.
    pub async fn discover_models(
        &self,
    ) -> Result<std::collections::BTreeMap<String, String>, AiError> {
        let path = match self.provider.info.api_format {
            ApiFormat::Ollama => "api/tags",
            ApiFormat::Cohere => {
                return Err(AiError::InvalidRequest(
                    "provider model discovery is unavailable",
                ));
            }
            _ => "models",
        };
        let request = self.request(
            reqwest::Method::GET,
            path,
            Duration::from_secs(15),
            "application/json",
        )?;
        let mut response = Self::send(request).await?;
        let mut bytes = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(AiError::transport)? {
            if bytes.len().saturating_add(chunk.len()) > 4 * 1024 * 1024 {
                return Err(AiError::Protocol("model catalog is too large"));
            }
            bytes.extend_from_slice(&chunk);
        }
        let value: Value = serde_json::from_slice(&bytes)
            .map_err(|_| AiError::Protocol("invalid model catalog"))?;
        let rows = value
            .get("data")
            .or_else(|| value.get("models"))
            .and_then(Value::as_array)
            .ok_or(AiError::Protocol("missing model list"))?;
        let models = rows
            .iter()
            .filter_map(|row| {
                let id = row.as_str().or_else(|| {
                    ["id", "model", "name", "slug"]
                        .into_iter()
                        .find_map(|key| row[key].as_str())
                })?;
                if self.provider.info.api_format == ApiFormat::Gemini
                    && !row["supportedGenerationMethods"]
                        .as_array()
                        .is_some_and(|methods| {
                            methods.iter().any(|method| method == "generateContent")
                        })
                {
                    return None;
                }
                let id = id.strip_prefix("models/").unwrap_or(id);
                if id.is_empty() || id.len() > 255 || id.chars().any(char::is_control) {
                    return None;
                }
                let label = row["display_name"]
                    .as_str()
                    .or_else(|| row["displayName"].as_str())
                    .map(str::to_owned)
                    .or_else(|| {
                        self.provider
                            .info
                            .models
                            .get(id)
                            .map(|model| model.label.clone())
                    })
                    .filter(|label| !label.is_empty())
                    .unwrap_or_else(|| id.to_owned());
                Some((id.into(), label))
            })
            .collect();
        Ok(models)
    }

    /// Apply credentials only to the selected endpoint and classify HTTP errors before decoding.
    async fn post(
        &self,
        path: &str,
        body: &Value,
        deadline: Duration,
        accept: &str,
    ) -> Result<Response, AiError> {
        let request = self
            .request(reqwest::Method::POST, path, deadline, accept)?
            .json(body);
        Self::send(request).await
    }

    /// Build a request bound to this provider and credential.
    fn request(
        &self,
        method: reqwest::Method,
        path: &str,
        deadline: Duration,
        accept: &str,
    ) -> Result<reqwest::RequestBuilder, AiError> {
        let url = self
            .provider
            .url
            .join(path)
            .map_err(|_| AiError::InvalidRequest("invalid provider endpoint"))?;
        let mut request = self
            .http
            .request(method, url)
            .timeout(deadline)
            .header(ACCEPT, accept);
        let format = self.provider.info.api_format;
        if format == ApiFormat::Anthropic {
            request = request.header("anthropic-version", "2023-06-01");
        }
        request = match (&self.provider.credentials, format) {
            (Credentials::None, _) => request,
            (Credentials::ApiKey(key), ApiFormat::Anthropic) => {
                request.header("x-api-key", sensitive(key)?)
            }
            (Credentials::ApiKey(key), ApiFormat::Gemini) => {
                request.header("x-goog-api-key", sensitive(key)?)
            }
            (Credentials::ApiKey(key), _) => request.bearer_auth(key),
            (Credentials::Codex { bearer, account_id }, _) => request
                .bearer_auth(bearer)
                .header("chatgpt-account-id", sensitive(account_id)?)
                .header("originator", "opencompany")
                .header("user-agent", "opencompany"),
        };

        Ok(request)
    }

    /// Keep HTTP status authoritative when reading a bounded error envelope.
    async fn send(request: reqwest::RequestBuilder) -> Result<Response, AiError> {
        let mut response = request.send().await.map_err(AiError::transport)?;
        let status = response.status();
        if status.is_success() {
            return Ok(response);
        }
        // Keep HTTP status authoritative even when reading the error body itself fails.
        let headers = response.headers().clone();
        let mut bytes = Vec::new();
        while let Ok(Some(chunk)) = response.chunk().await {
            if bytes.len() + chunk.len() > 64 * 1024 {
                break;
            }
            bytes.extend_from_slice(&chunk);
        }
        let payload = serde_json::from_slice(&bytes).unwrap_or_default();
        Err(AiError::provider(Some(status), Some(&headers), &payload))
    }
}

fn sensitive(value: &str) -> Result<HeaderValue, AiError> {
    let mut value = HeaderValue::from_str(value).map_err(|_| AiError::Auth)?;
    value.set_sensitive(true);
    Ok(value)
}

async fn response_json(response: Response) -> Result<Value, AiError> {
    let data: Value = response.json().await.map_err(AiError::transport)?;
    if data.get("error").is_some_and(|error| !error.is_null()) {
        Err(AiError::provider(None, None, &data))
    } else {
        Ok(data)
    }
}

pub(crate) fn decode<T: DeserializeOwned>(data: Value) -> Result<T, AiError> {
    serde_json::from_value(data)
        .map_err(|_| AiError::Protocol("response did not match expected shape"))
}
