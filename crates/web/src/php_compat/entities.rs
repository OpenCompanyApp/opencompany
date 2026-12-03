//! PHP's `html_entity_decode($text, ENT_QUOTES | ENT_HTML5, 'UTF-8')`.
//!
//! The HTML extractor applies this function to text that the parser already
//! decoded once, so pages that show escaped markup (`&amp;lt;`) come out
//! double-decoded. That is PHP's behaviour and the port keeps it, which makes
//! the decoder itself part of the extraction contract:
//!
//! * a named reference is only decoded when it ends in a semicolon (`&copy`
//!   stays, `&copy;` becomes `©`), and the name is case-sensitive apart from
//!   the uppercase HTML 4 spellings that the HTML table also lists;
//! * a numeric reference is decoded only when PHP considers the code point
//!   allowed: no C0 controls beyond tab, line feed and form feed, no carriage
//!   return, nothing in `0x7F..=0x9F`, no surrogates, and no noncharacters;
//! * anything that does not parse is left exactly as written.

use super::entities_table::NAMED;

/// Longest `&name;` PHP searches for, including the semicolon
/// (`LONGEST_ENTITY_LENGTH + 1`).
const MAX_NAME_SPAN: usize = 32;

/// Decodes every character reference PHP would decode.
pub fn html_entity_decode(text: &str) -> String {
    if !text.contains('&') {
        return text.to_owned();
    }

    let bytes = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut copied = 0;

    for (ampersand, _) in bytes.iter().enumerate().filter(|(_, byte)| **byte == b'&') {
        if ampersand < copied {
            continue;
        }
        // Fewer than four bytes from here cannot hold any reference.
        if bytes.len() - ampersand < 4 {
            break;
        }
        let Some((replacement, end)) = decode_at(bytes, ampersand) else {
            continue;
        };
        out.push_str(&text[copied..ampersand]);
        match replacement {
            Replacement::Named(text) => out.push_str(text),
            Replacement::Char(code) => out.push(char::from_u32(code).unwrap_or('\u{FFFD}')),
        }
        copied = end;
    }

    out.push_str(&text[copied..]);
    out
}

enum Replacement<'a> {
    Named(&'a str),
    Char(u32),
}

/// The reference starting at `bytes[ampersand]`, if it is one PHP decodes.
fn decode_at(bytes: &[u8], ampersand: usize) -> Option<(Replacement<'_>, usize)> {
    let after = &bytes[ampersand + 1..];

    if after.first() == Some(&b'#') {
        let hexadecimal = matches!(after.get(1), Some(b'x' | b'X'));
        let digits = &after[if hexadecimal { 2 } else { 1 }..];
        let is_digit = |byte: u8| {
            if hexadecimal {
                byte.is_ascii_hexdigit()
            } else {
                byte.is_ascii_digit()
            }
        };
        let length = digits.iter().take_while(|byte| is_digit(**byte)).count();
        // strtol finds no digits: not a reference.
        if length == 0 || digits.get(length) != Some(&b';') {
            return None;
        }
        let value = parse_integer(&digits[..length], hexadecimal)?;
        if !code_point_allowed(value) {
            return None;
        }
        return Some((
            Replacement::Char(value),
            ampersand + 1 + if hexadecimal { 2 } else { 1 } + length + 1,
        ));
    }

    // The semicolon must appear within the longest name PHP knows.
    let span = after.len().min(MAX_NAME_SPAN);
    let name_length = after[..span].iter().position(|byte| *byte == b';')?;
    if name_length == 0 {
        return None;
    }

    let mut key = [0u8; MAX_NAME_SPAN + 1];
    key[0] = b'&';
    key[1..1 + name_length].copy_from_slice(&after[..name_length]);
    key[1 + name_length] = b';';
    let key = &key[..name_length + 2];

    let index = NAMED
        .binary_search_by(|(name, _)| name.as_bytes().cmp(key))
        .ok()?;
    let (_, replacement) = NAMED[index];

    Some((Replacement::Named(replacement), ampersand + name_length + 2))
}

/// `strtol` in base 10 or 16 on a run of ASCII digits, failing on overflow
/// past `u32` (PHP keeps going to `LONG_MAX` and rejects the value later).
fn parse_integer(digits: &[u8], hexadecimal: bool) -> Option<u32> {
    let mut value: u64 = 0;
    for digit in digits {
        let digit = if hexadecimal {
            match digit {
                b'0'..=b'9' => digit - b'0',
                b'a'..=b'f' => digit - b'a' + 10,
                _ => digit - b'A' + 10,
            }
        } else {
            digit - b'0'
        } as u64;
        value = value.checked_mul(if hexadecimal { 16 } else { 10 })?;
        value = value.checked_add(digit)?;
        // Anything above the Unicode range fails the same way; stop early so a
        // long digit run cannot overflow the accumulator.
        if value > 0x10FFFF {
            return None;
        }
    }
    Some(value as u32)
}

/// PHP's `unicode_cp_is_allowed` for an HTML 5 document, plus its extra rule
/// that a numeric carriage return is never decoded.
fn code_point_allowed(code: u32) -> bool {
    if code == 0x0D {
        return false;
    }
    (0x20..=0x7E).contains(&code)
        || ((0x09..=0x0D).contains(&code) && code != 0x0B)
        || (0xA0..=0xD7FF).contains(&code)
        || ((0xE000..=0x10FFFF).contains(&code)
            && (code & 0xFFFF) < 0xFFFE
            && !(0xFDD0..=0xFDEF).contains(&code))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requires_semicolons_and_allows_only_php_code_points() {
        assert_eq!(html_entity_decode("&amp &copy &nbsp"), "&amp &copy &nbsp");
        assert_eq!(html_entity_decode("&amp;&COPY;&apos;&not;"), "&©'¬");
        assert_eq!(html_entity_decode("&#65;&#x41;&#039;"), "AA'");
        assert_eq!(
            html_entity_decode("&#0;&#13;&#127;&#xD800;&#xFFFE;"),
            "&#0;&#13;&#127;&#xD800;&#xFFFE;"
        );
        assert_eq!(html_entity_decode("&#9;&#10;&#12;"), "\t\n\u{0C}");
        // Shorter than four bytes is copied as-is.
        assert_eq!(html_entity_decode("&#6"), "&#6");
        assert_eq!(html_entity_decode("a&b"), "a&b");
    }
}
