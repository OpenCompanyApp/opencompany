//! PHP string-to-number semantics, as far as the cron field syntax needs them.
//!
//! The PHP calendar code stores recurrence rules as cron expressions and hands them to
//! `Cron\CronExpression`, which validates and matches field values with PHP's loose string
//! handling: `(int) $value`, `is_numeric()`, `filter_var(FILTER_VALIDATE_INT)` and numeric
//! string comparison. Expressions such as `1e1 * * * *` or `*/+2 * * * *` are therefore
//! accepted by PHP and must be accepted here too, or a stored rule would expand differently
//! after the port. Every helper here mirrors one PHP operation and says which one; nothing
//! in this module reads user input on its own.

use std::cmp::Ordering;

/// Whitespace PHP's `is_numeric()` and string-to-number casts skip at the start of a string.
const LEADING_WHITESPACE: [char; 6] = [' ', '\t', '\n', '\r', '\x0b', '\x0c'];

/// PHP `is_numeric()`: optional leading whitespace, optional sign, digits with an optional
/// fraction and/or exponent. No trailing whitespace, no hexadecimal form.
pub(crate) fn is_numeric(value: &str) -> bool {
    // `None` means "not a number"; `Some(len)` is the length of the leading number.
    leading_number_len(value) == Some(value.len())
}

/// PHP `(int) $value` for a string PHP considers numeric ([`is_numeric`]).
///
/// Returns `None` when the string is not numeric or the value does not fit an `i64`;
/// callers treat that the way PHP treats an out-of-range integer (never a match).
/// A fractional part is truncated toward zero, as PHP does.
pub(crate) fn int_of_numeric(value: &str) -> Option<i64> {
    if !is_numeric(value) {
        return None;
    }
    cast_number(&value[..leading_number_len(value)?])
}

/// PHP `(int) $value` for any string: the leading numeric portion, or zero when the string
/// does not start with a number. `Cron\CronExpression` uses this on unsanitised prefixes
/// such as the `15` in `15W`.
pub(crate) fn int_cast_leading(value: &str) -> i64 {
    match leading_number_len(value) {
        // PHP clamps an overflowing numeric string to `PHP_INT_MAX`; such a value never
        // matches a field, which is all callers need.
        Some(len) if len > 0 => cast_number(&value[..len]).unwrap_or(i64::MAX),
        _ => 0,
    }
}

/// PHP `filter_var($value, FILTER_VALIDATE_INT)`: an optionally signed integer with no
/// leading zeros, within the 64-bit range, ignoring surrounding whitespace. `None` where
/// PHP returns `false` (including for `0`, which PHP's callers treat as a missing step).
pub(crate) fn validate_int(value: &str) -> Option<i64> {
    let trimmed = value.trim_matches(LEADING_WHITESPACE);
    let digits = trimmed.strip_prefix(['+', '-']).unwrap_or(trimmed);
    if digits.is_empty() || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    if digits.len() > 1 && digits.starts_with('0') {
        return None;
    }
    trimmed.parse().ok()
}

/// PHP 8 comparison of a number with a string: numeric strings compare as numbers, any
/// other string compares with the number's decimal text byte by byte.
pub(crate) fn compare_with_int(value: &str, number: i64) -> Ordering {
    if is_numeric(value) {
        let left: f64 = value.parse().unwrap_or(f64::NAN);
        // The string passed `is_numeric`, so it does not parse to NaN.
        return left
            .partial_cmp(&(number as f64))
            .unwrap_or(Ordering::Equal);
    }
    value.as_bytes().cmp(number.to_string().as_bytes())
}

/// PHP 8 comparison of two strings under `SORT_REGULAR`: two numeric strings compare as
/// numbers, anything else compare byte by byte.
pub(crate) fn compare(value: &str, other: &str) -> Ordering {
    if is_numeric(value) && is_numeric(other) {
        let left: f64 = value.parse().unwrap_or(f64::NAN);
        let right: f64 = other.parse().unwrap_or(f64::NAN);
        // Both strings passed `is_numeric`, so neither parses to NaN.
        return left.partial_cmp(&right).unwrap_or(Ordering::Equal);
    }
    value.as_bytes().cmp(other.as_bytes())
}

/// Length of the number at the start of `value`, following PHP's scanner: whitespace, sign,
/// digits, optional fraction, optional exponent with at least one digit. `None` when the
/// string does not start with a number.
fn leading_number_len(value: &str) -> Option<usize> {
    let bytes = value.as_bytes();
    let mut i = value
        .chars()
        .take_while(|ch| LEADING_WHITESPACE.contains(ch))
        .map(char::len_utf8)
        .sum();
    if i < bytes.len() && matches!(bytes[i], b'+' | b'-') {
        i += 1;
    }
    let integer_digits = digits_len(bytes, i);
    i += integer_digits;
    let mut fraction_digits = 0;
    if i < bytes.len() && bytes[i] == b'.' {
        fraction_digits = digits_len(bytes, i + 1);
        i += 1 + fraction_digits;
    }
    // At least one digit must appear before or after the decimal point.
    if integer_digits == 0 && fraction_digits == 0 {
        return None;
    }
    if i < bytes.len() && matches!(bytes[i], b'e' | b'E') {
        let mut j = i + 1;
        if j < bytes.len() && matches!(bytes[j], b'+' | b'-') {
            j += 1;
        }
        // Without digits the `e` is not part of the number and ends the scan.
        let exponent_digits = digits_len(bytes, j);
        if exponent_digits > 0 {
            i = j + exponent_digits;
        }
    }
    Some(i)
}

/// `(int)` cast of a string that is exactly a number (the output of [`leading_number_len`]).
/// `None` when the magnitude does not fit an `i64`; PHP's result is then never a value a
/// field can match either.
///
/// PHP converts integer text through `strtol` and other numeric text through `f64`, which
/// matters at the edges: an integer string saturates, while an infinite float such as
/// `1e400` becomes `0` and can legitimately match minute or hour `0`.
fn cast_number(number: &str) -> Option<i64> {
    let float_form = number.contains(['.', 'e', 'E']);
    if !float_form {
        let digits = number.trim_start_matches(LEADING_WHITESPACE);
        let digits = digits.strip_prefix('+').unwrap_or(digits);
        let magnitude = digits.trim_start_matches('-');
        let magnitude = magnitude.parse::<i128>().ok()?;
        if magnitude > i64::MAX as i128 {
            return None;
        }
        return Some(if digits.starts_with('-') {
            -(magnitude as i64)
        } else {
            magnitude as i64
        });
    }
    let value: f64 = number.parse().ok()?;
    if value.is_infinite() {
        return Some(0);
    }
    // 9.2e18 exceeds i64::MAX, so anything at or above it is out of range.
    if value.abs() >= 9.2e18 {
        return None;
    }
    Some(value.trunc() as i64)
}

fn digits_len(bytes: &[u8], from: usize) -> usize {
    bytes[from..]
        .iter()
        .take_while(|byte| byte.is_ascii_digit())
        .count()
}

#[cfg(test)]
mod tests {
    use super::*;

    // PHP's `is_numeric()` gate: a cron field may be any of these and still validate.
    #[test]
    fn is_numeric_follows_php() {
        for accepted in ["1", " 1", "+1", "-1.5", "1e1", ".5", "1.", "\t2"] {
            assert!(is_numeric(accepted), "{accepted:?} should be numeric");
        }
        for rejected in ["", "1 ", "1e", "0x1A", "1,000", "+", "-", ".", "e1"] {
            assert!(!is_numeric(rejected), "{rejected:?} should not be numeric");
        }
    }

    // The cron library casts unsanitised prefixes with `(int)`, which keeps leading numbers
    // and saturates overflowing integers.
    #[test]
    fn int_cast_keeps_the_leading_number() {
        assert_eq!(int_cast_leading("15W"), 15);
        assert_eq!(int_cast_leading("+3W"), 3);
        assert_eq!(int_cast_leading("-3W"), -3);
        assert_eq!(int_cast_leading("1e1"), 10);
        assert_eq!(int_cast_leading("1.9"), 1);
        assert_eq!(int_cast_leading(".5W"), 0);
        assert_eq!(int_cast_leading("0x1A"), 0);
        assert_eq!(int_cast_leading("W"), 0);
        assert_eq!(int_cast_leading("1e400"), 0);
        assert_eq!(int_cast_leading("9223372036854775808"), i64::MAX);
    }

    // `FILTER_VALIDATE_INT` on a cron step: no leading zeros, whitespace tolerated, zero
    // comes back as `Some(0)` so the caller can reject it like PHP's falsy check does.
    #[test]
    fn validate_int_follows_php() {
        assert_eq!(validate_int(" 2"), Some(2));
        assert_eq!(validate_int("2 "), Some(2));
        assert_eq!(validate_int("+2"), Some(2));
        assert_eq!(validate_int("-0"), Some(0));
        assert_eq!(validate_int("007"), None);
        assert_eq!(validate_int("1e1"), None);
        assert_eq!(validate_int("9223372036854775808"), None);
        assert_eq!(validate_int(""), None);
    }

    // `sort()` under `SORT_REGULAR` orders numeric strings by value, so "10" sorts after "9".
    #[test]
    fn compare_orders_numeric_strings_by_value() {
        assert_eq!(compare("10", "9"), Ordering::Greater);
        assert_eq!(compare("9", "10"), Ordering::Less);
        assert_eq!(compare("1", "1.0"), Ordering::Equal);
        assert_eq!(compare("5L", "5#2"), Ordering::Greater);
    }
}
