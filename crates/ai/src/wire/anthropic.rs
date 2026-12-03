//! Anthropic Messages with explicit cache breakpoints and ordered thinking-block replay.

use super::*;

/// Build Messages content and place cache markers on reusable prefixes.
pub(super) fn request(
    provider: &ProviderInfo,
    turn: &ChatRequest,
    stream: bool,
) -> Result<Value, AiError> {
    let model = provider.model(&turn.model);
    let cache = if model.supports_prompt_cache {
        provider.cache_options.cache_control.as_ref()
    } else {
        None
    };
    let mut system: Vec<_> = system_text(&turn.messages)
        .map(|text| json!({"type":"text","text":text}))
        .collect();
    if let Some(control) = cache {
        let prefix = turn.options.cache.system_prefix.unwrap_or(system.len());
        breakpoint(&mut system, prefix, control)?;
    }

    let mut tools: Vec<_> = turn
        .tools
        .iter()
        .map(|tool| {
            json!({
                "name":tool.name,"description":tool.description,"input_schema":tool.parameters,
            })
        })
        .collect();
    if let Some(control) = cache.filter(|_| turn.options.cache.tools) {
        let length = tools.len();
        breakpoint(&mut tools, length, control)?;
    }

    let mut messages: Vec<(&str, Vec<Value>)> = Vec::new();
    let mut consumed = 0;
    let mut stable_blocks = 0;
    let prefix = turn.options.cache.conversation_prefix;
    for message in &turn.messages {
        let (role, mut blocks): (&str, Vec<Value>) = match message {
            Message::System { .. } => continue,
            Message::User { content } => ("user", content.iter().map(input_part).collect()),
            Message::Assistant { content } => ("assistant", content.iter().filter_map(assistant_part).collect()),
            Message::Tool { results } => ("user", results.iter().map(|result| json!({
                "type":"tool_result","tool_use_id":result.call_id,"content":result.text(),"is_error":result.is_error,
            })).collect()),
        };
        consumed += 1;
        if consumed <= prefix {
            stable_blocks += blocks.len();
        }
        // Tool results and additional user input may share a turn. Invariant: tool
        // results remain at the start of the user turn after their assistant calls.
        if let Some((previous_role, previous_blocks)) = messages.last_mut()
            && *previous_role == role
        {
            previous_blocks.append(&mut blocks);
        } else {
            messages.push((role, blocks));
        }
    }

    if let Some(control) = cache {
        if prefix > consumed {
            return Err(AiError::InvalidRequest(
                "cache prefix exceeds available messages",
            ));
        }
        // Count before coalescing so a stable tool result remains cacheable when
        // volatile text shares its wire message. Thinking blocks cannot be tagged.
        if let Some(block) = messages
            .iter_mut()
            .flat_map(|(_, content)| content)
            .take(stable_blocks)
            .filter(|block| !matches!(string(&block["type"]), "thinking" | "redacted_thinking"))
            .last()
        {
            block["cache_control"] = control.clone();
        }
    }
    let messages: Vec<_> = messages
        .into_iter()
        .map(|(role, content)| json!({"role":role,"content":content}))
        .collect();
    let mut body = json!({"model":turn.model,"messages":messages,"stream":stream,
        "max_tokens":turn.options.max_output_tokens.unwrap_or(model.max_output_tokens)});
    if !system.is_empty() {
        body["system"] = json!(system);
    }
    if !tools.is_empty() {
        body["tools"] = json!(tools);
    }
    if let Some(value) = turn.options.temperature {
        body["temperature"] = json!(value);
    }
    if let Some(value) = turn.options.top_p {
        body["top_p"] = json!(value);
    }
    if let Some(thinking) = turn.options.thinking {
        body["thinking"] = match thinking {
            Thinking::Enabled {
                budget_tokens: Some(budget),
            } => json!({"type":"enabled","budget_tokens":budget}),
            Thinking::Enabled {
                budget_tokens: None,
            } => json!({"type":"adaptive"}),
            Thinking::Disabled => json!({"type":"disabled"}),
        };
    }
    Ok(body)
}

fn breakpoint(blocks: &mut [Value], prefix: usize, control: &Value) -> Result<(), AiError> {
    let Some(index) = prefix.checked_sub(1) else {
        return Ok(());
    };
    let block = blocks.get_mut(index).ok_or(AiError::InvalidRequest(
        "cache prefix exceeds available blocks",
    ))?;
    block["cache_control"] = control.clone();
    Ok(())
}

fn input_part(part: &InputPart) -> Value {
    let (kind, mime_type, source) = match part {
        InputPart::Text { text } => return json!({"type":"text","text":text}),
        InputPart::Image { mime_type, source } => ("image", mime_type, source),
        InputPart::File {
            mime_type, source, ..
        } => ("document", mime_type, source),
    };
    let source = match source {
        MediaSource::Base64(data) => json!({"type":"base64","media_type":mime_type,"data":data}),
        MediaSource::Url(url) => json!({"type":"url","url":url}),
        MediaSource::FileId(id) => json!({"type":"file","file_id":id}),
    };
    json!({"type":kind,"source":source})
}

fn assistant_part(part: &AssistantPart) -> Option<Value> {
    Some(match part {
        AssistantPart::Text { text, .. } => json!({"type":"text","text":text}),
        AssistantPart::ToolCall { call } => {
            json!({"type":"tool_use","id":call.id,"name":call.name,"input":call.arguments})
        }
        AssistantPart::Reasoning { block } => match block.replay.as_ref()? {
            ReasoningReplay::AnthropicSignature(signature) => {
                json!({"type":"thinking","thinking":block.text,"signature":signature})
            }
            ReasoningReplay::AnthropicRedacted(data) => {
                json!({"type":"redacted_thinking","data":data})
            }
            _ => return None,
        },
    })
}

impl Decoder {
    /// Merge Messages deltas while preserving content indexes, usage, and signatures.
    pub(super) fn anthropic(&mut self, value: &Value, streamed: bool) -> Result<(), AiError> {
        if !streamed {
            self.id(&value["id"]);
            self.anthropic_usage(&value["usage"]);
            for (index, block) in items(&value["content"]).iter().enumerate() {
                self.anthropic_block(index, block, false)?;
            }
            self.stop = reason(&value["stop_reason"]);
            self.terminal = true;
            return Ok(());
        }
        match string(&value["type"]) {
            "message_start" => {
                self.id(&value["message"]["id"]);
                self.anthropic_usage(&value["message"]["usage"]);
            }
            "content_block_start" => {
                let index = block_index(&value["index"])?;
                // Remember the block type so later argument deltas can tell client
                // tool_use blocks from server tools.
                self.anthropic_blocks
                    .insert(index, string(&value["content_block"]["type"]).to_owned());
                self.anthropic_block(index, &value["content_block"], true)?;
            }
            "content_block_delta" => {
                let index = block_index(&value["index"])?;
                let delta = &value["delta"];
                match string(&delta["type"]) {
                    "text_delta" => self.text(index, &delta["text"]),
                    "thinking_delta" => self.reasoning(index, &delta["thinking"]),
                    "signature_delta" => {
                        let block = self.reasoning.entry(index).or_default();
                        let replay = block.replay.get_or_insert_with(|| {
                            ReasoningReplay::AnthropicSignature(String::new())
                        });
                        if let ReasoningReplay::AnthropicSignature(signature) = replay {
                            signature.push_str(string(&delta["signature"]));
                        }
                    }
                    // Only client tool_use blocks produce calls. Server tools
                    // (web search) stream their own input fragments the same way.
                    "input_json_delta"
                        if self
                            .anthropic_blocks
                            .get(&index)
                            .is_none_or(|kind| kind == "tool_use") =>
                    {
                        self.call_delta(index, "", "", string(&delta["partial_json"]))
                    }
                    _ => (),
                }
            }
            "content_block_stop" => {
                let index = block_index(&value["index"])?;
                self.end_reasoning(index);
                // Keep tool calls pending until the stop reason is known. A provider can
                // run out of output tokens halfway through an argument object.
            }
            "message_delta" => {
                if let Some(stop) = reason(&value["delta"]["stop_reason"]) {
                    self.stop = Some(stop);
                }
                self.anthropic_usage(&value["usage"]);
            }
            "message_stop" => self.terminal = true,
            _ => (),
        }
        Ok(())
    }

    fn anthropic_block(
        &mut self,
        index: usize,
        block: &Value,
        streamed: bool,
    ) -> Result<(), AiError> {
        match string(&block["type"]) {
            "text" => self.text(index, &block["text"]),
            "thinking" => {
                self.reasoning(index, &block["thinking"]);
                if let Some(signature) = block["signature"].as_str().filter(|s| !s.is_empty()) {
                    self.reasoning.entry(index).or_default().replay =
                        Some(ReasoningReplay::AnthropicSignature(signature.into()));
                }
                if !streamed {
                    self.end_reasoning(index);
                }
            }
            "redacted_thinking" => {
                let data = block["data"]
                    .as_str()
                    .ok_or(AiError::Protocol("missing redacted thinking data"))?;
                self.reasoning.entry(index).or_default().replay =
                    Some(ReasoningReplay::AnthropicRedacted(data.into()));
                if !streamed {
                    self.end_reasoning(index);
                }
            }
            "tool_use" => {
                let input = &block["input"];
                let args = if streamed && input.as_object().is_some_and(serde_json::Map::is_empty) {
                    String::new()
                } else {
                    argument_string(input)?
                };
                self.call_delta(index, string(&block["id"]), string(&block["name"]), &args);
            }
            _ => (),
        }
        Ok(())
    }

    fn anthropic_usage(&mut self, value: &Value) {
        if !value.is_object() {
            return;
        }
        let usage = self.usage.get_or_insert_with(Usage::default);
        // Anthropic reports uncached input separately. message_delta is a cumulative patch.
        let uncached = usage
            .input
            .saturating_sub(usage.cache_read)
            .saturating_sub(usage.cache_write);
        usage.cache_read = value["cache_read_input_tokens"]
            .as_u64()
            .unwrap_or(usage.cache_read);
        usage.cache_write = value["cache_creation_input_tokens"]
            .as_u64()
            .unwrap_or(usage.cache_write);
        usage.input = value["input_tokens"]
            .as_u64()
            .unwrap_or(uncached)
            .saturating_add(usage.cache_read)
            .saturating_add(usage.cache_write);
        usage.output = value["output_tokens"].as_u64().unwrap_or(usage.output);
    }
}
