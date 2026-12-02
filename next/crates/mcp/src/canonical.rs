//! Canonical JSON, the byte-exact form that every pinned tool definition is hashed over.
//!
//! A tool definition arrives as a JSON object. Two servers (or one server across two
//! listings) can express the same value with different key orders, different number
//! spellings (`1`, `1.0`, `1e0`) and different whitespace. A hash used for
//! "has this definition changed since it was approved?" must ignore all of that and
//! nothing else, so this module defines one canonical form, and the one hash
//! function over it is its only consumer.
//!
//! The form is deliberately small and dependency-free rather than a full RFC 8785 (JCS):
//!
//! * No whitespace anywhere.
//! * Object keys sorted by their UTF-8 bytes; duplicate keys cannot occur in a
//!   `serde_json::Map`.
//! * Strings exactly as `serde_json` serialises them (escaped `"`, `\` and control
//!   characters, raw UTF-8 otherwise).
//! * Numbers: an integer that fits `u64` or `i64` is written in full; every other
//!   finite number is written as Rust prints the `f64` it round-trips to, and every
//!   spelling of zero is `0`. A number that is not finite cannot be written.
//!
//! # Why numbers go through `f64`
//!
//! The application builds the whole workspace with `serde_json/arbitrary_precision`,
//! where a number keeps the exact text the server sent; a crate tested alone does not.
//! Without this rule `1.0` would hash as `1.0` in one build and as `1.0` → `1` in the
//! other, and every pin stored by one build would read as "changed" in the other. The
//! tests run the same vectors under both builds.
//!
//! The cost is precision: `9007199254740993` and `9007199254740992` (beyond `f64`'s
//! integer range but inside `i64`/`u64`) stay distinct because integers are written
//! exactly; only a non-integer spelling such as `9007199254740993.0`, or an integer
//! beyond `u64`, loses precision. JSON Schema rarely carries such values, and when it
//! does the same lossy form is produced on both sides of the comparison.
//!
//! For that to hold, the `f64` itself must be the same in every build. This crate
//! therefore builds `serde_json` with `float_roundtrip`: without it, `serde_json`
//! parses an integer beyond `u64` to a neighbouring double, one that does not round
//! back to the same digits, and the two builds would print different digits.

use serde_json::{Map, Number, Value};
use sha2::{Digest, Sha256};
use std::fmt::Write as _;

/// Why a JSON value has no canonical form.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub(crate) enum CanonicalError {
    /// A number that is infinite or not a number. Standard JSON cannot carry it, but
    /// `serde_json` with `arbitrary_precision` accepts spellings such as `1e999`.
    NotFinite,
    /// `serde_json` refused to serialise a string. It does not do that for any
    /// `&str`; the variant exists so the failure is reported rather than panicked on.
    Serialization,
}

/// Writes `value` in canonical form to `out`.
pub(crate) fn write_canonical(out: &mut String, value: &Value) -> Result<(), CanonicalError> {
    // `serde_json`'s own parser refuses to nest deeper than 128 levels, so this
    // recursion is bounded by the input it accepts.
    match value {
        Value::Null => out.push_str("null"),
        Value::Bool(true) => out.push_str("true"),
        Value::Bool(false) => out.push_str("false"),
        Value::Number(number) => write_number(out, number)?,
        Value::String(text) => write_string(out, text)?,
        Value::Array(items) => {
            out.push('[');
            for (index, item) in items.iter().enumerate() {
                if index > 0 {
                    out.push(',');
                }
                write_canonical(out, item)?;
            }
            out.push(']');
        }
        Value::Object(map) => write_object(out, map)?,
    }
    Ok(())
}

/// The canonical form of `value`.
///
/// # Errors
///
/// [`CanonicalError`] when the value holds a number that is not finite.
pub(crate) fn canonical_json(value: &Value) -> Result<String, CanonicalError> {
    let mut out = String::new();
    write_canonical(&mut out, value)?;
    Ok(out)
}

/// Writes an object with its keys in byte order.
fn write_object(out: &mut String, map: &Map<String, Value>) -> Result<(), CanonicalError> {
    let mut keys: Vec<&str> = map.keys().map(String::as_str).collect();
    // Invariant: the sort is explicit and by raw bytes. Whether `serde_json` keeps
    // insertion order or sorts keys itself is a feature of other crates in the build
    // and must not change the hash.
    keys.sort_unstable();
    out.push('{');
    for (index, key) in keys.iter().enumerate() {
        if index > 0 {
            out.push(',');
        }
        let value = &map[*key];
        write_string(out, key)?;
        out.push(':');
        write_canonical(out, value)?;
    }
    out.push('}');
    Ok(())
}

/// Writes a string the way `serde_json` does, so the spelling of escapes is defined by
/// one implementation.
fn write_string(out: &mut String, text: &str) -> Result<(), CanonicalError> {
    match serde_json::to_string(text) {
        Ok(serialized) => {
            out.push_str(&serialized);
            Ok(())
        }
        Err(_) => Err(CanonicalError::Serialization),
    }
}

/// Writes a number in the canonical spelling described in the module documentation.
fn write_number(out: &mut String, number: &Number) -> Result<(), CanonicalError> {
    if let Some(unsigned) = number.as_u64() {
        // Writing an integer to a `String` cannot fail.
        let _ = write!(out, "{unsigned}");
    } else if let Some(signed) = number.as_i64() {
        let _ = write!(out, "{signed}");
    } else if let Some(float) = number.as_f64() {
        if !float.is_finite() {
            return Err(CanonicalError::NotFinite);
        }
        if float == 0.0 {
            // Folds `-0`, `-0.0` and `0e0` onto one spelling. Rust would print the
            // negative zero as `-0`.
            out.push('0');
        } else {
            let _ = write!(out, "{float}");
        }
    } else {
        return Err(CanonicalError::NotFinite);
    }
    Ok(())
}

/// The SHA-256 of `domain` and the canonical form of `value`.
///
/// `domain` is written first, followed by one newline, so a value hashed under one
/// purpose can never collide with the same value hashed under another.
///
/// # Errors
///
/// [`CanonicalError`] when the value holds a number that is not finite.
pub(crate) fn sha256_canonical(domain: &str, value: &Value) -> Result<[u8; 32], CanonicalError> {
    let canonical = canonical_json(value)?;
    let mut hasher = Sha256::new();
    hasher.update(domain.as_bytes());
    hasher.update(b"\n");
    hasher.update(canonical.as_bytes());
    Ok(hasher.finalize().into())
}

/// `digest` as 64 lowercase hexadecimal characters.
pub(crate) fn to_hex(digest: &[u8; 32]) -> String {
    let mut hex = String::with_capacity(64);
    for byte in digest {
        // Writing two hexadecimal digits to a `String` cannot fail.
        let _ = write!(hex, "{byte:02x}");
    }
    hex
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn object_keys_are_sorted_by_bytes_regardless_of_input_order() {
        let first = json!({"b": 1, "a": {"z": 1, "y": 2}, "B": 3, "é": 4});
        let second = json!({"é": 4, "B": 3, "a": {"y": 2, "z": 1}, "b": 1});

        let canonical = canonical_json(&first).expect("finite numbers");

        assert_eq!(canonical, r#"{"B":3,"a":{"y":2,"z":1},"b":1,"é":4}"#);
        assert_eq!(canonical_json(&first), canonical_json(&second));
    }

    #[test]
    fn whitespace_and_nesting_do_not_change_the_form() {
        let value: Value =
            serde_json::from_str(" { \"a\" : [ 1 , { \"b\" : null } ] , \"c\": true } ")
                .expect("parses");
        assert_eq!(
            canonical_json(&value),
            Ok(r#"{"a":[1,{"b":null}],"c":true}"#.to_owned())
        );
    }

    #[test]
    fn every_spelling_of_the_same_number_hashes_alike() {
        let groups: &[(&[&str], &str)] = &[
            (&["1", "1.0", "1e0", "1E0"], "1"),
            (&["0", "-0", "0.0", "-0.0", "0e0"], "0"),
            (&["100", "1e2", "100.0"], "100"),
            (&["-3", "-3.0", "-30e-1"], "-3"),
            (&["0.1", "1e-1", "0.1000"], "0.1"),
        ];
        for (spellings, expected) in groups {
            for spelling in *spellings {
                let value: Value = serde_json::from_str(spelling).expect("parses");
                assert_eq!(
                    canonical_json(&value),
                    Ok((*expected).to_owned()),
                    "{spelling}"
                );
            }
        }
    }

    #[test]
    fn integers_beyond_f64_precision_are_written_exactly() {
        let value: Value =
            serde_json::from_str("[9007199254740992, 9007199254740993, 18446744073709551615]")
                .expect("parses");

        assert_eq!(
            canonical_json(&value),
            Ok("[9007199254740992,9007199254740993,18446744073709551615]".to_owned())
        );
    }

    #[test]
    fn a_number_beyond_every_integer_type_takes_the_f64_spelling_in_both_builds() {
        let value: Value = serde_json::from_str("[123456789012345678901]").expect("parses");

        assert_eq!(
            canonical_json(&value),
            // The nearest double to 123456789012345678901, as Rust prints it.
            Ok("[123456789012345680000]".to_owned())
        );
    }

    #[test]
    fn strings_are_escaped_the_way_serde_json_escapes_them() {
        let value = json!(["a\"b\\c\n\u{1}", "café \u{7f}", "日本語", ""]);

        // For strings and arrays the canonical form is `serde_json`'s compact form.
        assert_eq!(canonical_json(&value), Ok(value.to_string()));
    }

    #[test]
    fn the_domain_separates_one_hash_purpose_from_another() {
        let value = json!({"a": 1});

        let first =
            to_hex(&sha256_canonical("opencompany.test/one", &value).expect("finite numbers"));
        let second =
            to_hex(&sha256_canonical("opencompany.test/two", &value).expect("finite numbers"));

        assert_eq!(first.len(), 64);
        assert_ne!(first, second);
        assert!(
            first
                .bytes()
                .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
        );
    }

    #[test]
    fn a_number_beyond_every_finite_value_is_never_hashed() {
        // Standard JSON has no such number and the parser refuses it; with
        // `serde_json/arbitrary_precision` the token is kept and must be refused
        // here instead.
        match serde_json::from_str::<Value>("[1e999]") {
            Err(_) => {}
            Ok(value) => assert_eq!(canonical_json(&value), Err(CanonicalError::NotFinite)),
        }
    }
}
