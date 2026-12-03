//! Bounded previews of oversized tool outputs, ported from `OutputTruncator`.
//!
//! A very large tool result would bloat the model context and the checkpoint
//! row. The service keeps a bounded preview and stores the full output first,
//! so even a preview cut inside a multibyte character leaves a complete
//! original for humans. Storing is the application's job: this crate computes
//! the path to store at and the preview to keep.
//!
//! The preview keeps the first lines up to the line limit, then cuts the
//! result to the byte limit on a character boundary, and ends with a pointer
//! to the stored full output.

use serde_json::Value;

use crate::{config::ToolResultConfig, php};

/// What to do with a tool result.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Truncation {
    /// The result is within both limits, or is not a string.
    Keep,
    /// Store the full output at `storage_path` and keep `preview`.
    Truncate {
        /// Path on the configured disk for the full output.
        storage_path: String,
        /// The bounded preview that replaces the result.
        preview: String,
    },
}

/// Decides whether a string tool result must be truncated.
///
/// `date_path` is the `Y/m/d` folder of the storage path and `random_id`
/// supplies a fallback name for a tool call id without a single
/// filesystem-safe character; it is only called when needed.
pub fn truncate(
    result: &Value,
    tool_call_id: &str,
    date_path: &str,
    config: &ToolResultConfig,
    random_id: impl FnOnce() -> String,
) -> Truncation {
    let Value::String(result) = result else {
        return Truncation::Keep;
    };
    let lines = result.bytes().filter(|byte| *byte == b'\n').count() as i64 + 1;
    let bytes = result.len() as i64;
    if lines <= config.max_lines && bytes <= config.max_bytes {
        return Truncation::Keep;
    }

    // Store first so even a byte-trimmed UTF-8 output has a complete original
    // artifact available to humans or debugging tools. Tool call ids may come
    // from providers and are not guaranteed to be filesystem-safe: keep enough
    // entropy while removing path characters.
    let storage_path = format!(
        "{}/{date_path}/tool_{}.txt",
        config.path.trim_matches('/'),
        safe_id(tool_call_id, random_id)
    );
    let mut truncated: &str = cut_lines(result, kept_lines(result, config.max_lines));
    if truncated.len() as i64 > config.max_bytes {
        let limit = usize::try_from(config.max_bytes).unwrap_or(0);
        truncated = php::mb_strcut(truncated, limit);
    }
    let preview =
        format!("{truncated}\n\n[truncated - full output stored at storage:{storage_path}]");
    Truncation::Truncate {
        storage_path,
        preview,
    }
}

/// The first `count` lines, which is the text up to the `count`-th newline.
fn cut_lines(result: &str, count: usize) -> &str {
    if count == 0 {
        return "";
    }
    match newlines(result).nth(count - 1) {
        Some(end) => &result[..end],
        None => result,
    }
}

fn newlines(text: &str) -> impl Iterator<Item = usize> + '_ {
    text.bytes()
        .enumerate()
        .filter(|(_, byte)| *byte == b'\n')
        .map(|(index, _)| index)
}

/// How many lines PHP's `array_slice(explode("\n", $text), 0, $max_lines)`
/// keeps: `max_lines` for a non-negative limit, all but the last `-max_lines`
/// for a negative one, never more than the text has.
fn kept_lines(result: &str, max_lines: i64) -> usize {
    let total = newlines(result).count() as i64 + 1;
    usize::try_from(
        if max_lines >= 0 {
            max_lines
        } else {
            total + max_lines
        }
        .max(0),
    )
    .unwrap_or(0)
}

/// Tool call ids may come from providers and are not guaranteed to be
/// filesystem-safe. Keep enough entropy while removing path characters.
fn safe_id(tool_call_id: &str, random_id: impl FnOnce() -> String) -> String {
    let replaced = php::replace_unsafe_bytes(tool_call_id);
    let safe = php::trim(&replaced).trim_matches('_');
    if safe.is_empty() {
        random_id()
    } else {
        safe.to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config(max_lines: i64, max_bytes: i64) -> ToolResultConfig {
        ToolResultConfig {
            max_lines,
            max_bytes,
            ..ToolResultConfig::default()
        }
    }

    #[test]
    fn small_or_non_string_results_are_kept() {
        let never = || panic!("no fallback id needed");
        assert_eq!(
            truncate(
                &Value::String("short".into()),
                "c",
                "2026/01/02",
                &ToolResultConfig::default(),
                never
            ),
            Truncation::Keep
        );
        assert_eq!(
            truncate(
                &serde_json::json!({"rows": [1]}),
                "c",
                "2026/01/02",
                &ToolResultConfig::default(),
                || "x".into()
            ),
            Truncation::Keep
        );
    }

    #[test]
    fn lines_are_cut_before_bytes_and_the_marker_points_to_storage() {
        let result = "a\nb\nc\nd".to_owned();
        let truncation = truncate(
            &Value::String(result),
            "call-1",
            "2026/01/02",
            &config(2, 1_000),
            || "x".into(),
        );
        assert_eq!(
            truncation,
            Truncation::Truncate {
                storage_path: "agent-tool-results/2026/01/02/tool_call-1.txt".into(),
                preview: "a\nb\n\n[truncated - full output stored at storage:agent-tool-results/2026/01/02/tool_call-1.txt]".into(),
            }
        );
    }

    #[test]
    fn bytes_are_cut_on_character_boundaries() {
        let result = "é".repeat(30);
        let Truncation::Truncate { preview, .. } = truncate(
            &Value::String(result),
            "call-1",
            "2026/01/02",
            &config(10, 5),
            || "x".into(),
        ) else {
            panic!("expected truncation");
        };
        assert!(preview.starts_with("éé"));
    }

    #[test]
    fn unsafe_ids_are_sanitised_or_replaced() {
        let safe = safe_id("../evil id", || "random".into());
        assert_eq!(safe, "evil_id");
        assert_eq!(safe_id("///", || "random".into()), "random");
    }
}
