//! PHP semantics the memory services must reproduce exactly.
//!
//! The Laravel services this crate ports lean on a handful of PHP built-ins
//! whose results are not obvious: [`str_word_count`] counts runs of ASCII
//! letters, apostrophes and hyphens, [`round`] rounds half away from zero with a floating
//! edge, and `json_encode` has its own float and string formats. The
//! conformance vectors under `tests/conformance/memory/php-semantics.json`
//! pin each of them against PHP 8.4 and 8.5.
//!
//! Everything here is pure and allocation-free unless it returns a `String`.
//! Rust strings are always valid UTF-8, so the invalid-UTF-8 handling of the
//! PHP functions has no counterpart.

use std::cmp::Ordering;

use serde_json::{Map, Number, Value};

/// Characters PHP's `trim()` strips by default: space, tab, newline,
/// carriage return, NUL and vertical tab.
const TRIM_CHARS: [char; 6] = [' ', '\t', '\n', '\r', '\0', '\x0B'];

/// ASCII bytes PCRE's `\s` matches in byte mode, and PHP's numeric parsers
/// accept as whitespace.
const SPACE_BYTES: [u8; 6] = [b' ', b'\t', b'\n', b'\r', 0x0B, 0x0C];

/// Strips the characters PHP's `trim()` strips, from both ends.
pub fn trim(text: &str) -> &str {
    text.trim_matches(|c: char| TRIM_CHARS.contains(&c))
}

/// PHP's `str_word_count($text)` with no format argument.
///
/// A word is a maximal run of ASCII letters, apostrophes and hyphens, so
/// `x'y'z`, `e-mail` and a lone `-` each count as one word. Two exceptions
/// come from PHP's scanner: a `'` or `-` as the very first character of the
/// text is skipped, and a `-` as the very last character is ignored, which is
/// why `--` has no words while `- - -` has one. Every other byte, including
/// all non-ASCII bytes, separates words.
pub fn str_word_count(text: &str) -> i64 {
    count_words(std::iter::once(text.as_bytes()))
}

/// Counts words across several byte strings as if they were concatenated.
pub(crate) fn count_words<'a>(parts: impl IntoIterator<Item = &'a [u8]>) -> i64 {
    let parts: Vec<&[u8]> = parts.into_iter().collect();
    let total: usize = parts.iter().map(|part| part.len()).sum();
    // The first character cannot be `'` or `-`, the last cannot be `-`.
    let skip_first = parts
        .iter()
        .copied()
        .flatten()
        .next()
        .is_some_and(|byte| *byte == b'\'' || *byte == b'-');
    let drop_last = parts.iter().copied().flatten().next_back() == Some(&b'-');
    let mut words = 0i64;
    let mut in_word = false;
    for (index, &byte) in parts.iter().copied().flatten().enumerate() {
        let excluded = (index == 0 && skip_first) || (index + 1 == total && drop_last);
        let word_byte = !excluded && (byte.is_ascii_alphabetic() || byte == b'\'' || byte == b'-');
        if word_byte {
            if !in_word {
                words += 1;
            }
            in_word = true;
        } else {
            in_word = false;
        }
    }
    words
}

/// PHP's `empty()` for strings: only the empty string and `"0"` are empty.
pub(crate) fn is_empty(text: &str) -> bool {
    text.is_empty() || text == "0"
}

/// PHP's `round($value)` (zero places, half away from zero) as implemented
/// since PHP 8.4.
///
/// Values that are already integers, including negative zero, are returned
/// unchanged. Otherwise the integral part toward zero is increased by one in
/// the direction away from zero as soon as the magnitude reaches the
/// floating edge `integral ± 0.5`.
pub fn round(value: f64) -> f64 {
    if !value.is_finite() || value == 0.0 || value == value.trunc() {
        return value;
    }
    let integral = if value >= 0.0 {
        value.floor()
    } else {
        value.ceil()
    };
    if integral.abs() >= 1e16 {
        return value;
    }
    let edge = (integral + 0.5_f64.copysign(integral)).abs();
    if value.abs() >= edge {
        integral + 1.0_f64.copysign(integral)
    } else {
        integral
    }
}

/// PHP's `levenshtein($a, $b)` over bytes.
pub fn levenshtein(a: &str, b: &str) -> usize {
    let (a, b) = (a.as_bytes(), b.as_bytes());
    if a.is_empty() {
        return b.len();
    }
    if b.is_empty() {
        return a.len();
    }
    let mut previous: Vec<usize> = (0..=b.len()).collect();
    let mut current = vec![0usize; b.len() + 1];
    for (i, &ca) in a.iter().enumerate() {
        current[0] = i + 1;
        for (j, &cb) in b.iter().enumerate() {
            let substitution = previous[j] + usize::from(ca != cb);
            current[j + 1] = substitution.min(previous[j + 1] + 1).min(current[j] + 1);
        }
        std::mem::swap(&mut previous, &mut current);
    }
    previous[b.len()]
}

/// PHP's `strtolower()`: ASCII only, other bytes are left untouched.
pub(crate) fn to_lower_ascii(text: &str) -> String {
    text.chars().map(|c| c.to_ascii_lowercase()).collect()
}

/// Cuts a string to at most `max_bytes` bytes without splitting a character,
/// like `mb_strcut($text, 0, $max_bytes, 'UTF-8')`.
pub(crate) fn mb_strcut(text: &str, max_bytes: usize) -> &str {
    if max_bytes >= text.len() {
        return text;
    }
    let mut end = max_bytes;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

/// Replaces every run of ASCII whitespace with one space, like
/// `preg_replace('/\s+/', ' ', $text)`.
pub(crate) fn collapse_whitespace(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut in_space = false;
    for ch in text.chars() {
        if ch.is_ascii() && SPACE_BYTES.contains(&(ch as u8)) {
            if !in_space {
                out.push(' ');
                in_space = true;
            }
        } else {
            out.push(ch);
            in_space = false;
        }
    }
    out
}

/// Replaces every byte outside `[a-zA-Z0-9_-]` with `_`, like
/// `preg_replace('/[^a-zA-Z0-9_-]/', '_', $text)`. Each byte of a multibyte
/// character becomes its own underscore.
pub(crate) fn replace_unsafe_bytes(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for &byte in text.as_bytes() {
        if byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-' {
            out.push(byte as char);
        } else {
            out.push('_');
        }
    }
    out
}

/// Lowercase hexadecimal form of a byte slice, as PHP's `md5()` returns it.
pub(crate) fn md5_hex(bytes: &[u8]) -> String {
    let digest = <md5::Md5 as md5::Digest>::digest(bytes);
    let mut out = String::with_capacity(32);
    for byte in digest {
        push_hex_byte(&mut out, byte);
    }
    out
}

fn push_hex_byte(out: &mut String, byte: u8) {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    out.push(HEX[(byte >> 4) as usize] as char);
    out.push(HEX[(byte & 0x0f) as usize] as char);
}

/// Which PHP JSON flags an encoding mimics.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum JsonStyle {
    /// Plain `json_encode()`: slashes, non-ASCII characters and the line
    /// separators U+2028 and U+2029 are escaped.
    Escaped,
    /// `JSON_UNESCAPED_SLASHES | JSON_UNESCAPED_UNICODE`: only the line
    /// separators stay escaped.
    Unescaped,
}

/// Encodes a JSON value the way PHP's `json_encode()` does for the decoded
/// PHP value it stands for.
///
/// Objects whose keys are `"0"`..`"n-1"` in that order, and empty objects,
/// encode as lists because PHP decodes them to lists. Numbers print the way
/// PHP prints them: integers as digits, floats in the shortest round-trip
/// form, with scientific notation outside `1e-4..=1e16`.
pub fn json_encode(value: &Value, style: JsonStyle) -> String {
    let mut out = String::new();
    encode_value(value, style, &mut out);
    out
}

/// Encodes sorted argument keys and their values as one PHP array.
pub(crate) fn encode_entries<'a>(
    entries: impl IntoIterator<Item = (&'a str, &'a Value)>,
    style: JsonStyle,
    out: &mut String,
) {
    let entries: Vec<(&str, &Value)> = entries.into_iter().collect();
    let is_list = entries
        .iter()
        .enumerate()
        .all(|(index, (key, _))| *key == index.to_string());
    out.push(if is_list { '[' } else { '{' });
    for (position, (key, value)) in entries.iter().enumerate() {
        if position > 0 {
            out.push(',');
        }
        if !is_list {
            encode_string(key, style, out);
            out.push(':');
        }
        encode_value(value, style, out);
    }
    out.push(if is_list { ']' } else { '}' });
}

fn encode_value(value: &Value, style: JsonStyle, out: &mut String) {
    match value {
        Value::Null => out.push_str("null"),
        Value::Bool(true) => out.push_str("true"),
        Value::Bool(false) => out.push_str("false"),
        Value::Number(number) => out.push_str(&format_number(number)),
        Value::String(text) => encode_string(text, style, out),
        Value::Array(items) => {
            out.push('[');
            for (position, item) in items.iter().enumerate() {
                if position > 0 {
                    out.push(',');
                }
                encode_value(item, style, out);
            }
            out.push(']');
        }
        Value::Object(map) => {
            if map.is_empty() {
                // PHP decodes `{}` to an empty array, which encodes as `[]`.
                out.push_str("[]");
            } else {
                encode_entries(
                    map.iter().map(|(key, value)| (key.as_str(), value)),
                    style,
                    out,
                );
            }
        }
    }
}

/// Formats a JSON number as PHP prints the integer or float it decodes to.
pub fn format_number(number: &Number) -> String {
    // PHP integers are signed 64-bit; anything wider decodes to a float.
    if let Some(integer) = number.as_i64() {
        return integer.to_string();
    }
    number
        .as_f64()
        .map(format_float)
        .unwrap_or_else(|| number.to_string())
}

/// Formats a finite float the way PHP's `json_encode()` and `(string)` casts
/// print it.
///
/// The shortest round-trip digits come from Rust's own formatter; PHP's
/// `zend_gcvt` then chooses fixed notation for magnitudes in `1e-4..=1e16`
/// and `d.dddE±e` notation outside it, without a fraction for integral
/// values in fixed notation.
pub fn format_float(value: f64) -> String {
    if value == 0.0 {
        return if value.is_sign_negative() { "-0" } else { "0" }.to_owned();
    }
    let scientific = format!("{:e}", value.abs());
    let (digits, exponent) = match scientific.split_once('e') {
        Some(pair) => pair,
        None => return scientific,
    };
    let digits: String = digits.chars().filter(|c| *c != '.').collect();
    let decpt = exponent.parse::<i32>().unwrap_or(0) + 1;
    let mut out = String::with_capacity(digits.len() + 8);
    if value.is_sign_negative() {
        out.push('-');
    }
    if !(-3..=17).contains(&decpt) {
        out.push_str(&digits[..1]);
        out.push('.');
        if digits.len() == 1 {
            out.push('0');
        } else {
            out.push_str(&digits[1..]);
        }
        out.push('e');
        out.push(if decpt > 1 { '+' } else { '-' });
        out.push_str((decpt - 1).unsigned_abs().to_string().as_str());
    } else if decpt <= 0 {
        out.push_str("0.");
        out.extend(std::iter::repeat_n('0', -(decpt as i64) as usize));
        out.push_str(&digits);
    } else if decpt as usize >= digits.len() {
        out.push_str(&digits);
        out.extend(std::iter::repeat_n('0', decpt as usize - digits.len()));
    } else {
        out.push_str(&digits[..decpt as usize]);
        out.push('.');
        out.push_str(&digits[decpt as usize..]);
    }
    out
}

fn encode_string(text: &str, style: JsonStyle, out: &mut String) {
    out.push('"');
    for ch in text.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '/' if style == JsonStyle::Escaped => out.push_str("\\/"),
            '\u{8}' => out.push_str("\\b"),
            '\u{c}' => out.push_str("\\f"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{2028}' => out.push_str("\\u2028"),
            '\u{2029}' => out.push_str("\\u2029"),
            c if (c as u32) < 0x20 => push_unicode_escape(out, c as u32 as u16),
            c if style == JsonStyle::Escaped && (c as u32) > 0x7f => {
                let mut units = [0u16; 2];
                let len = c.len_utf16();
                c.encode_utf16(&mut units);
                for unit in &units[..len] {
                    push_unicode_escape(out, *unit);
                }
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

fn push_unicode_escape(out: &mut String, unit: u16) {
    out.push_str("\\u");
    for shift in [12, 8, 4, 0] {
        out.push(char::from_digit(u32::from(unit >> shift) & 0x0f, 16).unwrap_or('0'));
    }
}

/// Sorts the keys of a JSON object like PHP's `ksort()` on the decoded array.
///
/// JSON keys that are canonical non-negative integers decode to integer keys;
/// everything else stays a string key. Two integer keys compare numerically,
/// two string keys compare numerically when both are numeric strings and as
/// bytes otherwise, and an integer key compares with a string key by the
/// string's numeric value, or as the decimal text of the integer otherwise.
/// Equal keys keep their insertion order. PHP's comparison is not transitive
/// for every mixture of numeric and non-numeric keys, so this uses the same
/// stable insertion sort PHP uses for arrays of up to sixteen keys instead of
/// a sort that requires a total order.
pub fn ksort(map: &Map<String, Value>) -> Vec<(&str, &Value)> {
    let mut entries: Vec<(&str, &Value)> = map
        .iter()
        .map(|(key, value)| (key.as_str(), value))
        .collect();
    for index in 1..entries.len() {
        let mut current = index;
        while current > 0
            && compare_keys(entries[current - 1].0, entries[current].0) == Ordering::Greater
        {
            entries.swap(current - 1, current);
            current -= 1;
        }
    }
    entries
}

/// Whether `json_decode()` turns this object key into an integer array key.
fn is_index_key(key: &str) -> bool {
    let bytes = key.as_bytes();
    let canonical = match bytes.first() {
        Some(b'0') => bytes.len() == 1,
        Some(b'1'..=b'9') => true,
        _ => false,
    };
    canonical && bytes.iter().all(u8::is_ascii_digit) && key.parse::<u64>().is_ok()
}

fn compare_keys(left: &str, right: &str) -> Ordering {
    match (is_index_key(left), is_index_key(right)) {
        (true, true) => match (left.parse::<u64>(), right.parse::<u64>()) {
            (Ok(a), Ok(b)) => a.cmp(&b),
            _ => Ordering::Equal,
        },
        (true, false) => compare_long_to_string(left, right),
        (false, true) => compare_long_to_string(right, left).reverse(),
        (false, false) => smart_strcmp(left, right),
    }
}

/// `compare_long_to_string()`: a numeric string compares by value, anything
/// else against the decimal text of the integer.
fn compare_long_to_string(integer: &str, text: &str) -> Ordering {
    let value: i128 = integer.parse().unwrap_or(i128::MAX);
    match numeric_string(text) {
        Some(Numeric::Long(other)) => value.cmp(&i128::from(other)),
        Some(Numeric::Double { overflow, .. }) if overflow != 0 => sign_order(-overflow),
        Some(Numeric::Double { value: other, .. }) => partial_cmp(value as f64, other),
        None => integer.as_bytes().cmp(text.as_bytes()),
    }
}

/// `zendi_smart_strcmp()`: two numeric strings compare by value, anything
/// else as bytes.
fn smart_strcmp(left: &str, right: &str) -> Ordering {
    use Numeric::Double;
    match (numeric_string(left), numeric_string(right)) {
        // PHP falls back to a byte comparison when an overflow or an infinity
        // made the float comparison lose the distinction between the two.
        (
            Some(Double {
                value: a,
                overflow: first,
            }),
            Some(Double {
                value: b,
                overflow: second,
            }),
        ) if a == b && (first != 0 && first == second || a.is_infinite()) => {
            left.as_bytes().cmp(right.as_bytes())
        }
        (Some(a), Some(b)) => a.compare(b),
        _ => left.as_bytes().cmp(right.as_bytes()),
    }
}

fn partial_cmp(a: f64, b: f64) -> Ordering {
    a.partial_cmp(&b).unwrap_or(Ordering::Equal)
}

fn sign_order(sign: i8) -> Ordering {
    if sign > 0 {
        Ordering::Greater
    } else {
        Ordering::Less
    }
}

/// The PHP value of a numeric string, as `_is_numeric_string_ex()` classifies it.
enum Numeric {
    /// An integer that fits PHP's integer type.
    Long(i64),
    /// A float. `overflow` is `1` or `-1` for an integer too large for PHP's
    /// integer type, by its sign, and `0` for every other float.
    Double { value: f64, overflow: i8 },
}

impl Numeric {
    /// Orders two values as `zend_compare()` does.
    fn compare(self, other: Numeric) -> Ordering {
        use Numeric::{Double, Long};
        match (self, other) {
            (Long(a), Long(b)) => a.cmp(&b),
            // An overflowing integer string lies beyond every integer of the same sign.
            (Long(_), Double { overflow, .. }) if overflow != 0 => sign_order(-overflow),
            (Double { overflow, .. }, Long(_)) if overflow != 0 => sign_order(overflow),
            (Long(a), Double { value, .. }) => partial_cmp(a as f64, value),
            (Double { value, .. }, Long(b)) => partial_cmp(value, b as f64),
            (Double { value: a, .. }, Double { value: b, .. }) => partial_cmp(a, b),
        }
    }
}

/// PHP's largest integer, and the magnitude of its most negative one.
const LONG_MAX: u128 = 9_223_372_036_854_775_807;
const LONG_MIN_MAGNITUDE: u128 = 9_223_372_036_854_775_808;

/// Parses a numeric string: optional whitespace, a sign, decimal digits with
/// an optional fraction and exponent, optional trailing whitespace.
fn numeric_string(text: &str) -> Option<Numeric> {
    let bytes = text.as_bytes();
    let mut position = 0;
    while bytes
        .get(position)
        .is_some_and(|byte| SPACE_BYTES.contains(byte))
    {
        position += 1;
    }
    let negative = match bytes.get(position) {
        Some(b'-') => {
            position += 1;
            true
        }
        Some(b'+') => {
            position += 1;
            false
        }
        _ => false,
    };
    // Count leading zeros as digits so strings such as "00" are numeric.
    let mut magnitude: u128 = 0;
    let mut integer_digits = 0usize;
    let mut fraction_digits = 0usize;
    while bytes.get(position).is_some_and(u8::is_ascii_digit) {
        magnitude = magnitude
            .saturating_mul(10)
            .saturating_add(u128::from(bytes[position] - b'0'));
        integer_digits += 1;
        position += 1;
    }
    let has_point = bytes.get(position) == Some(&b'.');
    if has_point {
        position += 1;
        while bytes.get(position).is_some_and(u8::is_ascii_digit) {
            position += 1;
            fraction_digits += 1;
        }
    }
    let mut has_exponent = false;
    if matches!(bytes.get(position), Some(b'e' | b'E')) {
        let mut exponent = position + 1;
        if matches!(bytes.get(exponent), Some(b'+' | b'-')) {
            exponent += 1;
        }
        if bytes.get(exponent).is_some_and(u8::is_ascii_digit) {
            has_exponent = true;
            position = exponent;
            while bytes.get(position).is_some_and(u8::is_ascii_digit) {
                position += 1;
            }
        }
    }
    if integer_digits == 0 && fraction_digits == 0 {
        return None;
    }
    while bytes
        .get(position)
        .is_some_and(|byte| SPACE_BYTES.contains(byte))
    {
        position += 1;
    }
    if position != bytes.len() {
        return None;
    }
    // The most negative integer has no positive counterpart in i64, so the
    // sign is applied in i128.
    let as_long = || {
        Some(Numeric::Long(if negative {
            -(magnitude as i128) as i64
        } else {
            magnitude as i64
        }))
    };
    let as_float = |overflow: i8| {
        let value = text
            .trim_matches(|c: char| SPACE_BYTES.contains(&(c as u8)))
            .parse::<f64>()
            .ok()?;
        Some(Numeric::Double { value, overflow })
    };
    if has_point || has_exponent {
        as_float(0)
    } else if magnitude
        <= if negative {
            LONG_MIN_MAGNITUDE
        } else {
            LONG_MAX
        }
    {
        as_long()
    } else {
        as_float(if negative { -1 } else { 1 })
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn word_count_follows_php() {
        assert_eq!(str_word_count("hello world"), 2);
        assert_eq!(str_word_count("it's e-mail co-op"), 3);
        // Only ASCII letters, apostrophes and hyphens form words; runs of
        // them count, with PHP's first and last character exceptions.
        assert_eq!(str_word_count("-- '' abc123def 你好"), 4);
        assert_eq!(str_word_count("- - -"), 1);
        assert_eq!(str_word_count("--ab"), 1);
        assert_eq!(str_word_count("a--"), 1);
        assert_eq!(str_word_count("- none"), 1);
        assert_eq!(str_word_count("## A\n- none\n## B\n- x"), 6);
        assert_eq!(str_word_count("café au lait"), 3);
        assert_eq!(str_word_count(""), 0);
        assert_eq!(count_words([b"- -".as_slice(), b" -"]), 1);
    }

    #[test]
    fn round_matches_php_84() {
        // Half away from zero, with the floating edge computed on the integral part.
        assert_eq!(round(12.5), 13.0);
        assert_eq!(round(-12.5), -13.0);
        assert_eq!(round(12.499999999999998), 12.0);
        assert_eq!(round(0.49999999999999994), 0.0);
        assert_eq!(round(0.285 * 100.0), 28.0);
        assert_eq!(round(-0.0), -0.0);
        assert_eq!(round(4503599627370496.0), 4503599627370496.0);
    }

    #[test]
    fn levenshtein_counts_byte_edits() {
        assert_eq!(levenshtein("kitten", "sitting"), 3);
        assert_eq!(levenshtein("é", "e"), 2);
        assert_eq!(levenshtein("", "abc"), 3);
    }

    #[test]
    fn floats_print_like_php() {
        assert_eq!(format_float(1.0), "1");
        assert_eq!(format_float(-0.0), "-0");
        assert_eq!(format_float(1e-4), "0.0001");
        assert_eq!(format_float(1e-5), "1.0e-5");
        assert_eq!(format_float(1e16), "10000000000000000");
        assert_eq!(format_float(1e17), "1.0e+17");
        assert_eq!(format_float(0.1 + 0.2), "0.30000000000000004");
        assert_eq!(format_float(-2.5e-8), "-2.5e-8");
    }

    #[test]
    fn json_matches_php_flags() {
        let value = serde_json::json!({"a/b": ["é", "\u{2028}", "x"]});
        assert_eq!(
            json_encode(&value, JsonStyle::Escaped),
            r#"{"a\/b":["\u00e9","\u2028","x"]}"#
        );
        assert_eq!(
            json_encode(&value, JsonStyle::Unescaped),
            r#"{"a/b":["é","\u2028","x"]}"#
        );
        let list = serde_json::json!({"0": "a", "1": "b"});
        assert_eq!(json_encode(&list, JsonStyle::Unescaped), r#"["a","b"]"#);
        assert_eq!(
            json_encode(&serde_json::json!({}), JsonStyle::Unescaped),
            "[]"
        );
    }
}
