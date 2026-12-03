//! Superseding repeated read results, ported from `ToolResultDeduplicator`.
//!
//! When the model calls the same read tool twice with the same arguments and
//! gets the same result, only the latest copy is kept; earlier copies are
//! replaced by a marker. The transcript keeps its shape, so the provider still
//! sees a valid tool call and result pair.
//!
//! Two results are duplicates when their tool name, their sorted arguments and
//! their result match. Arguments are compared after a PHP `ksort`, so key
//! order does not matter at the top level; nested values and array results are
//! compared by their encoded form, where order does matter. Only read tools
//! take part, for the same reason as in [`crate::pruning`].

use std::collections::HashMap;

use serde_json::Value;

use crate::{
    messages::{Message, ToolResult, ToolTypes, is_read},
    php::{self, JsonStyle},
};

/// Marker that replaces a superseded result.
pub const EXACT_SUPERSEDE: &str = "[Superseded - identical result returned by later call]";

/// Outcome of a deduplication pass.
#[derive(Clone, Debug, PartialEq)]
pub struct Deduplicated<T> {
    /// The transcript with superseded results replaced by [`EXACT_SUPERSEDE`].
    pub messages: Vec<Message<T>>,
    /// Results that were superseded.
    pub deduplicated: usize,
}

/// The key two results must share to be duplicates: tool name, sorted
/// arguments and the MD5 of the result text.
pub(crate) fn signature(result: &ToolResult) -> String {
    let mut out = String::new();
    out.push_str(&result.name);
    out.push(':');
    php::encode_entries(php::ksort(&result.arguments), JsonStyle::Escaped, &mut out);
    out.push(':');
    match &result.result {
        Value::String(text) => out.push_str(&php::md5_hex(text.as_bytes())),
        other => {
            let encoded = php::json_encode(other, JsonStyle::Escaped);
            out.push_str(&php::md5_hex(encoded.as_bytes()));
        }
    }
    out
}

fn is_superseded(result: &Value) -> bool {
    result
        .as_str()
        .is_some_and(|text| text.starts_with("[Superseded"))
}

/// Replaces every repeated read result but the latest with a marker.
///
/// A transcript with fewer than two messages is returned untouched, and so is
/// every result that already carries a superseded marker.
pub fn deduplicate<T>(mut messages: Vec<Message<T>>, tools: &dyn ToolTypes) -> Deduplicated<T> {
    if messages.len() < 2 {
        return Deduplicated {
            messages,
            deduplicated: 0,
        };
    }

    // `None` marks results that never take part: superseded ones and results
    // of tools that are not read tools.
    let signatures: Vec<Vec<Option<String>>> = messages
        .iter()
        .map(|message| {
            message
                .tool_results()
                .unwrap_or_default()
                .iter()
                .map(|result| {
                    (!is_superseded(&result.result) && is_read(tools, &result.name))
                        .then(|| signature(result))
                })
                .collect()
        })
        .collect();

    // Scanning from the end, the first occurrence of a signature is the latest.
    let mut latest: HashMap<&str, (usize, usize)> = HashMap::new();
    for (index, results) in signatures.iter().enumerate().rev() {
        for (position, signature) in results.iter().enumerate().rev() {
            if let Some(signature) = signature.as_deref() {
                latest.entry(signature).or_insert((index, position));
            }
        }
    }

    let mut deduplicated = 0usize;
    for (index, message) in messages.iter_mut().enumerate() {
        let Some(results) = message.tool_results_mut() else {
            continue;
        };
        for (position, result) in results.iter_mut().enumerate() {
            let Some(signature) = signatures[index][position].as_deref() else {
                continue;
            };
            if latest
                .get(signature)
                .is_some_and(|owner| *owner != (index, position))
            {
                result.result = Value::String(EXACT_SUPERSEDE.to_owned());
                deduplicated += 1;
            }
        }
    }

    Deduplicated {
        messages,
        deduplicated,
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use serde_json::{Map, json};

    use super::*;

    fn tools() -> BTreeMap<String, String> {
        [("read_file", "read"), ("send_message", "write")]
            .into_iter()
            .map(|(slug, kind)| (slug.to_owned(), kind.to_owned()))
            .collect()
    }

    fn result(id: &str, name: &str, arguments: serde_json::Value, value: &str) -> Message<()> {
        Message::ToolResults(vec![ToolResult {
            id: id.to_owned(),
            name: name.to_owned(),
            arguments: arguments.as_object().cloned().unwrap_or_default(),
            result: Value::String(value.to_owned()),
            result_id: None,
        }])
    }

    #[test]
    fn identical_reads_keep_only_the_latest() {
        let messages = vec![
            result(
                "c1",
                "read_file",
                json!({"path": "/a", "limit": 5}),
                "hello",
            ),
            Message::Other(()),
            result(
                "c2",
                "read_file",
                json!({"limit": 5, "path": "/a"}),
                "hello",
            ),
            result(
                "c3",
                "read_file",
                json!({"path": "/a", "limit": 5}),
                "hello",
            ),
        ];
        let deduplicated = deduplicate(messages, &tools());
        assert_eq!(deduplicated.deduplicated, 2);
        assert_eq!(
            deduplicated.messages[0].tool_results().unwrap()[0].result,
            Value::String(EXACT_SUPERSEDE.to_owned())
        );
        assert_eq!(
            deduplicated.messages[3].tool_results().unwrap()[0].result,
            Value::String("hello".to_owned())
        );
    }

    #[test]
    fn argument_order_is_ignored_but_values_matter() {
        // Sorted keys make both signatures equal.
        let mut arguments = Map::new();
        arguments.insert("b".into(), json!(1));
        arguments.insert("a".into(), json!(2));
        let first = ToolResult {
            id: "c1".into(),
            name: "read_file".into(),
            arguments,
            result: json!(null),
            result_id: None,
        };
        let mut arguments = Map::new();
        arguments.insert("a".into(), json!(2));
        arguments.insert("b".into(), json!(1));
        let second = ToolResult {
            id: "c2".into(),
            arguments,
            ..first.clone()
        };
        assert_eq!(signature(&first), signature(&second));
        let other = ToolResult {
            result: json!("other"),
            ..second
        };
        assert_ne!(signature(&first), signature(&other));
    }

    #[test]
    fn write_results_and_single_messages_are_left_alone() {
        let write = || result("c1", "send_message", json!({}), "sent");
        let deduplicated = deduplicate(vec![write(), write()], &tools());
        assert_eq!(deduplicated.deduplicated, 0);
        let deduplicated = deduplicate(vec![result("c1", "read_file", json!({}), "x")], &tools());
        assert_eq!(deduplicated.deduplicated, 0);
    }
}
