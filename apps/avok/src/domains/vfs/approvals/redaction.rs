//! Redact only the projection. Replay inputs remain untouched in storage.

use std::sync::LazyLock;

use regex::{Captures, Regex};
use serde_json::Value;

const HIDDEN: &str = "[redacted]";

fn secret_key(key: &str) -> bool {
    static CAMEL: LazyLock<Regex> =
        LazyLock::new(|| Regex::new("([a-z0-9])([A-Z])").expect("fixed key pattern"));
    let words = CAMEL.replace_all(key, "$1 $2").to_ascii_lowercase();
    let words: Vec<_> = words
        .split(|ch: char| !ch.is_ascii_alphanumeric())
        .filter(|word| !word.is_empty())
        .collect();
    words.iter().any(|word| {
        matches!(
            *word,
            "secret"
                | "secrets"
                | "password"
                | "passwd"
                | "passphrase"
                | "pwd"
                | "token"
                | "credential"
                | "credentials"
                | "authorization"
                | "auth"
                | "bearer"
                | "cookie"
                | "cookies"
                | "apikey"
                | "privatekey"
                | "signature"
                | "otp"
                | "ciphertext"
        )
    }) || words.windows(2).any(|pair| {
        matches!(
            pair,
            [
                "api" | "private" | "access" | "secret" | "session" | "signing",
                "key"
            ] | ["session", "id"]
                | ["client", "secret"]
        )
    })
}

/// Keep the same keys, arrays, numbers and booleans seen in PHP approvals.
pub(super) fn redact(value: &mut Value) {
    match value {
        Value::Array(values) => values.iter_mut().for_each(redact),
        Value::Object(fields) => {
            for (key, value) in fields {
                if secret_key(key) {
                    conceal(value);
                } else {
                    redact(value);
                }
            }
        }
        Value::String(value) => *value = text(value),
        _ => (),
    }
}

fn conceal(value: &mut Value) {
    match value {
        Value::Array(values) => values.iter_mut().for_each(conceal),
        Value::Object(fields) => fields.values_mut().for_each(conceal),
        Value::String(value) if !value.is_empty() => *value = HIDDEN.into(),
        _ => (),
    }
}

pub(super) fn text(input: &str) -> String {
    static PAIR: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
        r#"(\\*["'])([A-Za-z0-9][A-Za-z0-9_.\- ]{0,63})(\\*["'])\s*[:=]\s*(\\*["'])|\b([A-Za-z0-9][A-Za-z0-9_.\-]{0,63})\s*[:=]\s*(\\*["'])"#
    ).expect("fixed quoted pair pattern")
    });
    static HEADERS: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
        r#"(?i)\b((?:authorization|cookie)\s*[:=]\s*)(?:((?:bearer|basic|token)\s+))?[^\r\n,;"']+"#
    ).expect("fixed header pattern")
    });
    static ASSIGNMENT: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r#"\b([A-Za-z0-9][A-Za-z0-9_.\-]{0,63})\s*[:=]\s*"#)
            .expect("fixed assignment pattern")
    });
    static TOKENS: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(concat!(
        r"(?s:-----BEGIN [A-Z ]*PRIVATE KEY-----.*?-----END [A-Z ]*PRIVATE KEY-----)",
        r"|(?i:\b(bearer|basic)\s+[A-Za-z0-9._~+/=-]{8,})",
        r"|\b(?:sk|rk|pk)[-_](?:live_|test_|proj-|ant-)?[A-Za-z0-9_-]{16,}",
        r"|\b(?:gh[pousr]_|github_pat_|glpat-)[A-Za-z0-9_-]{20,}\b",
        r"|\bxox[abposr]-[A-Za-z0-9-]{10,}\b|\b(?:AKIA|ASIA)[0-9A-Z]{16}\b",
        r"|\bAIza[0-9A-Za-z_-]{35}\b|\beyJ[A-Za-z0-9_-]{8,}\.[A-Za-z0-9_-]{8,}\.[A-Za-z0-9_-]{8,}\b",
    )).expect("fixed token pattern")
    });

    // Scan nested JSON and diff strings without treating an escaped quote
    // inside the value as its closing delimiter.
    let mut redacted = String::new();
    let mut offset = 0;
    let mut copied = 0;
    while let Some(found) = PAIR.captures_at(input, offset) {
        let start = found.get(0).expect("whole pair").end();
        offset = start;
        let (key, delimiter) = if let (Some(key), Some(delimiter)) = (found.get(2), found.get(4)) {
            if found[1] != found[3] || found[1] != found[4] {
                continue;
            }
            (key, delimiter)
        } else {
            (
                found.get(5).expect("bare key"),
                found.get(6).expect("quoted value"),
            )
        };
        if !secret_key(key.as_str()) {
            continue;
        }
        let delimiter = delimiter.as_str();
        let end = input[start..]
            .match_indices(delimiter)
            .find(|(index, _)| *index == 0 || input.as_bytes()[start + index - 1] != b'\\')
            .map_or(input.len(), |(index, _)| start + index);
        if end > start {
            redacted.push_str(&input[copied..start]);
            redacted.push_str(HIDDEN);
            copied = end;
            offset = end
                + if end == input.len() {
                    0
                } else {
                    delimiter.len()
                };
        }
    }
    redacted.push_str(&input[copied..]);
    let headers = HEADERS.replace_all(&redacted, "${1}${2}[redacted]");
    // Consume a value only after identifying a secret key. A URL's scheme
    // would otherwise consume its query parameters as one nonsecret value.
    let mut assignments = String::new();
    let mut copied = 0;
    for capture in ASSIGNMENT.captures_iter(&headers) {
        let pair = capture.get(0).expect("assignment prefix");
        let key = &capture[1];
        // The header pass has already removed this credential and kept its scheme.
        if pair.start() < copied || key.eq_ignore_ascii_case("authorization") || !secret_key(key) {
            continue;
        }
        let value = &headers[pair.end()..];
        let len = value
            .find(|ch: char| ch.is_whitespace() || matches!(ch, ',' | '&' | ';' | '"' | '\''))
            .unwrap_or(value.len());
        let quote_prefix = value[..len].bytes().all(|byte| byte == b'\\')
            && matches!(value.as_bytes().get(len), Some(b'"' | b'\''));
        if len == 0 || quote_prefix || value.starts_with(HIDDEN) {
            continue;
        }
        assignments.push_str(&headers[copied..pair.end()]);
        assignments.push_str(HIDDEN);
        copied = pair.end() + len;
    }
    assignments.push_str(&headers[copied..]);
    TOKENS
        .replace_all(&assignments, |capture: &Captures<'_>| {
            capture.get(1).map_or_else(
                || HIDDEN.into(),
                |scheme| format!("{} {HIDDEN}", scheme.as_str()),
            )
        })
        .into_owned()
}
