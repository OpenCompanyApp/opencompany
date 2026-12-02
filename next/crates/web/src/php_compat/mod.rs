//! PHP string semantics the web runtime depends on.
//!
//! The web search and fetch runtime was ported from a PHP application whose
//! behaviour, for good or ill, is defined by PHP library functions: the bytes a
//! provider receives, the cache keys that survive the cutover, and the text an
//! agent sees all run through `json_encode`, `html_entity_decode`, `strip_tags`,
//! `parse_url` and friends. Replacing them with the "obvious" Rust equivalent
//! would silently change wire bytes and hashes. This module reimplements the
//! PHP semantics, each one pinned by the vectors in `tests/conformance/web/compat.json`
//! that the PHP application recorded.
//!
//! What lives here is deliberately literal. Where PHP's behaviour looks like a
//! bug (double-decoding entities, `parse_url` splitting on the last colon) the
//! port keeps it; changing behaviour is a product decision, not a porting one.

pub mod entities;
mod entities_table;
pub mod float;
pub mod json;
pub mod strings;
pub mod strip_tags;
pub mod url;
pub mod utf8;

/// PHP's `trim()`: strips spaces, tabs, newlines, carriage returns, NUL and vertical tab.
pub fn trim(value: &str) -> &str {
    value.trim_matches([' ', '\t', '\n', '\r', '\0', '\u{0B}'])
}

/// PHP's `rtrim()` with the default character list.
pub fn rtrim(value: &str) -> &str {
    value.trim_end_matches([' ', '\t', '\n', '\r', '\0', '\u{0B}'])
}

/// PHP's `ltrim()` with the default character list.
pub fn ltrim(value: &str) -> &str {
    value.trim_start_matches([' ', '\t', '\n', '\r', '\0', '\u{0B}'])
}

/// `true` for the bytes PCRE's `\s` matches in non-UTF mode, which is how the
/// PHP runtime used it: space, tab, newline, vertical tab, form feed, carriage
/// return. Unicode whitespace such as a no-break space is not matched.
pub fn is_space(byte: u8) -> bool {
    matches!(byte, b' ' | b'\t' | b'\n' | b'\x0B' | b'\x0C' | b'\r')
}

/// PHP `preg_replace('/\s+/', ' ', $text)`: runs of PCRE whitespace become one space.
pub fn collapse_whitespace(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut in_run = false;
    for ch in text.chars() {
        if ch.is_ascii() && is_space(ch as u8) {
            if !in_run {
                out.push(' ');
            }
            in_run = true;
        } else {
            out.push(ch);
            in_run = false;
        }
    }

    out
}

/// PHP `preg_replace("/[ \t]+\n/", "\n", $text)`: spaces and tabs before a newline go.
pub fn strip_spaces_before_newlines(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let spaces = |c: char| matches!(c, ' ' | '\t');
    let mut rest = text;

    while let Some(pos) = rest.find('\n') {
        let kept = rest[..pos].trim_end_matches(spaces);
        out.push_str(kept);
        out.push('\n');
        rest = &rest[pos + 1..];
    }

    out.push_str(rest);
    out
}

/// PHP `preg_replace("/\n{3,}/", "\n\n", $text)`: more than one blank line becomes one.
pub fn collapse_blank_lines(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;

    while let Some(pos) = rest.find("\n\n\n") {
        let run = rest[pos..]
            .bytes()
            .take_while(|&byte| byte == b'\n')
            .count();
        out.push_str(&rest[..pos]);
        out.push_str("\n\n");
        rest = &rest[pos + run..];
    }

    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn collapse_whitespace_merges_only_ascii_runs() {
        assert_eq!(collapse_whitespace("a \t\n b"), "a b");
        assert_eq!(collapse_whitespace("a\u{00A0}b"), "a\u{00A0}b");
        assert_eq!(collapse_whitespace("  "), " ");
        assert_eq!(collapse_whitespace(""), "");
    }

    #[test]
    fn collapse_blank_lines_keeps_at_most_two_newlines() {
        assert_eq!(collapse_blank_lines("a\n\n\n\nb"), "a\n\nb");
        assert_eq!(collapse_blank_lines("a\nb"), "a\nb");
        assert_eq!(collapse_blank_lines("\n\n\n"), "\n\n");
    }

    #[test]
    fn strip_spaces_before_newlines_keeps_interior_spaces() {
        assert_eq!(strip_spaces_before_newlines("a  \n \tb\n"), "a\n \tb\n");
        assert_eq!(strip_spaces_before_newlines("a b c"), "a b c");
    }
}
