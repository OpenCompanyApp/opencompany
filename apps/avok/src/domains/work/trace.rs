//! Safe copies of runtime JSON for the Work API. Runtime journals retain their
//! original form. Only well-known trace attributes get renamed on output.

use laravel::str::Str;
use serde_json::{Value, json};

use super::approvals::redact;

/// Opaque context keeps its shape after credential redaction.
pub(super) fn context(value: Option<Value>) -> Value {
    value
        .filter(|value| value.is_object() || value.is_array())
        .map(|value| clean(value, false))
        .unwrap_or(Value::Null)
}

/// Normalize the legacy Ruby result's own fields, keeping tool outputs opaque.
pub(super) fn result(mut value: Option<Value>) -> Value {
    if let Some(fields) = value.as_mut().and_then(Value::as_object_mut) {
        for name in ["error", "effects"] {
            if let Some(field) = fields.get_mut(name) {
                snake(field);
            }
        }
        if let Some(calls) = fields.get_mut("bridge_calls") {
            bridge_calls(calls);
        }
    }
    context(value)
}

/// Normalize legacy trace metadata while preserving opaque arguments and returns.
pub(super) fn step(mut value: Option<Value>) -> Value {
    if let Some(code) = value.as_mut().and_then(|row| row.get_mut("code_meta")) {
        snake(code);
        if let Some(fields) = code.as_object_mut() {
            if let Some(error) = fields.get_mut("error") {
                *error = diagnostic(error);
            }
            if let Some(effects) = fields.get_mut("effects") {
                snake(effects);
            }
            bridge_calls(fields.entry("bridge_calls").or_insert_with(|| json!([])));
            for (legacy, wire) in [
                ("execution_time", "execution_time_ms"),
                ("cpu_time", "cpu_time_ms"),
            ] {
                let previous = fields.remove(legacy);
                let current = fields.entry(wire).or_insert(Value::Null);
                if current.is_null()
                    && let Some(previous) = previous
                {
                    *current = previous;
                }
            }
        }
    }
    context(value)
}

/// Project the shared CodeDiagnostic shape from historical runtime metadata.
fn diagnostic(error: &Value) -> Value {
    if !error.is_object() && !error.is_array() {
        return Value::Null;
    }
    let position = |name| error[name].as_u64();
    let effect = error["effect_status"]
        .as_str()
        .or_else(|| error["effectStatus"].as_str())
        .filter(|value| {
            matches!(
                *value,
                "none" | "pending" | "denied" | "unknown" | "succeeded"
            )
        })
        .unwrap_or("none");
    json!({
        "type": error["type"].as_str().unwrap_or("runtime_error"),
        "message": error["message"].as_str().unwrap_or("Code execution failed."),
        "line": position("line"),
        "column": position("column"),
        "suggestion": error["suggestion"].as_str(),
        "retryable": error["retryable"].as_bool().unwrap_or(false),
        "effect_status": effect,
    })
}

fn snake(value: &mut Value) {
    if let Some(fields) = value.as_object_mut() {
        *fields = std::mem::take(fields)
            .into_iter()
            .map(|(key, value)| (key.snake(), value))
            .collect();
    }
}

fn bridge_calls(value: &mut Value) {
    if let Some(calls) = value.as_array_mut() {
        calls.retain(Value::is_object);
        calls.iter_mut().for_each(snake);
    } else {
        *value = json!([]);
    }
}

/// Keep counters and boolean flags. Secret-labelled strings and nested
/// strings in their subtrees are withheld, as in the PHP redactor.
pub(super) fn clean(value: Value, under_secret: bool) -> Value {
    match value {
        Value::String(value) if under_secret && !value.is_empty() => {
            Value::String("[redacted]".into())
        }
        Value::String(value) => Value::String(redact(&value)),
        Value::Array(values) => Value::Array(
            values
                .into_iter()
                .map(|value| clean(value, under_secret))
                .collect(),
        ),
        Value::Object(values) => Value::Object(
            values
                .into_iter()
                .map(|(key, value)| {
                    let treat_as_secret = under_secret || secret_key(&key);
                    (key, clean(value, treat_as_secret))
                })
                .collect(),
        ),
        other => other,
    }
}

fn secret_key(key: &str) -> bool {
    let normalized = key.snake();
    let words: Vec<_> = normalized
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
        )
    }) || words.windows(2).any(|pair| {
        matches!(
            pair,
            ["api" | "private" | "access" | "secret" | "signing", "key"]
                | ["session", "id" | "key"]
        )
    })
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    #[test]
    fn normalize_only_trace_keys_and_keep_numeric_counters() {
        let out = super::step(Some(json!({
            "toolName": "run",
            "arguments": {"userField": 1, "password": "unset"},
            "code_meta": {
                "executionTime": 10, "bridgeCalls": [{"durationMs": 5}], "result":{"camelKey":true},
                "error":{"message":"Execution failed", "line": -1, "column": 4,
                         "effectStatus":"denied", "private_details":"omitted"},
            },
        })));
        assert_eq!(out["code_meta"]["execution_time_ms"], 10);
        assert_eq!(
            out["code_meta"]["error"],
            json!({
                "type":"runtime_error", "message":"Execution failed", "line":null, "column":4,
                "suggestion":null, "retryable":false, "effect_status":"denied",
            })
        );
        assert_eq!(out["code_meta"]["bridge_calls"][0]["duration_ms"], 5);
        assert_eq!(out["code_meta"]["result"]["camelKey"], true);
        assert_eq!(out["arguments"]["password"], "[redacted]");
        assert_eq!(out["arguments"]["userField"], 1);
        assert_eq!(
            super::result(Some(json!({"prompt_tokens": 23})))["prompt_tokens"],
            23
        );
    }
}
