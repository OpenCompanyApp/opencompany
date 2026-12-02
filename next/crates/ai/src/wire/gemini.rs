//! Gemini generateContent and streamGenerateContent. Signatures are tied to the exact
//! part which carried them, including text and parallel function calls.

use super::*;

/// Encode Gemini content, tool declarations, and generation configuration.
pub(super) fn request(turn: &ChatRequest) -> Result<Value, AiError> {
    let system: Vec<_> = system_text(&turn.messages)
        .map(|text| json!({"text":text}))
        .collect();
    let mut contents = Vec::new();
    for message in &turn.messages {
        let (role, parts): (&str, Vec<Value>) = match message {
            Message::System { .. } => continue,
            Message::User { content } => ("user", content.iter().map(input_part).collect()),
            Message::Assistant { content } => {
                ("model", content.iter().filter_map(assistant_part).collect())
            }
            Message::Tool { results } => ("user", results.iter().map(result_part).collect()),
        };
        contents.push(json!({"role":role,"parts":parts}));
    }
    let mut body = json!({"contents":contents});
    if !system.is_empty() {
        body["systemInstruction"] = json!({"parts":system});
    }
    if !turn.tools.is_empty() {
        body["tools"] = json!([{"functionDeclarations":turn.tools.iter().map(|tool| json!({
            "name":tool.name,"description":tool.description,"parametersJsonSchema":tool.parameters,
        })).collect::<Vec<_>>()}]);
    }
    let mut config = json!({});
    if let Some(max) = turn.options.max_output_tokens {
        config["maxOutputTokens"] = json!(max);
    }
    if let Some(temp) = turn.options.temperature {
        config["temperature"] = json!(temp);
    }
    if let Some(top_p) = turn.options.top_p {
        config["topP"] = json!(top_p);
    }
    if let Some(thinking) = turn.options.thinking {
        config["thinkingConfig"] = match thinking {
            Thinking::Enabled {
                budget_tokens: Some(budget),
            } => json!({"includeThoughts":true,"thinkingBudget":budget}),
            Thinking::Enabled {
                budget_tokens: None,
            } => json!({"includeThoughts":true}),
            Thinking::Disabled => json!({"thinkingBudget":0}),
        };
    }
    if config != json!({}) {
        body["generationConfig"] = config;
    }
    Ok(body)
}

/// A model ID must stay within one URL path segment. Accept Gemini's "models/" resource prefix.
pub(super) fn model_id(model: &str) -> Result<&str, AiError> {
    let model = model.strip_prefix("models/").unwrap_or(model);
    if model.is_empty()
        || model == "."
        || model == ".."
        || !model
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
    {
        return Err(AiError::InvalidRequest("invalid Gemini model resource"));
    }
    Ok(model)
}

fn input_part(part: &InputPart) -> Value {
    let (mime_type, source) = match part {
        InputPart::Text { text } => return json!({"text":text}),
        InputPart::Image { mime_type, source }
        | InputPart::File {
            mime_type, source, ..
        } => (mime_type, source),
    };
    match source {
        MediaSource::Base64(data) => json!({"inlineData":{"mimeType":mime_type,"data":data}}),
        MediaSource::Url(uri) | MediaSource::FileId(uri) => {
            json!({"fileData":{"mimeType":mime_type,"fileUri":uri}})
        }
    }
}

fn assistant_part(part: &AssistantPart) -> Option<Value> {
    let (mut value, signature) = match part {
        AssistantPart::Text { text, signature } => (json!({"text":text}), signature.as_deref()),
        AssistantPart::ToolCall { call } => {
            let mut value = json!({"functionCall":{"name":call.name,"args":call.arguments}});
            if !is_synthetic(&call.id) {
                value["functionCall"]["id"] = json!(call.id);
            }
            (value, call.signature.as_deref())
        }
        AssistantPart::Reasoning { block } => {
            let signature = match &block.replay {
                Some(ReasoningReplay::GeminiSignature(signature)) => Some(signature.as_str()),
                _ => return None,
            };
            (json!({"thought":true,"text":block.text}), signature)
        }
    };
    if let Some(signature) = signature {
        value["thoughtSignature"] = json!(signature);
    }
    Some(value)
}

fn result_part(result: &ToolResult) -> Value {
    let output = if result.is_error {
        json!({"error":result.output})
    } else if result.output.is_object() {
        result.output.clone()
    } else {
        json!({"result":result.output})
    };
    let mut value = json!({"functionResponse":{"name":result.name,"response":output}});
    if !is_synthetic(&result.call_id) {
        value["functionResponse"]["id"] = json!(result.call_id);
    }
    value
}

const SYNTHETIC_PREFIX: &str = "local-gemini-call:";

fn is_synthetic(id: &str) -> bool {
    id.starts_with(SYNTHETIC_PREFIX)
}

impl Decoder {
    /// Decode generation candidates and the cumulative token ledger.
    pub(super) fn gemini(&mut self, value: &Value) -> Result<(), AiError> {
        self.id(&value["responseId"]);
        let usage = &value["usageMetadata"];
        if usage.is_object() {
            let thoughts = tokens(&usage["thoughtsTokenCount"]);
            self.usage = Some(Usage {
                input: tokens(&usage["promptTokenCount"]),
                output: tokens(&usage["candidatesTokenCount"]).saturating_add(thoughts),
                reasoning: thoughts,
                cache_read: tokens(&usage["cachedContentTokenCount"]),
                cache_write: 0,
            });
        }
        if value["promptFeedback"]["blockReason"].is_string() {
            self.stop = Some(StopReason::ContentFilter);
        }
        if let Some(candidate) = items(&value["candidates"])
            .iter()
            .find(|candidate| tokens(&candidate["index"]) == 0)
        {
            // The provider can reject a tool turn with a finish reason instead
            // of an error envelope. Do not expose malformed calls as a reply.
            match string(&candidate["finishReason"]) {
                "MISSING_THOUGHT_SIGNATURE" => {
                    return Err(AiError::InvalidRequest("missing Gemini thought signature"));
                }
                "MALFORMED_FUNCTION_CALL" | "UNEXPECTED_TOOL_CALL" | "MALFORMED_RESPONSE" => {
                    return Err(AiError::Protocol("invalid Gemini response"));
                }
                _ => (),
            }
            for part in items(&candidate["content"]["parts"]) {
                self.gemini_part(part)?;
            }
            if let Some(stop) = reason(&candidate["finishReason"]) {
                self.stop = Some(stop);
            }
        }
        Ok(())
    }

    fn gemini_part(&mut self, part: &Value) -> Result<(), AiError> {
        let index = self.next_part();
        let signature = part["thoughtSignature"].as_str().map(str::to_owned);
        if part["thought"] == true {
            self.reasoning(index, &part["text"]);
            if let Some(signature) = signature {
                self.reasoning.entry(index).or_default().replay =
                    Some(ReasoningReplay::GeminiSignature(signature));
            }
            self.end_reasoning(index);
        } else if let Some(function) = part.get("functionCall") {
            // generateContent streams whole calls unless explicitly asked for streamed arguments.
            let synthetic = format!("{SYNTHETIC_PREFIX}{index}");
            let id = function["id"].as_str().unwrap_or(&synthetic);
            self.complete_call(
                index,
                id,
                string(&function["name"]),
                &function["args"],
                signature,
            )?;
        } else {
            self.text(index, &part["text"]);
            if let Some(signature) = signature {
                self.events.push(Event::TextSignature { index, signature });
            }
        }
        Ok(())
    }
}
