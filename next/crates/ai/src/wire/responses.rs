//! OpenAI Responses on the ChatGPT backend. Requests are stateless and retain the
//! completed reasoning item, with encrypted content, for subsequent tool turns.

use super::*;

/// Encode the stateless, streaming ChatGPT backend request.
pub(super) fn request(turn: &ChatRequest) -> Result<Value, AiError> {
    let instructions = system_text(&turn.messages).collect::<Vec<_>>().join("\n\n");
    let mut input = Vec::new();
    for message in &turn.messages {
        match message {
            Message::System { .. } => (),
            Message::User { content } => input.push(json!({
                "role":"user","content":content.iter().map(input_part).collect::<Result<Vec<_>, _>>()?,
            })),
            Message::Assistant { content } => {
                let mut text = Vec::new();
                for part in content {
                    if let AssistantPart::Text { text: part, .. } = part {
                        text.push(json!({"type":"output_text","text":part}));
                        continue;
                    }
                    assistant_text(&mut input, &mut text);
                    match part {
                        AssistantPart::Reasoning { block } => {
                            if let Some(ReasoningReplay::ResponsesItem(item)) = &block.replay {
                                input.push(item.clone());
                            }
                        }
                        AssistantPart::ToolCall { call } => input.push(json!({
                            "type":"function_call","call_id":call.id,"name":call.name,"arguments":call.arguments.to_string(),
                        })),
                        AssistantPart::Text { .. } => (),
                    }
                }
                assistant_text(&mut input, &mut text);
            }
            Message::Tool { results } => input.extend(results.iter().map(|result| json!({
                "type":"function_call_output","call_id":result.call_id,"output":result.text(),
            }))),
        }
    }

    let mut body = json!({
        "model":turn.model, "input":input,"stream":true,"store":false,
        "instructions":if instructions.is_empty() {"You are a helpful assistant."} else {instructions.as_str()},
        "include":["reasoning.encrypted_content"],
    });
    if !turn.tools.is_empty() {
        body["tools"] = json!(turn.tools.iter().map(|tool| json!({
            "type":"function","name":tool.name,"description":tool.description,"parameters":tool.parameters,
            "strict":false,
        })).collect::<Vec<_>>());
    }
    // ChatGPT's backend rejects several otherwise valid /v1/responses controls,
    // such as max_output_tokens and temperature. Match the subscription request.
    Ok(body)
}

fn assistant_text(input: &mut Vec<Value>, text: &mut Vec<Value>) {
    if !text.is_empty() {
        input.push(json!({"role":"assistant","content":std::mem::take(text)}));
    }
}

fn input_part(part: &InputPart) -> Result<Value, AiError> {
    Ok(match part {
        InputPart::Text { text } => json!({"type":"input_text","text":text}),
        InputPart::Image { mime_type, source } => match source {
            MediaSource::Base64(data) => {
                json!({"type":"input_image","image_url":data_uri(mime_type,data),"detail":"auto"})
            }
            MediaSource::Url(url) => json!({"type":"input_image","image_url":url,"detail":"auto"}),
            MediaSource::FileId(id) => json!({"type":"input_image","file_id":id,"detail":"auto"}),
        },
        InputPart::File {
            mime_type,
            name,
            source,
        } => match source {
            MediaSource::Base64(data) => {
                json!({"type":"input_file","filename":name,"file_data":data_uri(mime_type,data)})
            }
            MediaSource::Url(url) => json!({"type":"input_file","file_url":url}),
            MediaSource::FileId(id) => json!({"type":"input_file","file_id":id}),
        },
    })
}

impl Decoder {
    /// Decode Responses events and merge complete items into the incremental stream.
    pub(super) fn responses(&mut self, value: &Value, streamed: bool) -> Result<(), AiError> {
        if !streamed {
            return self.response_complete(value);
        }

        match string(&value["type"]) {
            "response.created" | "response.in_progress" => self.id(&value["response"]["id"]),
            "response.output_text.delta" | "response.refusal.delta" => {
                let item = self.response_item_index(value)?;
                let part = value
                    .get("content_index")
                    .map(block_index)
                    .transpose()?
                    .unwrap_or(0);
                let index = self.response_part(item, part).0;
                self.text(index, &value["delta"]);
            }
            "response.reasoning_summary_text.delta" | "response.reasoning_text.delta" => {
                let item = self.response_item_index(value)?;
                let index = self.response_part(item, 0).0;
                self.reasoning(index, &value["delta"]);
            }
            "response.output_item.added" => {
                let item = self.response_item_index(value)?;
                let call = &value["item"];
                if call["type"] == "function_call" {
                    let index = self.response_part(item, 0).0;
                    self.call_delta(
                        index,
                        string(&call["call_id"]),
                        string(&call["name"]),
                        string(&call["arguments"]),
                    );
                }
            }
            "response.function_call_arguments.delta" => {
                let item = self.response_item_index(value)?;
                let index = self.response_part(item, 0).0;
                self.call_delta(index, "", "", string(&value["delta"]));
            }
            // Some proxies end a call here and omit the item from the terminal response.
            "response.function_call_arguments.done" => {
                let item = self.response_item_index(value)?;
                let index = self.response_part(item, 0).0;
                self.response_arguments(index, "", "", string(&value["arguments"]))?;
            }
            "response.output_item.done" => {
                let item = self.response_item_index(value)?;
                self.response_item(item, &value["item"])?;
            }
            "response.completed" | "response.incomplete" | "response.failed" => {
                self.response_complete(&value["response"])?
            }
            _ => (),
        }
        Ok(())
    }

    fn response_complete(&mut self, response: &Value) -> Result<(), AiError> {
        self.id(&response["id"]);
        let usage = &response["usage"];
        if usage.is_object() {
            self.usage = Some(Usage {
                input: tokens(&usage["input_tokens"]),
                output: tokens(&usage["output_tokens"]),
                reasoning: tokens(&usage["output_tokens_details"]["reasoning_tokens"]),
                cache_read: tokens(&usage["input_tokens_details"]["cached_tokens"]),
                cache_write: 0,
            });
        }
        let status = string(&response["status"]);
        self.stop = match status {
            "completed" if self.stop == Some(StopReason::ContentFilter) => self.stop.take(),
            "completed" => Some(StopReason::Stop),
            "incomplete" => reason(&response["incomplete_details"]["reason"])
                .or(Some(StopReason::Unknown(status.into()))),
            "failed" => return Err(AiError::provider(None, None, response)),
            _ => return Err(AiError::Protocol("missing terminal Responses status")),
        };
        // Full terminal items are also the fallback when the stream omitted earlier events.
        for (index, item) in items(&response["output"]).iter().enumerate() {
            let index = self.resolve_response_item(Some(index), string(&item["id"]))?;
            self.response_item(index, item)?;
        }
        self.terminal = true;
        Ok(())
    }

    fn response_item(&mut self, item_index: usize, item: &Value) -> Result<(), AiError> {
        if !self.emitted_response_items.insert(item_index) {
            return Ok(());
        }

        match string(&item["type"]) {
            "message" => {
                for (part, content) in items(&item["content"]).iter().enumerate() {
                    let (index, already_streamed) = self.response_part(item_index, part);
                    if !already_streamed {
                        self.text(index, content.get("text").unwrap_or(&content["refusal"]));
                    }
                }
                if items(&item["content"])
                    .iter()
                    .any(|part| part["type"] == "refusal")
                {
                    self.stop = Some(StopReason::ContentFilter);
                }
            }
            "function_call" => {
                let index = self.response_part(item_index, 0).0;
                self.response_arguments(
                    index,
                    string(&item["call_id"]),
                    string(&item["name"]),
                    string(&item["arguments"]),
                )?;
            }
            "reasoning" => {
                let index = self.response_part(item_index, 0).0;
                if !self.reasoning.contains_key(&index) {
                    let content = if item["summary"]
                        .as_array()
                        .is_some_and(|values| !values.is_empty())
                    {
                        &item["summary"]
                    } else {
                        &item["content"]
                    };
                    for part in items(content) {
                        self.reasoning(index, &part["text"]);
                    }
                }
                self.reasoning.entry(index).or_default().replay =
                    Some(ReasoningReplay::ResponsesItem(item.clone()));
                self.end_reasoning(index);
            }
            _ => (),
        }
        Ok(())
    }

    /// Reconcile argument deltas with the full value before authorizing a call.
    fn response_arguments(
        &mut self,
        index: usize,
        id: &str,
        name: &str,
        full: &str,
    ) -> Result<(), AiError> {
        let delta = if !full.is_empty()
            && let Some(call) = self.calls.get(&index)
        {
            full.strip_prefix(&call.arguments).ok_or(AiError::Protocol(
                "function argument deltas did not match completed item",
            ))?
        } else {
            full
        };
        self.call_delta(index, id, name, delta);
        Ok(())
    }

    /// Resolve an event's wire address using either index or item ID.
    fn response_item_index(&mut self, value: &Value) -> Result<usize, AiError> {
        let position = value.get("output_index").map(block_index).transpose()?;
        let id = value["item_id"]
            .as_str()
            .unwrap_or_else(|| string(&value["item"]["id"]));
        self.resolve_response_item(position, id)
    }

    /// Keep a stable internal index when a proxy omits one part of the address.
    /// Two previously independent items must never merge their tool arguments.
    fn resolve_response_item(
        &mut self,
        position: Option<usize>,
        id: &str,
    ) -> Result<usize, AiError> {
        if position.is_none() && id.is_empty() {
            return Err(AiError::Protocol("missing Responses item address"));
        }
        let by_id = self.response_items.get(id).copied();
        let by_position =
            position.and_then(|position| self.response_positions.get(&position).copied());
        if let (Some(left), Some(right)) = (by_id, by_position)
            && left != right
        {
            return Err(AiError::Protocol("conflicting Responses item address"));
        }
        let index = by_id.or(by_position).unwrap_or_else(|| {
            let index = self.next_item;
            self.next_item += 1;
            index
        });
        if let Some(position) = position {
            self.response_positions.insert(position, index);
        }
        if !id.is_empty() && by_id.is_none() {
            self.response_items.insert(id.to_owned(), index);
        }
        Ok(index)
    }

    fn response_part(&mut self, item: usize, part: usize) -> (usize, bool) {
        if let Some(index) = self.response_item_parts.get(&(item, part)) {
            return (*index, true);
        }
        let index = self.next_part();
        self.response_item_parts.insert((item, part), index);
        (index, false)
    }
}
