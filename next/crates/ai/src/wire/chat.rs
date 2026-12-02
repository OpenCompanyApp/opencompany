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
        }
        if let Some(cost) = [&usage["cost"], &usage["total_cost"], &value["cost"]]
            .into_iter()
            .find_map(|value| {
                value
                    .as_f64()
                    .or_else(|| value.as_str()?.parse().ok())
                    .filter(|cost| f64::is_finite(*cost))
            })
        {
            self.metadata.actual_cost_usd = Some((cost * 100_000_000.0).round() / 100_000_000.0);
        }

        // All requests ask for one completion. Do not mix other candidates into its tool turn.
        if let Some(choice) = items(&value["choices"])
            .iter()
            .find(|choice| tokens(&choice["index"]) == 0)
        {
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
            self.text(1, &message["content"]);
            for (position, call) in items(&message["tool_calls"]).iter().enumerate() {
                let index = if streamed {
                    block_index(&call["index"])?
                } else {
                    position
                };
                let index = index
                    .checked_add(2)
                    .ok_or(AiError::Protocol("invalid tool index"))?;
                let function = &call["function"];
                let args = argument_string(&function["arguments"])?;
                self.call_delta(index, string(&call["id"]), string(&function["name"]), &args);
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

pub(super) fn chat_usage(usage: &Value) -> Usage {
    let details = &usage["prompt_tokens_details"];
    Usage {
        input: tokens(&usage["prompt_tokens"]),
        output: tokens(&usage["completion_tokens"]),
        reasoning: tokens(&usage["completion_tokens_details"]["reasoning_tokens"]),
        cache_read: details["cached_tokens"]
            .as_u64()
            .unwrap_or_else(|| tokens(&usage["prompt_cache_hit_tokens"])),
        cache_write: tokens(&details["cache_write_tokens"]),
    }
}
