//! Replacement of bulky read results on retry, ported from `ContextPruner`.
//!
//! This runs only on checkpoint and resume context. Old read results are the
//! bulk of a retried prompt and the model can simply call the tool again, so
//! their text is replaced by a pointer while the structure of the transcript
//! stays valid for the provider. Write results are never touched: they are the
//! only evidence that a side effect already happened, and without them the
//! model would repeat it.
//!
//! A tool result message is a candidate only when **every** result in it is a
//! large read result. The most recent candidates are kept, and the pass is
//! abandoned when the remaining saving is too small to be worth the loss.

use crate::{
    config::PruningConfig,
    messages::{Message, ToolTypes, is_read},
    php::{self, JsonStyle},
    tokens,
};
use serde_json::Value;

/// Outcome of a pruning pass.
#[derive(Clone, Debug, PartialEq)]
pub struct Pruned<T> {
    /// The transcript, with pruned results replaced by [`placeholder`].
    pub messages: Vec<Message<T>>,
    /// Tool results that were replaced.
    pub pruned_results: usize,
    /// Token estimate saved by the replacement.
    pub estimated_tokens_saved: i64,
}

/// The model-readable pointer that replaces a pruned result.
pub fn placeholder(tool_name: &str) -> String {
    format!(
        "[Earlier {tool_name} read result omitted from retry context. Re-run the tool if you still need the full output.]"
    )
}

/// The text a result is measured by: itself when it is a non-blank string,
/// its compact JSON when it is an array, nothing otherwise.
pub(crate) fn serialize_result(result: &Value) -> Option<String> {
    match result {
        Value::String(text) => (!php::trim(text).is_empty()).then(|| text.clone()),
        Value::Array(_) | Value::Object(_) => {
            let encoded = php::json_encode(result, JsonStyle::Unescaped);
            (encoded != "[]").then_some(encoded)
        }
        _ => None,
    }
}

/// Replaces old read results in a transcript with placeholders.
///
/// With pruning disabled, with too few candidates, or when the saving stays
/// below [`PruningConfig::min_total_saved_tokens`], the transcript is returned
/// unchanged.
pub fn prune<T>(
    mut messages: Vec<Message<T>>,
    config: &PruningConfig,
    tools: &dyn ToolTypes,
) -> Pruned<T> {
    let unchanged = |messages: Vec<Message<T>>| Pruned {
        messages,
        pruned_results: 0,
        estimated_tokens_saved: 0,
    };
    if !config.enabled {
        return unchanged(messages);
    }

    let mut candidates: Vec<(usize, i64)> = Vec::new();
    for (index, message) in messages.iter().enumerate() {
        let Some(results) = message.tool_results() else {
            continue;
        };
        let mut savings = 0i64;
        let mut eligible = true;
        for result in results {
            // Only read tools are replaceable. A write result may contain the
            // only record that the model has already mutated data.
            if !is_read(tools, &result.name) {
                eligible = false;
                break;
            }
            let Some(serialized) = serialize_result(&result.result) else {
                eligible = false;
                break;
            };
            let result_tokens = tokens::estimate(&serialized);
            if result_tokens < config.min_result_tokens {
                eligible = false;
                break;
            }
            savings += (result_tokens - tokens::estimate(&placeholder(&result.name))).max(0);
        }
        if eligible && savings > 0 {
            candidates.push((index, savings));
        }
    }

    if candidates.len() as i64 <= config.keep_recent_read_results {
        return unchanged(messages);
    }
    let prunable_count = (candidates.len() as i64)
        .saturating_sub(config.keep_recent_read_results)
        .max(0) as usize;
    let prunable = &candidates[..prunable_count.min(candidates.len())];
    let tokens_saved: i64 = prunable.iter().map(|(_, saving)| *saving).sum();
    if tokens_saved < config.min_total_saved_tokens {
        return unchanged(messages);
    }

    let mut pruned_results = 0usize;
    for (index, _) in prunable {
        // Preserve tool call ids, arguments and result ids so the retry
        // transcript remains structurally valid for the provider. Only the
        // bulky textual result is replaced with a model-readable pointer.
        if let Some(results) = messages[*index].tool_results_mut() {
            for result in results.iter_mut() {
                pruned_results += 1;
                result.result = Value::String(placeholder(&result.name));
            }
        }
    }

    Pruned {
        messages,
        pruned_results,
        estimated_tokens_saved: tokens_saved,
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use serde_json::json;

    use super::*;

    fn tools() -> BTreeMap<String, String> {
        [("read_file", "read"), ("write_file", "write")]
            .into_iter()
            .map(|(slug, kind)| (slug.to_owned(), kind.to_owned()))
            .collect()
    }

    fn read(id: &str, result: &str) -> Message<()> {
        Message::ToolResults(vec![crate::messages::ToolResult {
            id: id.to_owned(),
            name: "read_file".to_owned(),
            arguments: json!({"path": "/a"})
                .as_object()
                .cloned()
                .unwrap_or_default(),
            result: Value::String(result.to_owned()),
            result_id: None,
        }])
    }

    #[test]
    fn keeps_the_two_most_recent_read_results() {
        let big = "word ".repeat(400);
        let messages = vec![read("c1", &big), read("c2", &big), read("c3", &big)];
        // One candidate is prunable, but its saving stays below the default
        // minimum of a thousand tokens.
        let pruned = prune(messages.clone(), &PruningConfig::default(), &tools());
        assert_eq!(pruned.pruned_results, 0);
        let pruned = prune(
            messages,
            &PruningConfig {
                min_total_saved_tokens: 1,
                ..PruningConfig::default()
            },
            &tools(),
        );
        assert_eq!(pruned.pruned_results, 1);
        assert_eq!(
            pruned.estimated_tokens_saved,
            tokens::estimate(&big) - tokens::estimate(&placeholder("read_file"))
        );
        assert!(
            matches!(&pruned.messages[0].tool_results().unwrap()[0].result, Value::String(text) if text.contains("omitted from retry context"))
        );
        assert_eq!(
            pruned.messages[2].tool_results().unwrap()[0].result,
            Value::String(big)
        );
    }

    #[test]
    fn write_results_are_never_pruned() {
        let big = "word ".repeat(400);
        let mut write = read("c1", &big);
        if let Message::ToolResults(results) = &mut write {
            results[0].name = "write_file".to_owned();
        }
        let pruned = prune(
            vec![write.clone(), write.clone(), write],
            &PruningConfig::default(),
            &tools(),
        );
        assert_eq!(pruned.pruned_results, 0);
        assert_eq!(pruned.estimated_tokens_saved, 0);
    }

    #[test]
    fn small_results_are_not_worth_a_placeholder() {
        let mut config = PruningConfig {
            min_total_saved_tokens: 1,
            ..PruningConfig::default()
        };
        config.min_result_tokens = 400;
        let pruned = prune(
            vec![read("c1", "tiny"), read("c2", "tiny"), read("c3", "tiny")],
            &config,
            &tools(),
        );
        assert_eq!(pruned.pruned_results, 0);
    }
}
