//! Wire codecs. Provider IDs never participate in protocol dispatch. Per-endpoint
//! compatibility flags come from the catalog, and the codecs own no HTTP client.

mod anthropic;
mod chat;
mod gemini;
mod ollama;
mod responses;

use crate::*;
use serde_json::{Value, json};
use std::collections::BTreeMap;

pub(crate) struct RequestBody {
    pub path: String,
    pub body: Value,
    pub frames: bool,
}

/// Select the body shape and endpoint without resolving credentials or doing I/O.
pub(crate) fn request(
    provider: &ProviderInfo,
    turn: &ChatRequest,
    stream: bool,
) -> Result<RequestBody, AiError> {
    if turn.model.trim().is_empty() {
        return Err(AiError::InvalidRequest("model must be specified"));
    }
    let result = match provider.api_format {
        ApiFormat::ChatCompletions => (
            "chat/completions".into(),
            chat::request(provider, turn, stream)?,
            stream,
        ),
        // The ChatGPT backend requires SSE even when the caller uses generate().
        ApiFormat::Responses => ("responses".into(), responses::request(turn)?, true),
        ApiFormat::Anthropic => (
            "messages".into(),
            anthropic::request(provider, turn, stream)?,
            stream,
        ),
        ApiFormat::Gemini => {
            let model = gemini::model_id(&turn.model)?;
            let method = if stream {
                "streamGenerateContent?alt=sse"
            } else {
                "generateContent"
            };
            (
                format!("models/{model}:{method}"),
                gemini::request(turn)?,
                stream,
            )
        }
        ApiFormat::Ollama => ("api/chat".into(), ollama::request(turn, stream)?, stream),
        ApiFormat::Cohere => {
            return Err(AiError::InvalidRequest(
                "provider is configured for reranking",
            ));
        }
    };
    Ok(RequestBody {
        path: result.0,
        body: result.1,
        frames: result.2,
    })
}

/// Decode stream updates and validate completion before emitting the final metadata or
/// stop. Full JSON replies use the same codecs and assistant block representation.
pub(crate) struct Decoder {
    format: ApiFormat,
    events: Vec<Event>,
    calls: BTreeMap<usize, PendingCall>,
    reasoning: BTreeMap<usize, ReasoningBlock>,
    response_item_parts: BTreeMap<(usize, usize), usize>,
    /// Responses items addressed by id, for events that omit `output_index`.
    response_items: BTreeMap<String, usize>,
    /// Provider output positions and item IDs may be supplied independently.
    response_positions: BTreeMap<usize, usize>,
    /// Anthropic content block type per index; only `tool_use` accepts argument deltas.
    anthropic_blocks: BTreeMap<usize, String>,
    emitted_response_items: std::collections::BTreeSet<usize>,
    next_index: usize,
    next_item: usize,
    metadata: ResponseMetadata,
    usage: Option<Usage>,
    stop: Option<StopReason>,
    has_tools: bool,
    completed_call_ids: std::collections::BTreeSet<String>,
    terminal: bool,
}

struct PendingCall {
    id: String,
    name: String,
    arguments: String,
    object_arguments: serde_json::Map<String, Value>,
    started: bool,
}

impl Decoder {
    pub(crate) fn new(format: ApiFormat, metadata: ResponseMetadata) -> Self {
        Self {
            format,
            events: Vec::new(),
            calls: BTreeMap::new(),
            reasoning: BTreeMap::new(),
            response_item_parts: BTreeMap::new(),
            response_items: BTreeMap::new(),
            response_positions: BTreeMap::new(),
            anthropic_blocks: BTreeMap::new(),
            emitted_response_items: Default::default(),
            next_index: 0,
            next_item: 0,
            metadata,
            usage: None,
            stop: None,
            has_tools: false,
            completed_call_ids: Default::default(),
            terminal: false,
        }
    }

    /// Decode one wire payload, retaining state only for split or terminal fields.
    pub(crate) fn payload(
        &mut self,
        bytes: &[u8],
        streamed: bool,
        budget: Option<&mut crate::budget::PendingBudget>,
    ) -> Result<Vec<Event>, AiError> {
        let result = self.decode_payload(bytes, streamed);
        // Keep reported usage even if the current record or a later one fails.
        if let Some(budget) = budget {
            budget.actual.usage = self.usage;
            budget.actual.metadata.clone_from(&self.metadata);
        }
        result
    }

    fn decode_payload(&mut self, bytes: &[u8], streamed: bool) -> Result<Vec<Event>, AiError> {
        if bytes.is_empty() {
            return Ok(Vec::new());
        }
        if streamed && bytes == b"[DONE]" {
            if matches!(self.format, ApiFormat::ChatCompletions | ApiFormat::Gemini) {
                self.terminal = true;
            }
            return Ok(Vec::new());
        }
        let value: Value =
            serde_json::from_slice(bytes).map_err(|_| AiError::Protocol("invalid JSON payload"))?;
        if !value.is_object() {
            return Err(AiError::Protocol("expected a JSON object"));
        }
        if value.get("error").is_some_and(|error| !error.is_null()) || value["type"] == "error" {
            return Err(AiError::provider(None, None, &value));
        }
        match self.format {
            ApiFormat::ChatCompletions => self.chat(&value, streamed)?,
            ApiFormat::Responses => self.responses(&value, streamed)?,
            ApiFormat::Anthropic => self.anthropic(&value, streamed)?,
            ApiFormat::Gemini => self.gemini(&value)?,
            ApiFormat::Ollama => self.ollama(&value, streamed)?,
            ApiFormat::Cohere => return Err(AiError::Protocol("unexpected reranking payload")),
        }
        Ok(std::mem::take(&mut self.events))
    }

    pub(crate) fn is_terminal(&self) -> bool {
        self.terminal
    }

    /// A protocol's terminal signal must precede tool authorization. Some compatible
    /// chat servers and Gemini close after finish_reason without a separate sentinel.
    pub(crate) fn finish(mut self) -> Result<Vec<Event>, AiError> {
        let finished_at_eof = matches!(self.format, ApiFormat::ChatCompletions | ApiFormat::Gemini)
            && self.stop.is_some();
        if !self.terminal && !finished_at_eof {
            return Err(AiError::Interrupted);
        }
        let mut stop = self.stop.take().ok_or(AiError::Interrupted)?;
        if self.has_tools && stop == StopReason::Stop {
            stop = StopReason::ToolCalls;
        }
        if stop == StopReason::ToolCalls && !self.has_tools {
            return Err(AiError::Protocol("tool stop without tool calls"));
        }
        for (index, block) in std::mem::take(&mut self.reasoning) {
            self.events.push(Event::ReasoningEnd { index, block });
        }
        if stop == StopReason::ToolCalls || stop == StopReason::Stop {
            for index in self.calls.keys().copied().collect::<Vec<_>>() {
                self.end_call(index)?;
            }
        }
        if let Some(usage) = self.usage {
            self.events.push(Event::Usage { usage });
        }
        if self.metadata != ResponseMetadata::default() {
            self.events.push(Event::Metadata {
                metadata: self.metadata,
            });
        }
        self.events.push(Event::Stop { reason: stop });
        Ok(self.events)
    }

    fn text(&mut self, index: usize, delta: &Value) {
        if let Some(delta) = delta.as_str().filter(|delta| !delta.is_empty()) {
            self.events.push(Event::TextDelta {
                index,
                delta: delta.to_owned(),
            });
        }
    }

    fn reasoning(&mut self, index: usize, delta: &Value) {
        if let Some(delta) = delta.as_str() {
            self.reasoning_text(index, delta);
        }
    }

    fn reasoning_text(&mut self, index: usize, delta: &str) {
        if !delta.is_empty() {
            self.reasoning
                .entry(index)
                .or_default()
                .text
                .push_str(delta);
            self.events.push(Event::ReasoningDelta {
                index,
                delta: delta.to_owned(),
            });
        }
    }

    fn end_reasoning(&mut self, index: usize) {
        if let Some(block) = self.reasoning.remove(&index) {
            self.events.push(Event::ReasoningEnd { index, block });
        }
    }

    /// Tool protocols can split arguments at any character boundary. Start events are
    /// deferred until the IDs/names required by callers are known. JSON is parsed once.
    fn call_delta(&mut self, index: usize, id: &str, name: &str, delta: &str) {
        self.has_tools = true;
        let call = self.calls.entry(index).or_insert_with(|| PendingCall {
            id: String::new(),
            name: String::new(),
            arguments: String::new(),
            object_arguments: Default::default(),
            started: false,
        });
        if !id.is_empty() && call.id.is_empty() {
            call.id.push_str(id);
        }
        if !name.is_empty() && !call.started {
            if matches!(self.format, ApiFormat::Ollama | ApiFormat::Responses) {
                // These formats repeat the complete name when arguments finish.
                call.name.clear();
            }
            call.name.push_str(name);
        }
        call.arguments.push_str(delta);

        if !call.started
            && !call.id.is_empty()
            && !call.name.is_empty()
            && !call.arguments.is_empty()
        {
            call.started = true;
            self.events.push(Event::ToolCallStart {
                index,
                id: call.id.clone(),
                name: call.name.clone(),
            });
            self.events.push(Event::ToolCallDelta {
                index,
                delta: call.arguments.clone(),
            });
        } else if call.started && !delta.is_empty() {
            self.events.push(Event::ToolCallDelta {
                index,
                delta: delta.to_owned(),
            });
        }
    }

    fn end_call(&mut self, index: usize) -> Result<(), AiError> {
        self.end_call_with_signature(index, None)
    }

    fn end_call_with_signature(
        &mut self,
        index: usize,
        signature: Option<String>,
    ) -> Result<(), AiError> {
        let Some(mut pending) = self.calls.remove(&index) else {
            return Ok(());
        };
        if self.format == ApiFormat::Ollama && pending.id.is_empty() {
            pending.id = format!("local-ollama-call:{}", index.saturating_sub(2));
        }
        if pending.id.is_empty() || pending.name.is_empty() {
            return Err(AiError::Protocol("tool call missing id or name"));
        }
        if !self.completed_call_ids.insert(pending.id.clone()) {
            return Err(AiError::Protocol("duplicate tool call ID"));
        }
        let mut arguments = pending.object_arguments;
        if !pending.arguments.is_empty() {
            // Complete JSON fragments override parallel object fields, like Laravel AI.
            let streamed: serde_json::Map<String, Value> = serde_json::from_str(&pending.arguments)
                .map_err(|_| AiError::Protocol("invalid tool arguments"))?;
            arguments.extend(streamed);
        }
        let arguments = Value::Object(arguments);
        if !pending.started {
            self.events.push(Event::ToolCallStart {
                index,
                id: pending.id.clone(),
                name: pending.name.clone(),
            });
            if arguments
                .as_object()
                .is_some_and(|fields| !fields.is_empty())
                || !pending.arguments.is_empty()
            {
                self.events.push(Event::ToolCallDelta {
                    index,
                    delta: arguments.to_string(),
                });
            }
        }
        let call = ToolCall {
            id: pending.id,
            name: pending.name,
            arguments,
            signature,
        };
        self.events.push(Event::ToolCallEnd { index, call });
        Ok(())
    }

    fn complete_call(
        &mut self,
        index: usize,
        id: &str,
        name: &str,
        arguments: &Value,
        signature: Option<String>,
    ) -> Result<(), AiError> {
        let arguments = argument_string(arguments)?;
        self.call_delta(index, id, name, &arguments);
        self.end_call_with_signature(index, signature)
    }

    fn id(&mut self, value: &Value) {
        if let Some(id) = value.as_str().filter(|id| !id.is_empty()) {
            self.metadata.response_id = Some(id.to_owned());
        }
    }

    fn next_part(&mut self) -> usize {
        let index = self.next_index;
        self.next_index += 1;
        index
    }
}

fn argument_string(value: &Value) -> Result<String, AiError> {
    match value {
        Value::String(value) => Ok(value.clone()),
        Value::Object(_) => Ok(value.to_string()),
        Value::Null => Ok(String::new()),
        _ => Err(AiError::Protocol("invalid tool arguments")),
    }
}

fn string(value: &Value) -> &str {
    value.as_str().unwrap_or_default()
}

fn items(value: &Value) -> &[Value] {
    value.as_array().map(Vec::as_slice).unwrap_or_default()
}

fn block_index(value: &Value) -> Result<usize, AiError> {
    value
        .as_u64()
        .and_then(|value| usize::try_from(value).ok())
        .ok_or(AiError::Protocol("missing or invalid block index"))
}

fn tokens(value: &Value) -> u64 {
    value.as_u64().unwrap_or_default()
}

fn reason(value: &Value) -> Option<StopReason> {
    Some(match value.as_str()? {
        "stop" | "end_turn" | "stop_sequence" | "STOP" => StopReason::Stop,
        "tool_calls" | "tool_use" | "function_call" => StopReason::ToolCalls,
        // Anthropic and Z.ai report an output cut by the context window as a stop
        // reason; the reply is truncated exactly like a token limit.
        "length"
        | "max_tokens"
        | "max_output_tokens"
        | "MAX_TOKENS"
        | "model_context_window_exceeded" => StopReason::MaxTokens,
        "content_filter"
        | "refusal"
        | "sensitive"
        | "SAFETY"
        | "RECITATION"
        | "LANGUAGE"
        | "BLOCKLIST"
        | "PROHIBITED_CONTENT"
        | "SPII"
        | "IMAGE_SAFETY"
        | "IMAGE_PROHIBITED_CONTENT"
        | "IMAGE_RECITATION"
        | "ESCALATION"
        | "PUP_LIMITED_DISABLED" => StopReason::ContentFilter,
        "pause_turn" => StopReason::Pause,
        value => StopReason::Unknown(value.into()),
    })
}

fn data_uri(mime_type: &str, data: &str) -> String {
    format!("data:{mime_type};base64,{data}")
}

fn system_text(messages: &[Message]) -> impl Iterator<Item = &str> {
    messages.iter().filter_map(|message| match message {
        Message::System { text } if !text.trim().is_empty() => Some(text.as_str()),
        _ => None,
    })
}

fn function_tool(tool: &ToolDefinition) -> Value {
    json!({"type":"function", "function":{"name":tool.name, "description":tool.description, "parameters":tool.parameters}})
}

/// Embed via the protocol's native batch request. Preserve model resource names for Gemini.
pub(crate) fn embedding_request(
    format: ApiFormat,
    model: &str,
    inputs: &[String],
    dimensions: Option<u32>,
) -> Result<(String, Value), AiError> {
    match format {
        ApiFormat::ChatCompletions | ApiFormat::Ollama => {
            let mut body = json!({"model":model,"input":inputs});
            if let Some(dimensions) = dimensions {
                body["dimensions"] = json!(dimensions);
            }
            let path = if format == ApiFormat::Ollama {
                "api/embed"
            } else {
                "embeddings"
            };
            Ok((path.into(), body))
        }
        ApiFormat::Gemini => {
            let model = gemini::model_id(model)?;
            let requests: Vec<_> = inputs.iter().map(|text| {
                let mut body = json!({"model":format!("models/{model}"),"content":{"parts":[{"text":text}]}});
                if let Some(dimensions) = dimensions { body["outputDimensionality"] = json!(dimensions); }
                body
            }).collect();
            Ok((
                format!("models/{model}:batchEmbedContents"),
                json!({"requests":requests}),
            ))
        }
        _ => Err(AiError::InvalidRequest(
            "provider does not expose embeddings",
        )),
    }
}

/// Normalize the billing report independently of vector validation.
pub(crate) fn embedding_usage(format: ApiFormat, data: &Value) -> Option<Usage> {
    let input = match format {
        ApiFormat::ChatCompletions if data["usage"].is_object() => {
            return Some(chat::chat_usage(&data["usage"]));
        }
        ApiFormat::Gemini => data["usageMetadata"]["promptTokenCount"].as_u64(),
        ApiFormat::Ollama => data["prompt_eval_count"].as_u64(),
        _ => None,
    }?;
    Some(Usage {
        input,
        ..Usage::default()
    })
}

/// Normalize vector order and reject missing, duplicate or invalid results.
pub(crate) fn embeddings(
    format: ApiFormat,
    data: Value,
    count: usize,
    usage: Usage,
) -> Result<EmbeddingResponse, AiError> {
    let vectors: Vec<Vec<f32>> = match format {
        ApiFormat::ChatCompletions => {
            #[derive(serde::Deserialize)]
            struct Row {
                index: usize,
                embedding: Vec<f32>,
            }
            let mut rows: Vec<Row> = crate::client::decode(data["data"].clone())?;
            rows.sort_by_key(|row| row.index);
            if rows
                .iter()
                .enumerate()
                .any(|(index, row)| index != row.index)
            {
                return Err(AiError::Protocol("invalid embedding result index"));
            }
            rows.into_iter().map(|row| row.embedding).collect()
        }
        ApiFormat::Gemini => {
            #[derive(serde::Deserialize)]
            struct Row {
                values: Vec<f32>,
            }
            let rows: Vec<Row> = crate::client::decode(data["embeddings"].clone())?;
            rows.into_iter().map(|row| row.values).collect()
        }
        ApiFormat::Ollama => crate::client::decode(data["embeddings"].clone())?,
        _ => return Err(AiError::Protocol("unexpected embedding payload")),
    };
    if vectors.len() != count
        || vectors
            .iter()
            .any(|vector| vector.is_empty() || vector.iter().any(|value| !value.is_finite()))
    {
        return Err(AiError::Protocol("invalid embedding vector batch"));
    }
    Ok(EmbeddingResponse { vectors, usage })
}
