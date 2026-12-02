//! PHP's `json_encode`, byte for byte.
//!
//! Two call sites depend on the exact bytes. Cache keys and usage hashes are
//! SHA-256 digests of `json_encode` output, so keeping the format is what lets
//! cached results survive the PHP-to-Rust cutover. And the agent tools print a
//! pretty-printed `Structured data:` block whose layout the model has seen in
//! every conversation so far.
//!
//! The flags are PHP's constants: `JSON_PRETTY_PRINT` (128),
//! `JSON_UNESCAPED_SLASHES` (64) and `JSON_UNESCAPED_UNICODE` (256).

use std::fmt::Write as _;

use serde_json::{Number, Value};

use super::float;

/// `JSON_PRETTY_PRINT`: four-space indentation and line breaks between members.
pub const PRETTY_PRINT: u32 = 128;

/// `JSON_UNESCAPED_SLASHES`: `/` is written as-is.
pub const UNESCAPED_SLASHES: u32 = 64;

/// `JSON_UNESCAPED_UNICODE`: text outside ASCII is written as-is.
pub const UNESCAPED_UNICODE: u32 = 256;

/// Encodes `value` as PHP's `json_encode($value, $flags)` would.
///
/// Infallible: Rust strings are valid UTF-8, and a `serde_json::Number` is
/// always finite. An empty object prints as `{}`; PHP cannot produce one from an
/// array, but a decoded provider payload can carry it.
pub fn php_json_encode(value: &Value, flags: u32) -> String {
    let mut out = String::new();
    encode(value, flags, 0, &mut out);
    out
}

fn encode(value: &Value, flags: u32, depth: usize, out: &mut String) {
    match value {
        Value::Null => out.push_str("null"),
        Value::Bool(true) => out.push_str("true"),
        Value::Bool(false) => out.push_str("false"),
        Value::Number(number) => encode_number(number, out),
        Value::String(text) => encode_string(text, flags, out),
        Value::Array(items) => encode_sequence(
            items.iter().map(|item| (None, item)),
            false,
            flags,
            depth,
            out,
        ),
        Value::Object(map) => encode_sequence(
            map.iter().map(|(key, item)| (Some(key.as_str()), item)),
            true,
            flags,
            depth,
            out,
        ),
    }
}

/// Lists print with brackets and objects with braces; both are pretty-printed
/// the same way when the flag is set.
fn encode_sequence<'a>(
    members: impl ExactSizeIterator<Item = (Option<&'a str>, &'a Value)>,
    object: bool,
    flags: u32,
    depth: usize,
    out: &mut String,
) {
    let (open, close) = if object { ('{', '}') } else { ('[', ']') };

    out.push(open);
    let pretty = flags & PRETTY_PRINT != 0;

    if members.len() == 0 {
        out.push(close);
        return;
    }

    for (index, (key, item)) in members.enumerate() {
        if index > 0 {
            out.push(',');
        }
        if pretty {
            out.push('\n');
            indent(out, depth + 1);
        }
        if let Some(key) = key {
            encode_string(key, flags, out);
            out.push_str(if pretty { ": " } else { ":" });
        }
        encode(item, flags, depth + 1, out);
    }

    if pretty {
        out.push('\n');
        indent(out, depth);
    }
    out.push(close);
}

fn indent(out: &mut String, depth: usize) {
    for _ in 0..depth {
        out.push_str("    ");
    }
}

fn encode_number(number: &Number, out: &mut String) {
    // A number is a float only if its text says so (also under
    // `serde_json/arbitrary_precision`, where the text is all a number is).
    if let Some(float) = number.as_f64().filter(|_| number.is_f64()) {
        out.push_str(&float::json_float(float));
    } else {
        let _ = write!(out, "{number}");
    }
}

/// PHP escapes `"`, `\`, `/` and the short control names, everything else
/// below 0x20 as `\u00xx`, and, unless told otherwise, every non-ASCII code
/// point as lowercase `\uxxxx` (surrogate pairs above the BMP).
fn encode_string(text: &str, flags: u32, out: &mut String) {
    out.push('"');

    for unit in text.chars() {
        match unit {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\u{08}' => out.push_str("\\b"),
            '\u{0C}' => out.push_str("\\f"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '/' if flags & UNESCAPED_SLASHES == 0 => out.push_str("\\/"),
            '\u{00}'..='\u{1F}' => {
                let _ = write!(out, "\\u{:04x}", unit as u32);
            }
            '\u{20}'..='\u{7F}' => out.push(unit),
            _ if flags & UNESCAPED_UNICODE != 0 => out.push(unit),
            '\u{80}'..='\u{FFFF}' => {
                let _ = write!(out, "\\u{:04x}", unit as u32);
            }
            _ => {
                let scalar = unit as u32 - 0x1_0000;
                let _ = write!(
                    out,
                    "\\u{:04x}\\u{:04x}",
                    0xD800 + (scalar >> 10),
                    0xDC00 + (scalar & 0x3FF)
                );
            }
        }
    }

    out.push('"');
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn default_flags_escape_like_php() {
        assert_eq!(
            php_json_encode(&json!({"q": "a/b \"c\" é😀\n", "n": 1.5, "e": []}), 0),
            "{\"q\":\"a\\/b \\\"c\\\" \\u00e9\\ud83d\\ude00\\n\",\"n\":1.5,\"e\":[]}"
        );
        assert_eq!(php_json_encode(&json!({}), 0), "{}");
        assert_eq!(php_json_encode(&json!([]), 0), "[]");
    }

    #[test]
    fn pretty_print_indents_four_spaces() {
        assert_eq!(
            php_json_encode(
                &json!({"a": [1, {"b": null}], "c": {}}),
                PRETTY_PRINT | UNESCAPED_SLASHES
            ),
            "{\n    \"a\": [\n        1,\n        {\n            \"b\": null\n        }\n    ],\n    \"c\": {}\n}"
        );
    }
}
