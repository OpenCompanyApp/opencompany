//! Provider-neutral request, response and streaming contracts.

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// One model turn. System blocks may be separated from conversational messages on the wire.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ChatRequest {
    pub model: String,
    pub messages: Vec<Message>,
    pub tools: Vec<ToolDefinition>,
    pub options: ChatOptions,
}

impl ChatRequest {
    /// Build a text or multimodal turn with default generation options and no tools.
    pub fn new(model: impl Into<String>, messages: Vec<Message>) -> Self {
        Self {
            model: model.into(),
            messages,
            ..Self::default()
        }
    }
}

/// Portable sampling options and explicit controls for provider reasoning and cache breakpoints.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ChatOptions {
    pub max_output_tokens: Option<u32>,
    pub temperature: Option<f64>,
    pub top_p: Option<f64>,
    pub thinking: Option<Thinking>,
    pub cache: CachePolicy,
}

/// Provider reasoning request. A budget is applied by formats that accept one.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Thinking {
    Enabled { budget_tokens: Option<u32> },
    Disabled,
}

/// Anthropic cache breakpoints independently target the tool list, the stable system block
/// prefix, and the stable conversation message prefix. Indexes are lengths, with zero
/// meaning no breakpoint. Default caches tools and all system blocks when supported.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CachePolicy {
    pub tools: bool,
    pub system_prefix: Option<usize>,
    pub conversation_prefix: usize,
}

impl Default for CachePolicy {
    fn default() -> Self {
        Self {
            tools: true,
            system_prefix: None,
            conversation_prefix: 0,
        }
    }
}

/// Ordered input history. Keep returned assistant blocks together and in the original order
/// when posting tool outputs so signed reasoning remains valid.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "role", rename_all = "snake_case")]
pub enum Message {
    System { text: String },
    User { content: Vec<InputPart> },
    Assistant { content: Vec<AssistantPart> },
    Tool { results: Vec<ToolResult> },
}

impl Message {
    /// Construct a plain user message.
    pub fn user(text: impl Into<String>) -> Self {
        Self::User {
            content: vec![InputPart::Text { text: text.into() }],
        }
    }
}

/// User content. Unsupported attachment kinds fail before transmission.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum InputPart {
    Text {
        text: String,
    },
    Image {
        mime_type: String,
        source: MediaSource,
    },
    File {
        mime_type: String,
        name: String,
        source: MediaSource,
    },
}

/// An inline attachment or provider-accessible reference. The transport never fetches references.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", content = "value", rename_all = "snake_case")]
pub enum MediaSource {
    Base64(String),
    Url(String),
    FileId(String),
}

/// Model-visible metadata. Tool authorization and schema validation of returned calls belong to the caller.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ToolDefinition {
    pub name: String,
    pub description: String,
    pub parameters: Value,
}

/// Correlated tool invocation. Arguments are decoded to a JSON object at the end of the call.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ToolCall {
    pub id: String,
    pub name: String,
    pub arguments: Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signature: Option<String>,
}

/// Application-supplied result. Include the call's name for Gemini and native Ollama.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ToolResult {
    pub call_id: String,
    pub name: String,
    pub output: Value,
    pub is_error: bool,
}

impl ToolResult {
    pub(crate) fn text(&self) -> String {
        match &self.output {
            Value::String(text) => text.clone(),
            other => other.to_string(),
        }
    }
}

/// Assistant history with opaque replay metadata preserved at the original block position.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum AssistantPart {
    Text {
        text: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        signature: Option<String>,
    },
    Reasoning {
        block: ReasoningBlock,
    },
    ToolCall {
        call: ToolCall,
    },
}

/// Displayable reasoning plus any provider-specific data required for replay.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ReasoningBlock {
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub replay: Option<ReasoningReplay>,
}

/// Opaque reasoning metadata. Persist alongside the assistant text and tool calls.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", content = "data", rename_all = "snake_case")]
pub enum ReasoningReplay {
    AnthropicSignature(String),
    AnthropicRedacted(String),
    GeminiSignature(String),
    ResponsesItem(Value),
    ChatDetails(Vec<Value>),
}

/// Terminal reason for a successfully decoded provider reply.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StopReason {
    Stop,
    ToolCalls,
    MaxTokens,
    ContentFilter,
    Pause,
    Unknown(String),
}

/// Request-wide totals. Input includes cache reads/writes; output includes reasoning when
/// the provider bills it as output. The cache and reasoning fields are subsets.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Usage {
    pub input: u64,
    pub output: u64,
    pub reasoning: u64,
    pub cache_read: u64,
    pub cache_write: u64,
}

/// Provider request and response identifiers and any reported actual cost.
/// The response ID is the generation ID used by OpenRouter reconciliation.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ResponseMetadata {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub response_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub actual_cost_usd: Option<f64>,
}

/// Complete assistant turn. `content` can be appended to history as `Message::Assistant`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ChatResponse {
    pub content: Vec<AssistantPart>,
    pub usage: Usage,
    pub stop_reason: StopReason,
    pub metadata: ResponseMetadata,
}

impl ChatResponse {
    /// Concatenate the visible text blocks in order, excluding reasoning.
    pub fn text(&self) -> String {
        self.content
            .iter()
            .filter_map(|part| match part {
                AssistantPart::Text { text, .. } => Some(text.as_str()),
                _ => None,
            })
            .collect()
    }
}

/// Ordered events for a single reply. Indexes identify assistant blocks across events.
/// Transport and provider errors are the `Err(AiError)` arm of the stream. Only a
/// terminal `Stop` authorizes consumers to use the completed reply for a new turn.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Event {
    TextDelta {
        index: usize,
        delta: String,
    },
    TextSignature {
        index: usize,
        signature: String,
    },
    ReasoningDelta {
        index: usize,
        delta: String,
    },
    ReasoningEnd {
        index: usize,
        block: ReasoningBlock,
    },
    ToolCallStart {
        index: usize,
        id: String,
        name: String,
    },
    ToolCallDelta {
        index: usize,
        delta: String,
    },
    ToolCallEnd {
        index: usize,
        call: ToolCall,
    },
    Usage {
        usage: Usage,
    },
    Metadata {
        metadata: ResponseMetadata,
    },
    Stop {
        reason: StopReason,
    },
}

/// Embedding vectors in input order and any available usage.
#[derive(Clone, Debug, PartialEq)]
pub struct EmbeddingResponse {
    pub vectors: Vec<Vec<f32>>,
    pub usage: Usage,
}

/// A Cohere reranking result referencing the caller's original documents.
#[derive(Clone, Copy, Debug, PartialEq, Deserialize)]
pub struct RankedDocument {
    pub index: usize,
    #[serde(rename = "relevance_score")]
    pub score: f64,
}

/// Collect display and replay blocks from the normalized stream. The accumulator exposes a
/// response only after the terminal event, so partial tools cannot leak into a later turn.
#[derive(Default)]
pub struct ResponseCollector {
    content: std::collections::BTreeMap<usize, AssistantPart>,
    usage: Usage,
    metadata: ResponseMetadata,
    stop: Option<StopReason>,
}

impl ResponseCollector {
    /// Apply a single event. Feed events in stream order.
    pub fn push(&mut self, event: &Event) {
        match event {
            Event::TextDelta { index, delta } => {
                if let AssistantPart::Text { text, .. } =
                    self.content
                        .entry(*index)
                        .or_insert_with(|| AssistantPart::Text {
                            text: String::new(),
                            signature: None,
                        })
                {
                    text.push_str(delta);
                }
            }
            Event::TextSignature {
                index,
                signature: value,
            } => {
                if let AssistantPart::Text { signature, .. } = self
                    .content
                    .entry(*index)
                    .or_insert_with(|| AssistantPart::Text {
                        text: String::new(),
                        signature: None,
                    })
                {
                    *signature = Some(value.clone());
                }
            }
            Event::ReasoningEnd { index, block } => {
                self.content.insert(
                    *index,
                    AssistantPart::Reasoning {
                        block: block.clone(),
                    },
                );
            }
            Event::ToolCallEnd { index, call } => {
                self.content
                    .insert(*index, AssistantPart::ToolCall { call: call.clone() });
            }
            Event::Usage { usage } => self.usage = *usage,
            Event::Metadata { metadata } => self.metadata = metadata.clone(),
            Event::Stop { reason } => self.stop = Some(reason.clone()),
            Event::ReasoningDelta { .. }
            | Event::ToolCallStart { .. }
            | Event::ToolCallDelta { .. } => (),
        }
    }

    /// Return the completed reply if a stop event has been observed.
    pub fn complete(self) -> Option<ChatResponse> {
        Some(ChatResponse {
            content: self.content.into_values().collect(),
            usage: self.usage,
            metadata: self.metadata,
            stop_reason: self.stop?,
        })
    }
}
