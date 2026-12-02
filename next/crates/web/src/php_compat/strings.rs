//! PHP scalar conversions over decoded JSON: `(string)`, `(int)`, `(float)`,
//! `is_numeric`, `FILTER_VALIDATE_BOOL`, and the slug rules of the extractor.

use std::collections::HashMap;

use serde_json::Value;

use super::{float, trim};

/// PHP `(string) $value` for a scalar: `None` when the value is not a scalar
/// (`null`, an array or an object), which is how the adapters' `string()`
/// helper falls back to a default.
pub fn string_cast(value: &Value) -> Option<String> {
    match value {
        Value::String(text) => Some(text.clone()),
        Value::Bool(true) => Some("1".to_owned()),
        Value::Bool(false) => Some(String::new()),
        Value::Number(number) => Some(
            if let Some(float) = number.as_f64().filter(|_| number.is_f64()) {
                float::float_to_string(float)
            } else {
                number.to_string()
            },
        ),
        Value::Null | Value::Array(_) | Value::Object(_) => None,
    }
}

/// PHP `is_numeric($value)`: `Some(float)` for numeric scalars and numeric
/// strings, `None` for everything else. Non-finite results stay non-finite,
/// as they do in PHP.
pub fn numeric_float(value: &Value) -> Option<f64> {
    match value {
        Value::Number(number) => number.as_f64(),
        Value::String(text) => numeric_string(text),
        _ => None,
    }
}

/// The finite numeric value of a JSON scalar, as the adapters' `score` field
/// stores it. PHP would fail to encode infinity downstream; the port records
/// no score instead of poisoning the response.
pub fn finite_number(value: &Value) -> Option<f64> {
    numeric_float(value).filter(|float| float.is_finite())
}

/// `is_numeric` for a string: optional surrounding whitespace, a sign, digits
/// with an optional fraction, and an optional exponent. No underscores, no
/// hexadecimal, no thousands separators.
fn numeric_string(text: &str) -> Option<f64> {
    let body = trim(text);
    let digits = body.strip_prefix(['+', '-']).unwrap_or(body);
    let (mantissa, exponent) = match digits.split_once(['e', 'E']) {
        Some((mantissa, exponent)) => (mantissa, Some(exponent)),
        None => (digits, None),
    };
    let (integer, fraction) = match mantissa.split_once('.') {
        Some((integer, fraction)) => (integer, Some(fraction)),
        None => (mantissa, None),
    };
    let all_digits = |part: &str| part.bytes().all(|byte| byte.is_ascii_digit());

    if !all_digits(integer) || fraction.is_some_and(|part| !all_digits(part)) {
        return None;
    }
    if integer.is_empty() && fraction.unwrap_or("").is_empty() {
        return None;
    }
    if let Some(exponent) = exponent {
        let exponent = exponent.strip_prefix(['+', '-']).unwrap_or(exponent);
        if exponent.is_empty() || !all_digits(exponent) {
            return None;
        }
    }

    // Rust and PHP both produce the correctly rounded nearest double, and
    // agree on overflow to infinity and underflow to zero.
    body.parse::<f64>().ok()
}

/// PHP `(int) $value` for a decoded JSON value.
pub fn int_cast(value: &Value) -> i64 {
    match value {
        Value::Null => 0,
        Value::Bool(flag) => i64::from(*flag),
        Value::Number(number) => {
            if let Some(int) = number.as_i64() {
                int
            } else if let Some(int) = number.as_u64() {
                int as i64
            } else {
                number.as_f64().unwrap_or(0.0) as i64
            }
        }
        Value::String(text) => int_from_string(text),
        Value::Array(items) => i64::from(!items.is_empty()),
        Value::Object(_) => 1,
    }
}

/// `(int) $string`: a numeric string converts through its value (`"1e2"` is
/// 100, `"1.9"` is 1); anything else takes its leading integer, if any.
fn int_from_string(text: &str) -> i64 {
    if let Some(float) = numeric_string(text) {
        let body = trim(text);
        if body
            .bytes()
            .all(|byte| byte.is_ascii_digit() || matches!(byte, b'+' | b'-'))
        {
            return body.parse::<i64>().unwrap_or(float as i64);
        }
        return float as i64;
    }

    let body = trim(text);
    let digits = body.strip_prefix(['+', '-']).unwrap_or(body);
    let length = digits.chars().take_while(char::is_ascii_digit).count();
    if length == 0 {
        return 0;
    }
    let magnitude = digits[..length].parse::<i64>().unwrap_or(i64::MAX);
    if body.starts_with('-') {
        -magnitude
    } else {
        magnitude
    }
}

/// PHP `filter_var($value, FILTER_VALIDATE_BOOL, FILTER_NULL_ON_FAILURE)`:
/// the recognised truthy and falsy spellings, `None` for anything else.
/// Containers are never tool flags; the port reports them as unrecognized.
pub fn validate_bool(value: &Value) -> Option<bool> {
    match value {
        Value::Null => Some(false),
        Value::Bool(flag) => Some(*flag),
        Value::Number(number) => match number.as_f64() {
            Some(1.0) => Some(true),
            Some(0.0) => Some(false),
            _ => None,
        },
        Value::String(text) => match trim(text).to_ascii_lowercase().as_str() {
            "1" | "true" | "on" | "yes" => Some(true),
            "0" | "false" | "off" | "no" | "" => Some(false),
            _ => None,
        },
        Value::Array(_) | Value::Object(_) => None,
    }
}

/// PHP `is_string($value) && trim($value) !== '' ? trim($value) : null`.
pub fn non_blank_string(value: &Value) -> Option<String> {
    match value {
        Value::String(text) if !trim(text).is_empty() => Some(trim(text).to_owned()),
        _ => None,
    }
}

/// PHP `(string) ($value ?? '')`: a string as-is, a non-string that is set
/// becomes its scalar text, anything absent or complex becomes empty.
pub fn string_or_empty(value: Option<&Value>) -> String {
    value.and_then(string_cast).unwrap_or_default()
}

/// PHP's `stringList`: strings are trimmed, other items become empty, blanks
/// are dropped and the first spelling of each value wins.
pub fn string_list(value: Option<&Value>) -> Vec<String> {
    let Some(Value::Array(items)) = value else {
        return Vec::new();
    };
    let mut seen: Vec<String> = Vec::new();
    for item in items {
        let text = match item {
            Value::String(text) => trim(text).to_owned(),
            _ => String::new(),
        };
        if !text.is_empty() && !seen.contains(&text) {
            seen.push(text);
        }
    }
    seen
}

/// The extractor's slug: lowercased, every run of non-`[a-z0-9]` characters
/// becomes `-`, and `-` is trimmed from both ends.
pub fn slugify(heading: &str) -> String {
    let mut slug = String::with_capacity(heading.len());
    let mut in_run = false;
    // PHP's mb_strtolower applies the simple case mapping; Rust's is full
    // (it maps `İ` to two characters), so expansions take their first char.
    for c in trim(heading).chars() {
        let mut lowered = c.to_lowercase();
        let Some(first) = lowered.next() else {
            continue;
        };
        if first.is_ascii_lowercase() || first.is_ascii_digit() {
            slug.push(first);
            in_run = false;
        } else if !in_run {
            slug.push('-');
            in_run = true;
        }
    }
    slug.trim_matches('-').to_owned()
}

/// The extractor's `uniqueSlug`: the first heading with a slug takes it,
/// later ones get `-1`, `-2`, ...
pub fn unique_slug(heading: &str, seen: &mut HashMap<String, u64>) -> String {
    let base = slugify(heading);
    let base = if base.is_empty() { "section" } else { &base };
    let count = seen.entry(base.to_owned()).or_insert(0);
    let slug = if *count == 0 {
        base.to_owned()
    } else {
        format!("{base}-{count}")
    };
    *count += 1;
    slug
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn numeric_strings_follow_php() {
        assert_eq!(numeric_float(&json!(" 12 ")), Some(12.0));
        assert_eq!(numeric_float(&json!(".5")), Some(0.5));
        assert_eq!(numeric_float(&json!("1e2")), Some(100.0));
        assert_eq!(numeric_float(&json!("1e999")), Some(f64::INFINITY));
        assert!(numeric_float(&json!("0x1A")).is_none());
        assert!(numeric_float(&json!("12abc")).is_none());
        assert!(numeric_float(&json!("1,5")).is_none());
        assert!(numeric_float(&json!("1e")).is_none());
        assert!(numeric_float(&json!(".")).is_none());
    }

    #[test]
    fn casts_follow_php() {
        assert_eq!(string_cast(&json!(true)), Some("1".to_owned()));
        assert_eq!(string_cast(&json!(false)), Some(String::new()));
        assert_eq!(string_cast(&json!(1e25)), Some("1.0E+25".to_owned()));
        assert_eq!(int_cast(&json!("12abc")), 12);
        assert_eq!(int_cast(&json!("1.9")), 1);
        assert_eq!(int_cast(&json!("1e2")), 100);
        assert_eq!(int_cast(&json!("-7")), -7);
        assert_eq!(int_cast(&json!("abc")), 0);
        assert_eq!(int_cast(&json!([1])), 1);
    }

    #[test]
    fn bools_and_slugs_follow_php() {
        assert_eq!(validate_bool(&json!("yes")), Some(true));
        assert_eq!(validate_bool(&json!(" off ")), Some(false));
        assert_eq!(validate_bool(&json!("maybe")), None);
        assert_eq!(slugify("Ünicode — Ünicode"), "nicode-nicode");
        assert_eq!(
            slugify("---dashes--- and __underscores__"),
            "dashes-and-underscores"
        );
        assert_eq!(slugify("!!!"), "");
        assert_eq!(slugify("İstanbul"), "istanbul");
    }
}
