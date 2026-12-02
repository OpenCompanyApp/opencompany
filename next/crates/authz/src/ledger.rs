//! Pure legacy authorization ledger hashing and redaction. The app supplies
//! authenticated identities, sequence, timestamp and predecessor. Append and
//! chain verification still require the app's per-workspace storage logic.

use std::{cmp::Ordering, error::Error, fmt};

use chrono::{DateTime, SecondsFormat, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Number, Value, value::RawValue};
use unicode_width::UnicodeWidthChar;

use crate::{Effect, sha256_hex};

/// The kind of event recorded by the authorization ledger.
#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum EntryKind {
    Decision,
    SecurityChange,
}

/// Fields covered by the PHP ledger hash, except the separately supplied
/// predecessor. Details must be JSON values and must exclude raw credentials.
/// An app appending a row stores the exact output of [redact_details].
#[derive(Clone, Deserialize)]
pub struct LedgerEntry {
    pub workspace_id: String,
    pub sequence: u64,
    pub kind: EntryKind,
    pub action: String,
    pub effect: Effect,
    pub reason_code: String,
    pub reason: Option<String>,
    pub actor_type: String,
    pub actor_id: Option<String>,
    pub on_behalf_of_id: Option<String>,
    pub resource_type: Option<String>,
    pub resource_id: Option<String>,
    pub policy_version: String,
    pub policy_hash: String,
    pub correlation_id: Option<String>,
    pub run_id: Option<String>,
    pub details: Value,
    pub trace: Option<Vec<String>>,
    /// An RFC 3339 instant. PHP hashes it in UTC, at second precision.
    pub occurred_at: String,
}

/// A row could not be encoded for hashing. Treat this as a failed append or
/// verification. The error deliberately omits row data.
#[derive(Debug)]
pub enum HashError {
    Timestamp,
    Number,
    Json(serde_json::Error),
}

impl fmt::Display for HashError {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.write_str(match self {
            Self::Timestamp => "invalid ledger timestamp",
            Self::Number => "invalid ledger number",
            Self::Json(_) => "could not encode the ledger row",
        })
    }
}

impl Error for HashError {}

impl From<serde_json::Error> for HashError {
    fn from(error: serde_json::Error) -> Self {
        Self::Json(error)
    }
}

/// Redacts secret-looking keys recursively and truncates Laravel-style at
/// 500 display columns. JSON lists keep their order. Call only when appending.
pub fn redact_details(value: &Value) -> Value {
    match value {
        Value::Array(entries) => Value::Array(entries.iter().map(redact_details).collect()),
        Value::Object(entries) => Value::Object(
            entries
                .iter()
                .map(|(key, value)| {
                    let safe = if secret_key(key) {
                        Value::String("[redacted]".into())
                    } else {
                        redact_details(value)
                    };
                    (key.clone(), safe)
                })
                .collect(),
        ),
        Value::String(value) => Value::String(limit_string(value)),
        _ => value.clone(),
    }
}

/// Implements the ledger's case-insensitive key rule, including spellings
/// with or without separators and the case-sensitive identifier exceptions.
fn secret_key(key: &str) -> bool {
    const SAFE: &[&str] = &["key_id", "key_prefix", "masked_key", "key_name"];
    const SECRET_PARTS: &[&str] = &[
        "secret",
        "token",
        "password",
        "passwd",
        "apikey",
        "api_key",
        "api-key",
        "authorization",
        "credential",
        "plaintext",
        "plain_text",
        "privatekey",
        "private_key",
        "private-key",
        "cookie",
    ];
    !SAFE.contains(&key) && {
        let lower = key.to_ascii_lowercase();
        SECRET_PARTS.iter().any(|part| lower.contains(part))
    }
}

/// Laravel's limit counts each scalar as one or two columns, reserves no
/// columns for the suffix, and trims trailing ASCII whitespace before it.
fn limit_string(value: &str) -> String {
    const LIMIT: usize = 500;
    let mut width = 0;
    for (offset, ch) in value.char_indices() {
        width += ch.width().unwrap_or(1).max(1);
        if width > LIMIT {
            let truncated =
                value[..offset].trim_end_matches([' ', '\t', '\n', '\r', '\0', '\u{b}']);
            return format!("{truncated}...");
        }
    }
    value.to_owned()
}

/// Computes the next hash as PHP does on append, redacting details first.
/// Use the same redaction result when persisting the row.
pub fn entry_hash(entry: &LedgerEntry, previous: Option<&str>) -> Result<String, HashError> {
    hash(entry, previous, &redact_details(&entry.details))
}

/// Recomputes a stored row's hash using its details verbatim. Reapplying
/// redaction can hide tampering and can truncate an already limited string.
pub fn stored_entry_hash(entry: &LedgerEntry, previous: Option<&str>) -> Result<String, HashError> {
    hash(entry, previous, &entry.details)
}

/// Column order is part of the persisted chain format. Nested detail maps
/// are sorted separately to survive PostgreSQL JSON object key reordering.
#[derive(Serialize)]
struct HashedRow<'a> {
    workspace_id: &'a str,
    sequence: u64,
    kind: EntryKind,
    action: &'a str,
    effect: Effect,
    reason_code: &'a str,
    reason: Option<&'a str>,
    actor_type: &'a str,
    actor_id: Option<&'a str>,
    on_behalf_of_id: Option<&'a str>,
    resource_type: Option<&'a str>,
    resource_id: Option<&'a str>,
    policy_version: &'a str,
    policy_hash: &'a str,
    correlation_id: Option<&'a str>,
    run_id: Option<&'a str>,
    details: &'a RawValue,
    trace: Option<&'a [String]>,
    occurred_at: &'a str,
    prev_hash: Option<&'a str>,
}

/// Encodes the fixed-order row with PHP-compatible timestamp, nested
/// arrays and JSON flags, then hashes the bytes.
fn hash(entry: &LedgerEntry, previous: Option<&str>, details: &Value) -> Result<String, HashError> {
    let timestamp = DateTime::parse_from_rfc3339(&entry.occurred_at)
        .map_err(|_| HashError::Timestamp)?
        .with_timezone(&Utc)
        .to_rfc3339_opts(SecondsFormat::Secs, true);
    let mut canonical = String::new();
    encode_php_value(details, &mut canonical)?;
    let details = RawValue::from_string(canonical)?;
    let row = HashedRow {
        workspace_id: &entry.workspace_id,
        sequence: entry.sequence,
        kind: entry.kind,
        action: &entry.action,
        effect: entry.effect,
        reason_code: &entry.reason_code,
        reason: entry.reason.as_deref(),
        actor_type: &entry.actor_type,
        actor_id: entry.actor_id.as_deref(),
        on_behalf_of_id: entry.on_behalf_of_id.as_deref(),
        resource_type: entry.resource_type.as_deref(),
        resource_id: entry.resource_id.as_deref(),
        policy_version: &entry.policy_version,
        policy_hash: &entry.policy_hash,
        correlation_id: entry.correlation_id.as_deref(),
        run_id: entry.run_id.as_deref(),
        details: &details,
        trace: entry.trace.as_deref(),
        occurred_at: &timestamp,
        prev_hash: previous,
    };
    let json = serde_json::to_string(&row)?
        .replace('\u{2028}', "\\u2028")
        .replace('\u{2029}', "\\u2029");
    Ok(sha256_hex(json.as_bytes()))
}

/// Encodes JSON as PHP associative-array values. Empty PHP arrays and
/// arrays with consecutive zero-based keys encode as lists.
fn encode_php_value(value: &Value, out: &mut String) -> Result<(), HashError> {
    match value {
        Value::Object(map) => {
            let mut entries: Vec<_> = map.iter().collect();
            // PHP SORT_REGULAR compares numeric keys numerically and other
            // keys lexically. An insertion sort also handles mixed keys whose
            // PHP comparison is non-transitive, without a Rust sort panic.
            for index in 1..entries.len() {
                let mut current = index;
                while current > 0
                    && compare_keys(entries[current - 1].0, entries[current].0).is_gt()
                {
                    entries.swap(current - 1, current);
                    current -= 1;
                }
            }
            let is_list = entries
                .iter()
                .enumerate()
                .all(|(index, (key, _))| *key == &index.to_string());
            out.push(if is_list { '[' } else { '{' });
            for (index, (key, value)) in entries.into_iter().enumerate() {
                if index > 0 {
                    out.push(',');
                }
                if !is_list {
                    out.push_str(&serde_json::to_string(key)?);
                    out.push(':');
                }
                encode_php_value(value, out)?;
            }
            out.push(if is_list { ']' } else { '}' });
        }
        Value::Array(entries) => {
            out.push('[');
            for (index, value) in entries.iter().enumerate() {
                if index > 0 {
                    out.push(',');
                }
                encode_php_value(value, out)?;
            }
            out.push(']');
        }
        Value::Number(number) => out.push_str(&php_number(number)?),
        _ => out.push_str(&serde_json::to_string(value)?),
    }
    Ok(())
}

/// PHP ksort(SORT_REGULAR) compares two numeric keys by number. Keep integer
/// comparisons exact so large adjacent integer keys don't become equal.
fn compare_keys(left: &str, right: &str) -> Ordering {
    if let (Ok(left), Ok(right)) = (left.trim().parse::<i64>(), right.trim().parse::<i64>()) {
        return left.cmp(&right);
    }
    match (left.trim().parse::<f64>(), right.trim().parse::<f64>()) {
        (Ok(left), Ok(right)) if left.is_finite() && right.is_finite() => {
            left.partial_cmp(&right).unwrap_or(Ordering::Equal)
        }
        _ => left.cmp(right),
    }
}

/// PHP uses signed integers or binary64 floats, and its default JSON
/// encoder switches to scientific format outside the exponent range -4..=16.
fn php_number(number: &Number) -> Result<String, HashError> {
    if let Some(integer) = number.as_i64() {
        return Ok(integer.to_string());
    }
    let float = number
        .as_f64()
        .filter(|value| value.is_finite())
        .ok_or(HashError::Number)?;
    let magnitude = float.abs();
    if magnitude == 0.0 || (1e-4..1e17).contains(&magnitude) {
        return Ok(float.to_string());
    }
    let scientific = format!("{float:e}");
    let (mantissa, exponent) = scientific.split_once('e').ok_or(HashError::Number)?;
    let fraction = if mantissa.contains('.') { "" } else { ".0" };
    let sign = if exponent.starts_with('-') { "" } else { "+" };
    Ok(format!("{mantissa}{fraction}e{sign}{exponent}"))
}
