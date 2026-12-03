//! PHP's `strip_tags()` without allowed tags.
//!
//! The plain-text rendering of a fetched page runs markdown through
//! `strip_tags`, and PHP's stripper is a small state machine with opinions:
//! `<` followed by whitespace is literal text, quotes inside a tag hide `>`,
//! nesting counts (`a<<b>>c`), `<!` declarations end at `>` unless they are
//! `<!--` comments (which end at `-->`), `<?` blocks balance parentheses and
//! end at `?>`, and a DOCTYPE spelled out in a declaration switches back to tag
//! mode. The agent tool's text output was recorded against it, so the port is
//! the same machine, statement for statement.

/// Removes every HTML and PHP tag from `html`, as PHP's `strip_tags` does.
pub fn strip_tags(html: &str) -> String {
    let buf = html.as_bytes();
    let end = buf.len();
    let mut out = Vec::with_capacity(buf.len());

    let (mut state, mut depth, mut in_quote, mut is_xml) = (0u8, 0usize, 0u8, false);
    // `lc` is the last significant character the PHP machine remembers.
    let (mut lc, mut bracket) = (0u8, 0i32);
    let mut p = 0usize;

    macro_rules! byte_at {
        ($index:expr) => {
            buf.get($index).copied().unwrap_or(0)
        };
    }
    let is_space = |index: usize| {
        matches!(
            byte_at!(index),
            b' ' | b'\t' | b'\n' | b'\r' | b'\x0B' | b'\x0C'
        )
    };

    while p < end {
        let c = byte_at!(p);

        match state {
            0 => match c {
                0 => {}
                b'<' if in_quote != 0 => {}
                b'<' if is_space(p + 1) => out.push(c),
                b'<' => {
                    lc = b'<';
                    state = 1;
                    p += 1;
                    continue;
                }
                b'>' => {
                    if depth != 0 {
                        depth -= 1;
                    } else if in_quote == 0 {
                        out.push(c);
                    }
                }
                _ => out.push(c),
            },
            1 => {
                match c {
                    0 => {}
                    b'<' if in_quote != 0 => {}
                    b'<' if is_space(p + 1) => {}
                    b'<' => depth += 1,
                    b'>' if depth != 0 => depth -= 1,
                    b'>' if in_quote != 0 => {}
                    b'>' => {
                        lc = b'>';
                        if is_xml && p >= 1 && byte_at!(p - 1) == b'-' {
                            // state_1 stays for `<!-- ... --!>` style endings
                        } else {
                            in_quote = 0;
                            state = 0;
                            is_xml = false;
                            p += 1;
                            continue;
                        }
                    }
                    b'"' | b'\'' if p != 0 && (in_quote == 0 || c == in_quote) => {
                        in_quote = if in_quote != 0 { 0 } else { c };
                    }
                    b'!' if p >= 1 && byte_at!(p - 1) == b'<' => {
                        state = 3;
                        lc = c;
                        p += 1;
                        continue;
                    }
                    b'?' if p >= 1 && byte_at!(p - 1) == b'<' => {
                        bracket = 0;
                        state = 2;
                        p += 1;
                        continue;
                    }
                    _ => {}
                }
            }
            2 => match c {
                b'(' if lc != b'"' && lc != b'\'' => {
                    lc = b'(';
                    bracket += 1;
                }
                b')' if lc != b'"' && lc != b'\'' => {
                    lc = b')';
                    bracket -= 1;
                }
                b'>' if depth != 0 => depth -= 1,
                b'>' if in_quote != 0 => {}
                b'>' if bracket == 0 && p >= 1 && lc != b'"' && byte_at!(p - 1) == b'?' => {
                    in_quote = 0;
                    state = 0;
                    p += 1;
                    continue;
                }
                b'"' | b'\'' if p >= 1 && byte_at!(p - 1) != b'\\' => {
                    if lc == c {
                        lc = 0;
                    } else if lc != b'\\' {
                        lc = c;
                    }
                    if p != 0 && (in_quote == 0 || c == in_quote) {
                        in_quote = if in_quote != 0 { 0 } else { c };
                    }
                }
                b'l' | b'L'
                    if p > 4
                        && matches!(byte_at!(p - 1), b'm' | b'M')
                        && matches!(byte_at!(p - 2), b'x' | b'X')
                        && byte_at!(p - 3) == b'?'
                        && byte_at!(p - 4) == b'<' =>
                {
                    state = 1;
                    is_xml = true;
                    p += 1;
                    continue;
                }
                _ => {}
            },
            3 => match c {
                b'>' if depth != 0 => depth -= 1,
                b'>' if in_quote != 0 => {}
                b'>' => {
                    in_quote = 0;
                    state = 0;
                    p += 1;
                    continue;
                }
                b'"' | b'\''
                    if p != 0 && byte_at!(p - 1) != b'\\' && (in_quote == 0 || c == in_quote) =>
                {
                    in_quote = if in_quote != 0 { 0 } else { c };
                }
                b'-' if p >= 2 && byte_at!(p - 1) == b'-' && byte_at!(p - 2) == b'!' => {
                    state = 4;
                    p += 1;
                    continue;
                }
                b'E' | b'e'
                    if p > 6
                        && matches!(byte_at!(p - 1), b'p' | b'P')
                        && matches!(byte_at!(p - 2), b'y' | b'Y')
                        && matches!(byte_at!(p - 3), b't' | b'T')
                        && matches!(byte_at!(p - 4), b'c' | b'C')
                        && matches!(byte_at!(p - 5), b'o' | b'O')
                        && matches!(byte_at!(p - 6), b'd' | b'D') =>
                {
                    state = 1;
                    p += 1;
                    continue;
                }
                _ => {}
            },
            _ => {
                // state_4: inside a comment, until `-->`.
                if c == b'>'
                    && in_quote == 0
                    && p >= 2
                    && byte_at!(p - 1) == b'-'
                    && byte_at!(p - 2) == b'-'
                {
                    in_quote = 0;
                    state = 0;
                    p += 1;
                    continue;
                }
            }
        }

        p += 1;
    }

    // Tags never split a multi-byte character: every byte of a tag is ASCII.
    String::from_utf8(out).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every vector is a line PHP printed through strip_tags.
    #[test]
    fn strips_like_php() {
        assert_eq!(strip_tags("a <b>bold</b> c"), "a bold c");
        assert_eq!(strip_tags("a < b > c"), "a < b > c");
        assert_eq!(strip_tags("x <3 y"), "x ");
        assert_eq!(strip_tags("<a href=\"a>b\">t</a>"), "t");
        assert_eq!(strip_tags("<!-- a -- b --> c"), " c");
        assert_eq!(strip_tags("a<<b>>c"), "ac");
        assert_eq!(strip_tags("a<b<c>d"), "a");
        assert_eq!(strip_tags("x</ p>y"), "xy");
        assert_eq!(strip_tags("<![CDATA[x]]>y"), "y");
        assert_eq!(strip_tags("<![CDATA[x"), "");
        assert_eq!(strip_tags("a <!--> b"), "a  b");
        assert_eq!(strip_tags("<https://example.com>"), "");
        assert_eq!(strip_tags("<p>a<p>b"), "ab");
        assert_eq!(strip_tags("<?x > y?>z"), "z");
        assert_eq!(strip_tags("if (a<b) { }"), "if (a");
    }
}
