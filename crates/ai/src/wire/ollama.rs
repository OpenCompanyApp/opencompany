//! Native Ollama chat. NDJSON records can carry whole functions or incremental arguments.

use super::*;

/// Map native chat history and optional Ollama generation settings.
pub(super) fn request(turn: &ChatRequest, stream: bool) -> Result<Value, AiError> {
    let mut messages = Vec::new();
    for message in &turn.messages {
        match message {
            Message::System { text } => messages.push(json!({"role":"system","content":text})),
            Message::User { content } => messages.push(user(content)?),
            Message::Assistant { content } => messages.push(assistant(content)),
            Message::Tool { results } => messages.extend(results.iter().map(|result| {
                json!({
                    "role":"tool","tool_name":result.name,"content":result.text(),
                })
            })),
        }
    }

    let mut body = json!({"model":turn.model,"messages":messages,"stream":stream});
    if !turn.tools.is_empty() {
        body["tools"] = json!(turn.tools.iter().map(function_tool).collect::<Vec<_>>());
    }
    let mut options = json!({});
    if let Some(max) = turn.options.max_output_tokens {
        options["num_predict"] = json!(max);
    }
    if let Some(temperature) = turn.options.temperature {
        options["temperature"] = json!(temperature);
    }
    if let Some(top_p) = turn.options.top_p {
        options["top_p"] = json!(top_p);
    }
    if options != json!({}) {
        body["options"] = options;
    }
    if let Some(thinking) = turn.options.thinking {
        body["think"] = json!(matches!(thinking, Thinking::Enabled { .. }));
    }
    Ok(body)
}

fn user(parts: &[InputPart]) -> Result<Value, AiError> {
    let mut text = Vec::new();
    let mut images = Vec::new();
    for part in parts {
        match part {
            InputPart::Text { text: part } => text.push(part.as_str()),
            InputPart::Image {
                source: MediaSource::Base64(data),
                ..
            } => images.push(data),
            _ => {
                return Err(AiError::InvalidRequest(
                    "Ollama accepts images as inline base64",
                ));
            }
        }
    }
    let mut message = json!({"role":"user","content":text.join("\n")});
    if !images.is_empty() {
        message["images"] = json!(images);
    }
    Ok(message)
}

fn assistant(parts: &[AssistantPart]) -> Value {
    let mut text = String::new();
    let mut thinking = String::new();
    let mut calls = Vec::new();
    for part in parts {
        match part {
            AssistantPart::Text { text: part, .. } => text.push_str(part),
            AssistantPart::Reasoning { block } => thinking.push_str(&block.text),
            AssistantPart::ToolCall { call } => {
                calls.push(json!({"function":{"name":call.name,"arguments":call.arguments}}))
            }
        }
    }
    let mut message = json!({"role":"assistant","content":text});
    if !thinking.is_empty() {
        message["thinking"] = json!(thinking);
    }
    if !calls.is_empty() {
        message["tool_calls"] = json!(calls);
    }
    message
}

impl Decoder {
    /// Accumulate native chat chunks and stop on the explicit done record.
    pub(super) fn ollama(&mut self, value: &Value, streamed: bool) -> Result<(), AiError> {
        let message = &value["message"];
        self.reasoning(0, &message["thinking"]);
        self.text(1, &message["content"]);
        for (position, call) in items(&message["tool_calls"]).iter().enumerate() {
            let function = &call["function"];
            let indexed = streamed && function.get("index").is_some();
            let id = string(&call["id"]);
            let position = if indexed {
                block_index(&function["index"])?
            } else {
                position
            };
            let mut index = position
                .checked_add(2)
                .ok_or(AiError::Protocol("invalid Ollama tool index"))?;
            // Ollama publishes each complete call in its own record without an index,
            // so a new named record starts a separate call, including calls with
            // empty argument maps. Unnamed fragments still extend the pending call.
            while !indexed
                && !string(&function["name"]).is_empty()
                && self.calls.get(&index).is_some_and(|pending| {
                    !pending.name.is_empty() && (id.is_empty() || pending.id != id)
                })
            {
                index = index
                    .checked_add(1)
                    .ok_or(AiError::Protocol("invalid Ollama tool index"))?;
            }
            let arguments = &function["arguments"];
            // Indexed objects merge by field. String chunks accumulate as raw JSON,
            // so their contents cannot be interpreted until the terminal record.
            let delta = if arguments.is_object() {
                String::new()
            } else {
                argument_string(arguments)?
            };
            self.call_delta(index, id, string(&function["name"]), &delta);
            if let Some(fields) = arguments.as_object()
                && let Some(pending) = self.calls.get_mut(&index)
            {
                pending.object_arguments.extend(fields.clone());
            }
        }
        if value["done"] == true {
            self.stop = reason(&value["done_reason"]).or(Some(StopReason::Stop));
            self.usage = Some(Usage {
                input: tokens(&value["prompt_eval_count"]),
                output: tokens(&value["eval_count"]),
                cache_read: tokens(&value["prompt_eval_cached_count"]),
                ..Usage::default()
            });
            self.terminal = true;
        } else if !streamed {
            return Err(AiError::Protocol("missing Ollama done flag"));
        }
        Ok(())
    }
}
