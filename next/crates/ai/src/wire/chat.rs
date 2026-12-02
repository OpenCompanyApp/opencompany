//! OpenAI-compatible Chat Completions, including provider-specific usage and reasoning
//! extensions. The catalog selects request options tolerated by each endpoint.

use super::*;

/// Map conversation history and provider-specific Chat Completions options.
pub(super) fn request(
    provider: &ProviderInfo,
    turn: &ChatRequest,
    stream: bool,
) -> Result<Value, AiError> {
    let mut messages = Vec::new();
    for message in &turn.messages {
        match message {
            Message::System { text } => messages.push(json!({"role":"system","content":text})),
            Message::User { content } => {
                let content = if let [InputPart::Text { text }] = content.as_slice() {
                    json!(text)
                } else {
                    Value::Array(content.iter().map(input_part).collect::<Result<_, _>>()?)
                };
                messages.push(json!({"role":"user","content":content}));
            }
            Message::Assistant { content } => messages.push(assistant(provider, content)),
            Message::Tool { results } => messages.extend(results.iter().map(|result| {
                json!({"role":"tool","tool_call_id": result.call_id,"content":result.text()})
            })),
        }
    }

    let mut body = json!({"model":turn.model,"messages":messages,"stream":stream});
    if stream && provider.chat_options.stream_usage {
        body["stream_options"] = json!({"include_usage":true});
    }
    if !turn.tools.is_empty() {
        body["tools"] = json!(turn.tools.iter().map(function_tool).collect::<Vec<_>>());
    }
    if let Some(max) = turn.options.max_output_tokens {
        let field = if provider.chat_options.max_completion_tokens {
            "max_completion_tokens"
        } else {
            "max_tokens"
        };
        body[field] = json!(max);
    }
    if let Some(temperature) = turn.options.temperature {
        body["temperature"] = json!(temperature);
    }
    if let Some(top_p) = turn.options.top_p {
        body["top_p"] = json!(top_p);
    }
    if let Some(thinking) = turn.options.thinking {
        let enabled = matches!(thinking, Thinking::Enabled { .. });
        match provider.chat_options.thinking_style {
            ChatThinkingStyle::Typed => {
                body["thinking"] = json!({"type":if enabled {"enabled"} else {"disabled"}})
            }
            ChatThinkingStyle::EnableThinking => body["enable_thinking"] = json!(enabled),
            ChatThinkingStyle::None => (),
        }
    }
    Ok(body)
}

fn input_part(part: &InputPart) -> Result<Value, AiError> {
    Ok(match part {
        InputPart::Text { text } => json!({"type":"text","text":text}),
        InputPart::Image { mime_type, source } => {
            let url = match source {
                MediaSource::Base64(data) => data_uri(mime_type, data),
                MediaSource::Url(url) => url.clone(),
                MediaSource::FileId(_) => {
                    return Err(AiError::InvalidRequest(
                        "chat image requires a URL or inline data",
                    ));
                }
            };
            json!({"type":"image_url","image_url":{"url":url}})
        }
        InputPart::File {
            mime_type,
            name,
            source,
        } => {
            let file = match source {
                MediaSource::Base64(data) => {
                    json!({"filename":name, "file_data":data_uri(mime_type,data)})
                }
                MediaSource::FileId(id) => json!({"file_id":id}),
                MediaSource::Url(_) => {
                    return Err(AiError::InvalidRequest(
                        "chat file requires inline data or a file ID",
                    ));
                }
            };
            json!({"type":"file","file":file})
        }
    })
}

fn assistant(provider: &ProviderInfo, content: &[AssistantPart]) -> Value {
    let mut text = String::new();
    let mut reasoning = String::new();
    let mut calls = Vec::new();
    let mut details = Vec::new();
    for part in content {
        match part {
            AssistantPart::Text { text: part, .. } => text.push_str(part),
            AssistantPart::Reasoning { block } => {
                reasoning.push_str(&block.text);
                if let Some(ReasoningReplay::ChatDetails(values)) = &block.replay {
                    details.extend(values.iter().cloned());
                }
            }
            AssistantPart::ToolCall { call } => calls.push(json!({
                "id":call.id,"type":"function",
                "function":{"name":call.name,"arguments":call.arguments.to_string()}
            })),
        }
    }
    let mut message = json!({"role":"assistant","content":text});
    if !calls.is_empty() {
        message["tool_calls"] = json!(calls);
        if provider.chat_options.replay_reasoning_content {
            message["reasoning_content"] = json!(reasoning);
        }
    }
    if provider.chat_options.replay_reasoning_details && !details.is_empty() {
        message["reasoning_details"] = json!(details);
    }
    message
}

impl Decoder {
    /// Normalize one completion candidate and capture late billing and usage records.
    pub(super) fn chat(&mut self, value: &Value, streamed: bool) -> Result<(), AiError> {
        self.id(&value["id"]);
        let usage = if value["usage"].is_object() {
            &value["usage"]
        } else {
            &value["x_groq"]["usage"]
        };
        if usage.is_object() {
            self.usage = Some(chat_usage(usage));
            // xAI reports the exact charge as integer ticks of 1e-10 USD.
            if let Some(ticks) = usage["cost_in_usd_ticks"].as_u64() {
                self.metadata.actual_cost_usd = Some(usd(ticks as f64 / 10_000_000_000.0));
            }
        }
        if let Some(cost) = [&usage["cost"], &usage["total_cost"], &value["cost"]]
            .into_iter()
            .find_map(|value| {
                value
                    .as_f64()
                    .or_else(|| value.as_str()?.parse().ok())
                    .filter(|cost| cost.is_finite() && *cost >= 0.0)
            })
        {
            self.metadata.actual_cost_usd = Some(usd(cost));
        }

        // All requests ask for one completion. Do not mix other candidates into its tool turn.
        if let Some(choice) = items(&value["choices"])
            .iter()
            .find(|choice| tokens(&choice["index"]) == 0)
        {
            // Gateways such as OpenRouter place a provider failure next to the partial
            // content. It is never a completed reply, even when text came before it.
            if choice["error"].is_object() || string(&choice["finish_reason"]) == "error" {
                return Err(AiError::provider(None, None, &choice["error"]));
            }
            // Z.ai ends an abnormal stream with this reason instead of an error body.
            if string(&choice["finish_reason"]) == "network_error" {
                return Err(AiError::Network);
            }
            let message = if streamed {
                &choice["delta"]
            } else {
                &choice["message"]
            };
            let details = items(&message["reasoning_details"]);
            let text = message
                .get("reasoning_content")
                .filter(|value| value.is_string())
                .unwrap_or(&message["reasoning"]);
            if text.as_str().is_some_and(|text| !text.is_empty()) {
                self.reasoning(0, text);
            } else {
                for detail in details {
                    self.reasoning(0, detail.get("text").unwrap_or(&detail["summary"]));
                }
            }
            if !details.is_empty() {
                let block = self.reasoning.entry(0).or_default();
                if let Some(ReasoningReplay::ChatDetails(existing)) = &mut block.replay {
                    for detail in details {
                        merge_detail(existing, detail);
                    }
                } else {
                    block.replay = Some(ReasoningReplay::ChatDetails(details.to_vec()));
                }
            }
            self.content(&message["content"]);
            // A structured refusal is the visible reply when the model declines.
            self.text(1, &message["refusal"]);
            let tool_calls = items(&message["tool_calls"]);
            for (position, call) in tool_calls.iter().enumerate() {
                // Server-side tools (web search, code interpreter, MCP) run at the provider.
                if call
                    .get("type")
                    .and_then(Value::as_str)
                    .is_some_and(|kind| kind != "function")
                {
                    continue;
                }
                // The index is required by the OpenAI schema, but several compatible
                // servers omit it for a single streamed call.
                let index = if streamed {
                    match call.get("index") {
                        Some(index) => block_index(index)?,
                        None if tool_calls.len() == 1 => 0,
                        None => return Err(AiError::Protocol("parallel tool call missing index")),
                    }
                } else {
                    position
                };
                let index = index
                    .checked_add(2)
                    .ok_or(AiError::Protocol("invalid tool index"))?;
                let id = string(&call["id"]);
                if !id.is_empty()
                    && self
                        .calls
                        .get(&index)
                        .is_some_and(|call| !call.id.is_empty() && call.id != id)
                {
                    return Err(AiError::Protocol("conflicting chat tool call IDs"));
                }
                let function = &call["function"];
                let args = argument_string(&function["arguments"])?;
                self.call_delta(index, id, string(&function["name"]), &args);
            }
            if let Some(finish) = reason(&choice["finish_reason"]) {
                self.stop = Some(finish);
            }
        }
        if !streamed {
            self.terminal = true;
        }
        Ok(())
    }

    /// Assistant content is a string, a list of typed chunks (Mistral reasoning
    /// models), or a single typed chunk.
    fn content(&mut self, content: &Value) {
        match content {
            Value::String(_) => self.text(1, content),
            Value::Array(parts) => {
                for part in parts {
                    self.content_part(part);
                }
            }
            part if part.is_object() => self.content_part(part),
            _ => (),
        }
    }

    fn content_part(&mut self, part: &Value) {
        match string(&part["type"]) {
            "thinking" | "reasoning" => match &part["thinking"] {
                Value::Array(thoughts) => {
                    for thought in thoughts {
                        self.reasoning(0, &thought["text"]);
                    }
                }
                Value::String(thought) => self.reasoning_text(0, thought),
                _ => (),
            },
            _ => self.text(1, &part["text"]),
        }
    }
}

/// Round USD to eight decimal places, the ledger's precision.
fn usd(cost: f64) -> f64 {
    if cost >= 1e16 {
        return cost;
    }
    (cost * 100_000_000.0).round() / 100_000_000.0
}

/// OpenRouter may split a reasoning block across chunks. Preserve encrypted values,
/// signatures and indexes as received, joining the stream fields for the same block.
fn merge_detail(existing: &mut Vec<Value>, value: &Value) {
    let same = existing.iter_mut().find(|candidate| {
        value["index"].is_number()
            && candidate["index"] == value["index"]
            && candidate["type"] == value["type"]
    });
    let (Some(same), Some(fields)) = (same, value.as_object()) else {
        existing.push(value.clone());
        return;
    };
    for (key, value) in fields {
        if matches!(key.as_str(), "text" | "summary" | "data" | "signature")
            && same[key].is_string()
            && value.is_string()
        {
            same[key] = json!(format!("{}{}", string(&same[key]), string(value)));
        } else if !value.is_null() {
            same[key] = value.clone();
        }
    }
}

/// Usage is normalized across the compatible family: prompt_tokens stays the full
/// input, cache reads come from OpenAI's details, OpenRouter's legacy top-level field
/// or DeepSeek's hit counter, and cache writes from the details when a provider
/// reports them (OpenRouter, Kimi).
pub(super) fn chat_usage(usage: &Value) -> Usage {
    let details = &usage["prompt_tokens_details"];
    Usage {
        input: tokens(&usage["prompt_tokens"]),
        output: tokens(&usage["completion_tokens"]),
        reasoning: tokens(&usage["completion_tokens_details"]["reasoning_tokens"]),
        cache_read: details["cached_tokens"]
            .as_u64()
            .or_else(|| usage["cached_tokens"].as_u64())
            .unwrap_or_else(|| tokens(&usage["prompt_cache_hit_tokens"])),
        cache_write: tokens(&details["cache_write_tokens"]),
    }
}
