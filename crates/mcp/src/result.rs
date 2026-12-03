//! Normalisation of tool results.
//!
//! A `tools/call` result is a list of content blocks (text, images, embedded or
//! linked resources), optional structured content and an `isError` flag. The agent
//! runtime wants three things from it, as the PHP `McpResultNormalizer` produced:
//! whether the call succeeded, the text a person or model can read, and the whole
//! result kept as data for code that needs more than text.
//!
//! * `success` is `false` exactly when the server set `isError` to `true`. A tool
//!   reporting an error is still a protocol-level success: the server answered.
//! * `text` joins every text block with a newline, in order, and is
//!   [`NO_CONTENT`] when there is none. Images and resources are not text and are
//!   not described here; they stay in `raw`.
//! * `raw` is the result as this client's typed model represents it. Fields the
//!   model does not know are not kept.
//!
//! Everything in a result is written by the server and is untrusted input. The
//! runtime labels it as such before it reaches a model; nothing here interprets it.
//!
//! # Two deliberate differences from PHP
//!
//! PHP's `?:` treats the string `"0"` as false-y, so a tool whose only text was `0`
//! produced "No response content". Here a non-empty text is kept. And where PHP
//! skipped a content block whose `type` it did not know, the typed model refuses the
//! whole result, so a server sending an unknown block type fails the call with
//! [`Error::Protocol`] instead of having part of its answer silently dropped.

use rmcp::model::{CallToolResult, ContentBlock, ServerResult};

pub use rmcp::model::CallToolResponse;
use serde_json::Value;

use crate::error::Error;

/// The text reported when a result carries no text block.
pub const NO_CONTENT: &str = "No response content";

/// A tool result reduced to what the agent runtime reads.
#[derive(Debug, Clone, PartialEq)]
pub struct Normalized {
    /// `false` when the server set `isError`.
    pub success: bool,
    /// The text blocks joined with newlines, or [`NO_CONTENT`].
    pub text: String,
    /// The result as the typed model represents it.
    pub raw: Value,
}

/// Reduces a tool result for the agent runtime.
pub fn normalize(result: &CallToolResult) -> Normalized {
    let text = extract_text(&result.content);
    Normalized {
        success: result.is_error != Some(true),
        text: if text.is_empty() {
            NO_CONTENT.to_owned()
        } else {
            text
        },
        // The result is plain data; serialising it has no failure mode in practice,
        // and `null` is the honest representation if one ever appeared.
        raw: serde_json::to_value(result).unwrap_or(Value::Null),
    }
}

/// Joins the text of every text block with a newline. Empty when there is none.
pub fn extract_text(content: &[ContentBlock]) -> String {
    let mut texts = Vec::new();
    for block in content {
        if let ContentBlock::Text(text) = block {
            texts.push(text.text.as_str());
        }
    }
    texts.join("\n")
}

/// Normalises the `result` member of a `tools/call` response as it arrived on the
/// wire, without a connection: for results read from storage.
///
/// `Ok(None)` when the server answered with `input_required` or a task instead of a
/// final result (protocol 2026-07-28); those need the caller's decision and have no
/// text to normalise.
///
/// # Errors
///
/// [`Error::Protocol`] when the value is not a result a `tools/call` response can
/// carry.
pub fn normalize_json(result: &Value) -> Result<Option<Normalized>, Error> {
    // The untagged union is the same one the connection decodes with.
    let server_result: ServerResult =
        serde_json::from_value(result.clone()).map_err(|_| Error::Protocol {
            detail: "the response is not a valid tool result",
        })?;
    match outcome(server_result)? {
        CallToolResponse::Complete(result) => Ok(Some(normalize(&result))),
        _ => Ok(None),
    }
}

/// Classifies one `tools/call` response, turning a result that carries only
/// metadata (an empty `{}`, a bare acknowledgement) into an empty complete result.
pub(crate) fn outcome(result: ServerResult) -> Result<CallToolResponse, Error> {
    match result {
        ServerResult::CallToolResult(result) => Ok(CallToolResponse::Complete(result)),
        ServerResult::InputRequiredResult(result) => Ok(CallToolResponse::InputRequired(result)),
        ServerResult::CreateTaskResult(result) => Ok(CallToolResponse::Task(result)),
        ServerResult::EmptyResult(_) => Ok(CallToolResponse::Complete(CallToolResult::default())),
        ServerResult::TaskAckResult(ack) => {
            let mut result = CallToolResult::default();
            result.result_type = Some(ack.result_type);
            result.meta = ack.meta;
            Ok(CallToolResponse::Complete(result))
        }
        // A custom result counts only when it holds nothing but `_meta`.
        ServerResult::CustomResult(custom) => {
            #[derive(serde::Deserialize)]
            #[serde(rename = "_meta", deny_unknown_fields)]
            struct MetaOnly {
                meta: rmcp::model::MetaObject,
            }
            match serde_json::from_value::<MetaOnly>(custom.0) {
                Ok(MetaOnly { meta }) => {
                    let mut result = CallToolResult::default();
                    result.meta = Some(meta);
                    Ok(CallToolResponse::Complete(result))
                }
                Err(_) => Err(Error::Protocol {
                    detail: "unexpected response type",
                }),
            }
        }
        _ => Err(Error::Protocol {
            detail: "unexpected response type",
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn text(value: &str) -> ContentBlock {
        ContentBlock::text(value)
    }

    #[test]
    fn text_blocks_are_joined_in_order_and_others_are_left_in_raw() {
        let result = CallToolResult::success(vec![
            text("before"),
            ContentBlock::image("aGVsbG8=", "image/png"),
            text("after"),
        ]);

        let normalized = normalize(&result);

        assert!(normalized.success);
        assert_eq!(normalized.text, "before\nafter");
        assert_eq!(normalized.raw["content"].as_array().map(Vec::len), Some(3));
    }

    #[test]
    fn an_error_result_is_unsuccessful_but_still_normalised() {
        let mut result = CallToolResult::success(vec![text("Rate limit exceeded")]);
        result.is_error = Some(true);

        let normalized = normalize(&result);

        assert!(!normalized.success);
        assert_eq!(normalized.text, "Rate limit exceeded");
    }

    #[test]
    fn no_text_is_reported_as_such() {
        let normalized = normalize(&CallToolResult::success(vec![]));

        assert_eq!(normalized.text, NO_CONTENT);
        // A text of "0" is text; PHP's `?:` dropped it.
        assert_eq!(
            normalize(&CallToolResult::success(vec![text("0")])).text,
            "0"
        );
    }

    #[test]
    fn a_wire_result_is_normalised_through_the_same_union_the_connection_uses() {
        let wire = json!({"content": [{"type": "text", "text": "done"}], "isError": false});
        let normalized = normalize_json(&wire)
            .expect("a valid result")
            .expect("a complete result");

        assert_eq!(normalized.text, "done");
        assert!(normalized.success);
    }

    #[test]
    fn an_empty_result_object_is_a_complete_result_without_content() {
        // A tool that returns `{}` is a valid, empty answer; the typed union
        // carries it as an empty result.
        let normalized = normalize_json(&json!({}))
            .expect("a valid result")
            .expect("a complete result");

        assert!(normalized.success);
        assert_eq!(normalized.text, NO_CONTENT);
        assert_eq!(
            normalized.raw,
            json!({"resultType": "complete", "content": []})
        );
    }

    #[test]
    fn an_input_required_answer_has_nothing_to_normalise() {
        let wire = json!({"resultType": "input_required", "requestState": "opaque"});

        assert_eq!(normalize_json(&wire), Ok(None));
    }

    #[test]
    fn a_result_that_is_not_a_tool_result_is_rejected() {
        // The name of an unrelated response shape must not be accepted as a
        // tool result.
        let wire = json!({"tools": [{"name": "x", "inputSchema": {"type": "object"}}]});

        assert!(matches!(normalize_json(&wire), Err(Error::Protocol { .. })));
    }
}
