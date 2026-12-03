//! Translate the OpenAI-compatible inference surface to the AI crate.

use std::{collections::VecDeque, convert::Infallible, time::Instant};

use axum::{
    body::to_bytes,
    extract::{Extension, Request},
    response::sse::{Event as SseEvent, Sse},
};
use futures_util::{StreamExt, stream};
use laravel::{
    container::Inject,
    http::{Json, Response, StatusCode},
    str::Uuid,
    time::Timestamp,
};
use opencompany_ai::{
    AssistantPart, ChatRequest, ChatStream, Event, Message, ResponseMetadata, StopReason, Usage,
};
use opencompany_authz::{Effect, facts::GatewayOperation};
use serde::{Deserialize, de::DeserializeOwned};
use serde_json::{Value, json};

use crate::{
    domains::{
        integrations::{codex::Codex, encrypter, gateway, providers::AiSettings},
        runtime::providers::ResolvedProvider,
    },
    http::middleware::gateway::{Session, body as error_body, internal, problem},
    models::integrations::gateway as keys,
};

const CHAT: &str = "ai_gateway.chat_completions";
const EMBEDDINGS: &str = "ai_gateway.embeddings";

/// Return only exposed model IDs covered by the bearer scope.
pub(crate) async fn models(Extension(session): Extension<Session>) -> Response {
    let result =
        async {
            let key = capability(session, GatewayOperation::ListModels, None).await?;
            let settings = gateway::settings(&session.scope)
                .await
                .map_err(|_| internal())?;
            let scopes = gateway::scopes(&key);
            let all = scopes.models.iter().any(|id| id == "*");
            let models = settings.enabled_models.into_iter()
            .filter(|id| settings.enabled && (all || scopes.models.contains(id)))
            .map(|id| json!({"id": id, "object": "model", "created": 0, "owned_by": "opencompany"}))
            .collect::<Vec<_>>();
            Ok::<_, Response>(Response::new(Json(
                json!({"object": "list", "data": models}),
            )))
        }
        .await;
    result.unwrap_or_else(|response| response)
}

#[derive(Deserialize)]
struct Chat {
    model: String,
    messages: Vec<ChatMessage>,
    stream: Option<bool>,
    stream_options: Option<StreamOptions>,
    max_tokens: Option<u32>,
    max_completion_tokens: Option<u32>,
    temperature: Option<f64>,
    top_p: Option<f64>,
}

#[derive(Deserialize)]
struct ChatMessage {
    role: String,
    content: Value,
}

#[derive(Deserialize)]
struct StreamOptions {
    include_usage: Option<bool>,
}

/// Execute a text chat turn or stream the normalized deltas as OpenAI SSE.
pub(crate) async fn chat(
    Extension(session): Extension<Session>,
    ai: Inject<AiSettings>,
    codex: Inject<Codex>,
    request: Request,
) -> Response {
    let result = async {
        let input: Chat = decode(request).await?;
        let messages = input.messages.into_iter().map(message).collect::<Result<Vec<_>, _>>()?;
        if messages.is_empty() || input.model.trim().is_empty()
            || input.max_completion_tokens.or(input.max_tokens) == Some(0)
            || input.temperature.is_some_and(|v| !(0.0..=2.0).contains(&v))
            || input.top_p.is_some_and(|v| !(0.0..=1.0).contains(&v))
        {
            return Err(bad_request());
        }
        let provider = resolve(session, &ai, &codex, GatewayOperation::ChatCompletions, &input.model).await?;
        let mut turn = ChatRequest::new(&provider.model, messages);
        turn.options.max_output_tokens = input.max_completion_tokens.or(input.max_tokens);
        turn.options.temperature = input.temperature;
        turn.options.top_p = input.top_p;
        let reply = Reply {
            id: format!("chatcmpl_{}", Uuid::new_v4()),
            model: input.model,
            created: Timestamp::now().as_second(),
        };
        let started = Instant::now();
        if input.stream.unwrap_or(false) {
            let upstream = provider.client.stream(&turn).await.map_err(|_| upstream_problem())?;
            let role = reply.delta(json!({"role": "assistant", "content": ""}), Value::Null);
            let frames = stream::unfold(StreamState {
                upstream, session, provider, reply, started,
                usage: Usage::default(), metadata: ResponseMetadata::default(),
                include_usage: input.stream_options.and_then(|v| v.include_usage).unwrap_or(false),
                pending: VecDeque::from([role]),
                done: false,
            }, StreamState::next);
            return Ok(Response::from_http(axum::response::IntoResponse::into_response(Sse::new(frames))));
        }
        let response = provider.client.generate(&turn).await.map_err(|_| upstream_problem())?;
        gateway::complete(&session.scope, &provider, CHAT, response.usage, &response.metadata, started)
            .await.map_err(|_| internal())?;
        Ok(Response::new(Json(json!({
            "id": reply.id, "object": "chat.completion", "created": reply.created, "model": reply.model,
            "choices": [{"index": 0, "message": {"role": "assistant", "content": response.text()},
                "finish_reason": finish(&response.stop_reason)}],
            "usage": usage_json(response.usage),
        }))))
    }.await;
    result.unwrap_or_else(|response| response)
}

#[derive(Deserialize)]
struct Embed {
    model: String,
    input: EmbedInput,
    dimensions: Option<u32>,
    encoding_format: Option<String>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum EmbedInput {
    Text(String),
    Batch(Vec<String>),
}

/// Embed one or more strings with the workspace-selected provider.
pub(crate) async fn embeddings(
    Extension(session): Extension<Session>,
    ai: Inject<AiSettings>,
    codex: Inject<Codex>,
    request: Request,
) -> Response {
    let result = async {
        let input: Embed = decode(request).await?;
        let texts = match input.input {
            EmbedInput::Text(text) => vec![text],
            EmbedInput::Batch(texts) => texts,
        };
        if texts.is_empty()
            || input.model.trim().is_empty()
            || input.dimensions == Some(0)
            || input
                .encoding_format
                .as_deref()
                .is_some_and(|format| !matches!(format, "float" | "base64"))
        {
            return Err(bad_request());
        }
        let provider = resolve(
            session,
            &ai,
            &codex,
            GatewayOperation::Embeddings,
            &input.model,
        )
        .await?;
        let started = Instant::now();
        let response = provider
            .client
            .embed(&provider.model, &texts, input.dimensions)
            .await
            .map_err(|_| upstream_problem())?;
        let mut usage = response.usage;
        if usage.input == 0 {
            let bytes =
                texts.iter().map(String::len).sum::<usize>() + texts.len().saturating_sub(1);
            usage.input = bytes.div_ceil(4) as u64;
        }
        gateway::complete(
            &session.scope,
            &provider,
            EMBEDDINGS,
            usage,
            &ResponseMetadata::default(),
            started,
        )
        .await
        .map_err(|_| internal())?;
        let base64 = input.encoding_format.as_deref() == Some("base64");
        let data = response
            .vectors
            .into_iter()
            .enumerate()
            .map(|(index, vector)| {
                use base64::{Engine, engine::general_purpose::STANDARD};
                let embedding = if base64 {
                    let bytes = vector
                        .iter()
                        .flat_map(|value| value.to_le_bytes())
                        .collect::<Vec<_>>();
                    json!(STANDARD.encode(bytes))
                } else {
                    json!(vector)
                };
                json!({"object": "embedding", "index": index, "embedding": embedding})
            })
            .collect::<Vec<_>>();
        Ok(Response::new(Json(
            json!({"object": "list", "data": data, "model": input.model,
            "usage": {"prompt_tokens": usage.input, "total_tokens": usage.input}}),
        )))
    }
    .await;
    result.unwrap_or_else(|response| response)
}

async fn capability(
    session: Session,
    operation: GatewayOperation,
    model_id: Option<&str>,
) -> Result<crate::models::integrations::gateway::GatewayKey, Response> {
    let key = keys::load_key(&session.scope, session.key)
        .await
        .map_err(|_| internal())?
        .ok_or_else(|| {
            problem(
                StatusCode::UNAUTHORIZED,
                "invalid_request_error",
                "invalid_api_key",
                "Invalid API key.",
            )
        })?;
    let decision = gateway::decide(&session.scope, &key, operation, model_id)
        .await
        .map_err(|_| internal())?;
    if decision.effect != Effect::Allow {
        return Err(problem(
            StatusCode::FORBIDDEN,
            "permission_error",
            decision.reason_code,
            &decision.reason,
        ));
    }
    Ok(key)
}

/// Always apply the key scopes before resolving credentials or contacting a provider.
async fn resolve(
    session: Session,
    ai: &AiSettings,
    codex: &Codex,
    operation: GatewayOperation,
    model_id: &str,
) -> Result<ResolvedProvider, Response> {
    capability(session, operation, Some(model_id)).await?;
    let settings = gateway::settings(&session.scope)
        .await
        .map_err(|_| internal())?;
    let unavailable = || {
        problem(
            StatusCode::BAD_REQUEST,
            "invalid_request_error",
            "model_not_available",
            "This model is unavailable for the workspace gateway.",
        )
    };
    let selected = settings.resolve(model_id).ok_or_else(unavailable)?;
    let key = encrypter().map_err(|_| internal())?;
    ai.resolver(&key, codex)
        .resolve(&session.scope, Some(selected))
        .await
        .map_err(|_| unavailable())
}

async fn decode<T: DeserializeOwned>(request: Request) -> Result<T, Response> {
    let bytes = to_bytes(request.into_body(), 2 * 1024 * 1024)
        .await
        .map_err(|_| bad_request())?;
    serde_json::from_slice(&bytes).map_err(|_| bad_request())
}

/// Translate the PHP-compatible text portion of an OpenAI message.
fn message(input: ChatMessage) -> Result<Message, Response> {
    let text = match input.content {
        Value::String(text) => text,
        Value::Null => String::new(),
        Value::Array(parts) => parts
            .iter()
            .filter_map(|part| part.as_str().or_else(|| part["text"].as_str()))
            .collect::<Vec<_>>()
            .join("\n"),
        _ => return Err(bad_request()),
    };
    Ok(match input.role.as_str() {
        "system" | "developer" => Message::System { text },
        "assistant" => Message::Assistant {
            content: vec![AssistantPart::Text {
                text,
                signature: None,
            }],
        },
        "user" => Message::user(text),
        _ => return Err(bad_request()),
    })
}

struct Reply {
    id: String,
    model: String,
    created: i64,
}

impl Reply {
    fn delta(&self, delta: Value, finish_reason: Value) -> SseEvent {
        frame(json!({
            "id": self.id, "model": self.model, "object": "chat.completion.chunk", "created": self.created,
            "choices": [{"index": 0, "delta": delta, "finish_reason": finish_reason}],
        }))
    }

    fn usage(&self, usage: Usage) -> SseEvent {
        frame(json!({
            "id": self.id, "model": self.model, "object": "chat.completion.chunk", "created": self.created,
            "choices": [], "usage": usage_json(usage),
        }))
    }
}

/// A lazy stream owns the provider connection until completion or disconnect.
struct StreamState {
    upstream: ChatStream,
    session: Session,
    provider: ResolvedProvider,
    reply: Reply,
    started: Instant,
    usage: Usage,
    metadata: ResponseMetadata,
    include_usage: bool,
    pending: VecDeque<SseEvent>,
    done: bool,
}

impl StreamState {
    /// Deliver only visible text. Finish the stream only once, after the
    /// normalized provider terminal event and its persisted usage.
    async fn next(mut self) -> Option<(Result<SseEvent, Infallible>, Self)> {
        loop {
            if let Some(frame) = self.pending.pop_front() {
                return Some((Ok(frame), self));
            }
            if self.done {
                return None;
            }
            match self.upstream.next().await {
                Some(Ok(Event::TextDelta { delta, .. })) => {
                    let frame = self.reply.delta(json!({"content": delta}), Value::Null);
                    return Some((Ok(frame), self));
                }
                Some(Ok(Event::Usage { usage })) => self.usage = usage,
                Some(Ok(Event::Metadata { metadata })) => self.metadata = metadata,
                Some(Ok(Event::Stop { reason })) => {
                    let result = gateway::complete(
                        &self.session.scope,
                        &self.provider,
                        CHAT,
                        self.usage,
                        &self.metadata,
                        self.started,
                    )
                    .await;
                    if result.is_err() {
                        self.pending.push_back(frame(error_body(
                            "server_error",
                            "server_error",
                            "The gateway request could not be completed.",
                        )));
                    } else {
                        self.pending
                            .push_back(self.reply.delta(json!({}), json!(finish(&reason))));
                        if self.include_usage {
                            self.pending.push_back(self.reply.usage(self.usage));
                        }
                    }
                    self.end();
                }
                Some(Ok(_)) => {}
                None | Some(Err(_)) => {
                    self.pending.push_back(frame(error_body(
                        "server_error",
                        "upstream_error",
                        "The provider did not complete the request.",
                    )));
                    self.end();
                }
            }
        }
    }

    fn end(&mut self) {
        self.pending.push_back(SseEvent::default().data("[DONE]"));
        self.done = true;
    }
}

fn frame(data: Value) -> SseEvent {
    SseEvent::default().data(data.to_string())
}

fn finish(reason: &StopReason) -> &'static str {
    match reason {
        StopReason::MaxTokens => "length",
        StopReason::ToolCalls => "tool_calls",
        StopReason::ContentFilter => "content_filter",
        _ => "stop",
    }
}

fn usage_json(usage: Usage) -> Value {
    json!({"prompt_tokens": usage.input, "completion_tokens": usage.output, "total_tokens": usage.input.saturating_add(usage.output)})
}

fn bad_request() -> Response {
    problem(
        StatusCode::BAD_REQUEST,
        "invalid_request_error",
        "invalid_request",
        "Supply the documented inference request.",
    )
}

fn upstream_problem() -> Response {
    problem(
        StatusCode::BAD_GATEWAY,
        "server_error",
        "upstream_error",
        "The provider did not complete the request.",
    )
}
