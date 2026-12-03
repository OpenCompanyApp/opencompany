//! Formatting helpers for the XML this crate writes.

use std::borrow::Cow;

/// The largest value a chart plots or a tick shows in plain digits.
///
/// Beyond this a double no longer distinguishes neighbouring integers, so
/// axes, bars and labels would disagree about where a value sits.
pub(crate) const MAX_PLAIN: f64 = 1e15;

/// Escape `text` for an XML text node or attribute value.
///
/// XML 1.0 has no way to write most control characters, and a parser rejects
/// the whole document when it meets one. They are replaced rather than
/// dropped, so an agent sees that a label carried something unusable.
pub(crate) fn escape(text: &str) -> Cow<'_, str> {
    if !text.chars().any(needs_escaping) {
        return Cow::Borrowed(text);
    }
    let mut escaped = String::with_capacity(text.len() + 8);
    for ch in text.chars() {
        match ch {
            '&' => escaped.push_str("&amp;"),
            '<' => escaped.push_str("&lt;"),
            '>' => escaped.push_str("&gt;"),
            '"' => escaped.push_str("&quot;"),
            '\'' => escaped.push_str("&apos;"),
            '\t' | '\n' | '\r' => escaped.push(ch),
            other if is_xml_char(other) => escaped.push(other),
            _ => escaped.push('\u{FFFD}'),
        }
    }
    Cow::Owned(escaped)
}

fn needs_escaping(ch: char) -> bool {
    matches!(ch, '&' | '<' | '>' | '"' | '\'')
        || !(is_xml_char(ch) || matches!(ch, '\t' | '\n' | '\r'))
}

/// Whether XML 1.0 can carry the character.
fn is_xml_char(ch: char) -> bool {
    matches!(u32::from(ch), 0x20..=0xD7FF | 0xE000..=0xFFFD | 0x10000..=0x10FFFF)
}

/// `value` with at most `max_decimals` digits after the point, without
/// trailing zeros and without a negative zero.
pub(crate) fn decimal(value: f64, max_decimals: usize) -> String {
    if !value.is_finite() {
        return "0".to_owned();
    }
    let mut text = format!("{value:.precision$}", precision = max_decimals.min(12));
    if text.contains('.') {
        while text.ends_with('0') {
            text.pop();
        }
        if text.ends_with('.') {
            text.pop();
        }
    }
    if text == "-0" { "0".to_owned() } else { text }
}

/// An SVG coordinate: two decimals at most.
pub(crate) fn coordinate(value: f64) -> String {
    decimal(value, 2)
}

/// The label of a tick on an axis whose values carry `decimals` digits.
///
/// Large values are shortened with `M` and `B`, because a tick such as
/// `2500000000` would collide with its neighbours.
pub(crate) fn tick(value: f64, decimals: usize) -> String {
    let magnitude = value.abs();
    if magnitude >= 1e9 {
        short(value / 1e9, 'B')
    } else if magnitude >= 1e6 {
        short(value / 1e6, 'M')
    } else {
        decimal(value, decimals)
    }
}

/// The label of one data value, as short as it stays unambiguous.
pub(crate) fn value_label(value: f64) -> String {
    let magnitude = value.abs();
    if magnitude == 0.0 {
        "0".to_owned()
    } else if magnitude >= 1e15 {
        format!("{value:.2e}")
    } else if magnitude >= 1e9 {
        short(value / 1e9, 'B')
    } else if magnitude >= 1e6 {
        short(value / 1e6, 'M')
    } else if magnitude < 1e-3 {
        format!("{value:.2e}")
    } else {
        decimal(value, 3)
    }
}

fn short(value: f64, suffix: char) -> String {
    let mut text = decimal(value, if value.abs() < 10.0 { 2 } else { 1 });
    text.push(suffix);
    text
}

pub(crate) fn percent(fraction: f64) -> String {
    // One decimal at most: enough to tell slices apart, never `33.333%`.
    format!("{}%", decimal(fraction * 100.0, 1))
}

/// Longest line a title, a subtitle or a caption is given.
pub(crate) const MAX_TEXT_CHARS: usize = 200;

/// The text as one line of at most [`MAX_TEXT_CHARS`] characters.
///
/// SVG text has no wrapping, and a title or caption is not an essay: a line
/// break would collapse silently and a very long line would run off the
/// image. Runs of whitespace become one space.
pub(crate) fn one_line(text: &str) -> String {
    let flat = text.split_whitespace().collect::<Vec<&str>>().join(" ");
    if flat.chars().count() <= MAX_TEXT_CHARS {
        return flat;
    }
    flat.chars()
        .take(MAX_TEXT_CHARS)
        .chain(std::iter::once('…'))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    // Readers take tick and data labels literally, so they must never show a
    // floating-point artefact or a bare sign.
    #[test]
    fn numbers_print_cleanly() {
        assert_eq!(decimal(12.0, 3), "12");
        assert_eq!(decimal(0.30000000000000004, 2), "0.3");
        assert_eq!(decimal(2.5, 2), "2.5");
        assert_eq!(decimal(-0.0001, 2), "0");
        assert_eq!(decimal(f64::NAN, 2), "0");
        assert_eq!(coordinate(std::f64::consts::PI), "3.14");
        assert_eq!(coordinate(-0.0), "0");

        assert_eq!(tick(2500.0, 0), "2500");
        assert_eq!(tick(0.25, 2), "0.25");
        assert_eq!(tick(-1.5, 1), "-1.5");
        assert_eq!(tick(2_500_000.0, 0), "2.5M");
        assert_eq!(tick(3_000_000_000.0, 0), "3B");
        assert_eq!(tick(-12_000_000_000.0, 0), "-12B");

        assert_eq!(value_label(0.0), "0");
        assert_eq!(value_label(1234.5678), "1234.568");
        assert_eq!(value_label(0.5), "0.5");
        assert_eq!(value_label(1_500_000.0), "1.5M");
        assert_eq!(value_label(0.00001234), "1.23e-5");
        assert_eq!(percent(0.25), "25%");
        assert_eq!(percent(1.0 / 3.0), "33.3%");
        assert_eq!(percent(0.004), "0.4%");
    }

    // The SVG is parsed by an XML parser before it is drawn; one stray
    // control character would make the whole image unreadable.
    #[test]
    fn escapes_markup_and_strips_unwritable_characters() {
        assert_eq!(escape("plain"), "plain");
        assert_eq!(escape("a<b & \"c\">"), "a&lt;b &amp; &quot;c&quot;&gt;");
        assert_eq!(escape("it's"), "it&apos;s");
        assert_eq!(escape("tab\there\nnewline"), "tab\there\nnewline");
        assert_eq!(escape("bad\u{1}char\u{0}"), "bad\u{FFFD}char\u{FFFD}");
        assert_eq!(
            escape("ok\u{FFFD}\u{7F}\u{1F600}"),
            "ok\u{FFFD}\u{7F}\u{1F600}"
        );
    }
}
