//! PHP's `parse_url` host extraction, `FILTER_VALIDATE_URL` and query-string encoders.
//!
//! Every place the PHP runtime asked "which host is this URL?" it asked
//! `parse_url`, a lenient parser that is not a URL parser at all: it splits the
//! authority on the *last* `@` and the *last` `:`, refuses a port outside
//! `0..=65535`, and treats `mailto:` as a path. Workspace domain policy, result
//! filtering and `source` labels were all recorded against it, so the port is
//! the same scanner. `FILTER_VALIDATE_URL` is what the Z.AI adapter uses to
//! drop fabricated links from model output.

use serde_json::Value;

use super::strings;

/// The parts of a URL the web runtime reads. `None` for the whole value means
/// PHP's `parse_url` returned `false` (a port it rejects, or no host at all).
#[derive(Debug, Default, PartialEq, Eq)]
pub struct ParsedUrl {
    /// Scheme, when present.
    pub scheme: Option<String>,
    /// Host as parsed by PHP.
    pub host: Option<String>,
    /// Optional URL username.
    pub user: Option<String>,
    /// Optional embedded password.
    pub password: Option<String>,
}

/// PHP `parse_url($url, PHP_URL_HOST)`: the host; an empty string when the URL
/// has no host or does not parse (both print the same in PHP).
pub fn parse_url_host(url: &str) -> Option<String> {
    parse(url).and_then(|parsed| parsed.host)
}

/// `php_url_parse_ex2`, reduced to the components the runtime reads. Control
/// characters PHP replaces with `_` are replaced here too.
pub fn parse(url: &str) -> Option<ParsedUrl> {
    let b = url.as_bytes();
    let end = b.len();
    let mut s = 0usize;
    let mut scheme: Option<String> = None;
    let mut has_port = false;

    // Where the C function jumps after the scheme: `parse_host` or `just_path`.
    let colon = b.iter().position(|byte| *byte == b':');
    let mut next = if let Some(e) = colon.filter(|e| *e != 0) {
        let legal = b[..e]
            .iter()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'+' | b'.' | b'-'));
        if !legal {
            if e + 1 < end && e < strcspn(b, 0, b"?#") {
                Step::Port(e)
            } else if end > 1 && b[0] == b'/' && b[1] == b'/' {
                s = 2;
                Step::Host
            } else {
                Step::Path
            }
        } else if e + 1 == end {
            // Only a scheme is available.
            return Some(ParsedUrl {
                scheme: Some(clean(&url[..e])),
                ..ParsedUrl::default()
            });
        } else if b[e + 1] != b'/' {
            // `host:80`-style input is an authority with a port, not a path.
            let mut digits = e + 1;
            while digits < end && b[digits].is_ascii_digit() {
                digits += 1;
            }
            if (digits == end || b[digits] == b'/') && digits - e < 7 {
                Step::Port(e)
            } else {
                scheme = Some(clean(&url[..e]));
                Step::Path
            }
        } else {
            scheme = Some(clean(&url[..e]));
            if e + 2 < end && b[e + 2] == b'/' {
                s = e + 3;
                let is_file = scheme
                    .as_deref()
                    .is_some_and(|name| name.eq_ignore_ascii_case("file"));
                if is_file && e + 3 < end && b[e + 3] == b'/' {
                    // file:///c:/... keeps a drive letter; either way there is no host.
                    Step::Path
                } else {
                    Step::Host
                }
            } else {
                Step::Path
            }
        }
    } else if colon == Some(0) {
        Step::Port(0)
    } else if end > 1 && b[0] == b'/' && b[1] == b'/' {
        s = 2;
        Step::Host
    } else {
        Step::Path
    };

    if let Step::Port(e) = next {
        // Up to five digits after the colon name a port when they run to the
        // end of the input or to a slash.
        let from = e + 1;
        let mut digits = from;
        while digits < end && digits - from < 6 && b[digits].is_ascii_digit() {
            digits += 1;
        }
        let length = digits - from;
        if length > 0 && length < 6 && (digits == end || b[digits] == b'/') {
            let port = url[from..digits].parse::<u32>().ok()?;
            if port > 65535 {
                return None;
            }
            has_port = true;
            if end > 1 && b[0] == b'/' && b[1] == b'/' {
                s = 2;
            }
        } else if digits == from && digits == end {
            // A colon and nothing after it.
            return None;
        } else if end > 1 && b[0] == b'/' && b[1] == b'/' {
            s = 2;
        } else {
            next = Step::Path;
        }
    }

    if next == Step::Path {
        return Some(ParsedUrl {
            scheme,
            ..ParsedUrl::default()
        });
    }

    // parse_host: the authority ends at the first `/`, `?` or `#`.
    let e = strcspn(b, s, b"/?#");
    let mut user = None;
    let mut password = None;

    // Credentials end at the last `@`; a password starts at the first `:`.
    let at = b[s..e]
        .iter()
        .rposition(|byte| *byte == b'@')
        .map(|at| s + at);
    if let Some(at) = at {
        if let Some(sep) = b[s..at]
            .iter()
            .position(|byte| *byte == b':')
            .map(|at| s + at)
        {
            user = Some(clean(&url[s..sep]));
            password = Some(clean(&url[sep + 1..at]));
        } else {
            user = Some(clean(&url[s..at]));
        }
        s = at + 1;
    }

    // An IPv6 literal in brackets carries no port; otherwise the last colon
    // before the authority end introduces one.
    let bracketed = s < end && b[s] == b'[' && e > 0 && b[e - 1] == b']';
    let colon = if bracketed {
        None
    } else {
        b[s..e]
            .iter()
            .rposition(|byte| *byte == b':')
            .map(|at| s + at)
    };

    let host_end = match colon {
        Some(colon) if !has_port => {
            let digits = colon + 1;
            if e - digits > 5 {
                return None;
            }
            if e > digits {
                let port = url[digits..e].parse::<u32>().ok()?;
                if port > 65535 {
                    return None;
                }
            }
            colon
        }
        Some(colon) => colon,
        None => e,
    };

    if host_end < s || host_end - s < 1 {
        return None;
    }

    Some(ParsedUrl {
        scheme,
        host: Some(clean(&url[s..host_end])),
        user,
        password,
    })
}

/// The two labels `php_url_parse_ex2` jumps to.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Step {
    Host,
    Port(usize),
    Path,
}

/// `php_replace_controlchars`: control bytes become `_`.
fn clean(text: &str) -> String {
    text.chars()
        .map(|c| if c.is_ascii_control() { '_' } else { c })
        .collect()
}

/// `binary_strcspn`: the offset of the first byte from `set` at or after
/// `from`, or the end of the input.
fn strcspn(bytes: &[u8], from: usize, set: &[u8]) -> usize {
    bytes[from..]
        .iter()
        .position(|byte| set.contains(byte))
        .map_or(bytes.len(), |at| from + at)
}

/// PHP's `filter_var($url, FILTER_VALIDATE_URL)`.
pub fn filter_validate_url(url: &str) -> bool {
    // The sanitizer strips every byte outside RFC 1738; if it removed any, the
    // URL is rejected.
    if !url.bytes().all(|byte| {
        byte.is_ascii_alphanumeric() || b"$-_.+!*'(),{}|\\^~[]`<>#%\";/?:@&=".contains(&byte)
    }) {
        return false;
    }

    let Some(parsed) = parse(url) else {
        return false;
    };

    if parsed.scheme.as_deref().is_some_and(|scheme| {
        scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https")
    }) && !parsed
        .host
        .as_deref()
        .is_some_and(|host| is_bracketed_ipv6(host) || is_valid_hostname(host))
    {
        return false;
    }

    let Some(scheme) = parsed.scheme.as_deref() else {
        return false;
    };
    if parsed.host.is_none() && !["mailto", "news", "file"].contains(&scheme) {
        return false;
    }

    parsed.user.as_deref().is_none_or(is_userinfo_valid)
        && parsed.password.as_deref().is_none_or(is_userinfo_valid)
}

/// `is_userinfo_valid`: unreserved and sub-delim bytes, `:`, and `%XX`
/// whose first digit is decimal.
fn is_userinfo_valid(text: &str) -> bool {
    let bytes = text.as_bytes();
    let mut index = 0;
    while index < bytes.len() {
        let byte = bytes[index];
        if byte.is_ascii_alphanumeric() || b"-._~!$&'()*+,;=:".contains(&byte) {
            index += 1;
        } else if byte == b'%'
            && bytes.len() >= 3
            && index <= bytes.len() - 3
            && bytes[index + 1].is_ascii_digit()
            && bytes[index + 2].is_ascii_hexdigit()
        {
            index += 3;
        } else {
            return false;
        }
    }
    true
}

/// `php_filter_is_valid_ipv6_hostname`.
fn is_bracketed_ipv6(host: &str) -> bool {
    host.starts_with('[')
        && host.ends_with(']')
        && host[1..host.len() - 1]
            .parse::<std::net::Ipv6Addr>()
            .is_ok()
}

/// `php_filter_validate_domain_ex` with `FILTER_FLAG_HOSTNAME`.
fn is_valid_hostname(host: &str) -> bool {
    let bytes = host.as_bytes();
    let Some((&last, head)) = bytes.split_last() else {
        return false;
    };
    // A trailing dot is ignored.
    let bytes = if last == b'.' { head } else { bytes };
    if bytes.len() > 253 || bytes.is_empty() {
        return false;
    }
    let alnum = |byte: u8| byte.is_ascii_alphanumeric();
    if !alnum(bytes[0]) {
        return false;
    }
    let mut label_length = 1u8;
    for (index, &byte) in bytes.iter().enumerate() {
        if byte == b'.' {
            let next = bytes.get(index + 1).copied().unwrap_or(0);
            if next == b'.' || !alnum(bytes[index - 1]) || !alnum(next) {
                return false;
            }
            label_length = 1;
        } else {
            let last_byte = index + 1 == bytes.len();
            if label_length > 63 || ((byte != b'-' || last_byte) && !alnum(byte)) {
                return false;
            }
            label_length += 1;
        }
    }
    true
}

/// PHP's `rawurlencode` (RFC 3986): everything but `A-Z a-z 0-9 - _ . ~`.
pub fn rawurlencode(text: &str) -> String {
    let mut out = String::with_capacity(text.len() * 3);
    for byte in text.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(byte as char)
            }
            _ => {
                out.push('%');
                out.push_str(&format!("{byte:02X}"));
            }
        }
    }
    out
}

/// PHP's `http_build_query` (RFC 1738 mode) over an ordered list of pairs.
///
/// Nested objects and lists become `key[sub]=value`; `null` and empty
/// containers are dropped; booleans print as `1` and `0`; other scalars print
/// through PHP's string cast.
pub fn http_build_query(params: &[(String, Value)]) -> String {
    let mut out = String::new();
    for (key, value) in params {
        encode_param(&mut out, &urlencode(key), value);
    }
    out
}

/// One parameter under `prefix`, recursing into containers as `prefix[name]`.
fn encode_param(out: &mut String, prefix: &str, value: &Value) {
    let text = match value {
        Value::Null => return,
        Value::Bool(true) => "1".to_owned(),
        Value::Bool(false) => "0".to_owned(),
        Value::Array(items) => {
            for (index, item) in items.iter().enumerate() {
                encode_param(out, &format!("{prefix}%5B{index}%5D"), item);
            }
            return;
        }
        Value::Object(map) => {
            for (name, item) in map {
                encode_param(out, &format!("{prefix}%5B{}%5D", urlencode(name)), item);
            }
            return;
        }
        other => urlencode(&strings::string_cast(other).unwrap_or_default()),
    };

    if !out.is_empty() {
        out.push('&');
    }
    out.push_str(prefix);
    out.push('=');
    out.push_str(&text);
}

/// `php_url_encode`: RFC 1738 form encoding, where a space is `+` and `~` is escaped.
fn urlencode(text: &str) -> String {
    let mut out = String::with_capacity(text.len() * 3);
    for byte in text.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' => out.push(byte as char),
            b' ' => out.push('+'),
            _ => {
                out.push('%');
                out.push_str(&format!("{byte:02X}"));
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn host_extraction_follows_the_last_colon_rules() {
        assert_eq!(
            parse_url_host("https://user:pass@example.com:8080/p").as_deref(),
            Some("example.com")
        );
        assert_eq!(
            parse_url_host("https://[2001:db8::1]:443/x").as_deref(),
            Some("[2001:db8::1]")
        );
        assert_eq!(
            parse_url_host("https://example.com:8080:907/").as_deref(),
            Some("example.com:8080")
        );
        assert_eq!(parse_url_host("mailto:someone@example.com"), None);
        assert_eq!(parse_url_host("example.com/x"), None);
        assert_eq!(parse_url_host("https://example.com:abc/"), None);
        assert_eq!(
            parse_url_host("//example.com/x").as_deref(),
            Some("example.com")
        );
        assert_eq!(parse_url_host("file:///etc/passwd"), None);
    }

    #[test]
    fn validate_url_follows_php() {
        assert!(filter_validate_url("https://example.com/a?b=1"));
        assert!(filter_validate_url("mailto:someone@example.com"));
        assert!(filter_validate_url("file:///etc/passwd"));
        assert!(!filter_validate_url("tel:+1-555"));
        assert!(!filter_validate_url("https:///nohost"));
        assert!(!filter_validate_url("https://exa mple.com/"));
        assert!(!filter_validate_url("https://example..com/"));
        assert!(!filter_validate_url("//example.com/x"));
        assert!(filter_validate_url("https://[::1]/"));
        assert!(filter_validate_url("https://example.com./"));
    }

    #[test]
    fn query_strings_encode_like_php() {
        let params = vec![
            ("q".to_owned(), json!("a b&c=d/e?f=g#h\"i'j+k~l,m.n-o_p")),
            ("count".to_owned(), json!(1)),
            ("none".to_owned(), Value::Null),
            ("b".to_owned(), json!(false)),
            ("g".to_owned(), json!(["h", "i"])),
            ("a".to_owned(), json!({"b": "c"})),
        ];
        assert_eq!(
            http_build_query(&params),
            "q=a+b%26c%3Dd%2Fe%3Ff%3Dg%23h%22i%27j%2Bk%7El%2Cm.n-o_p&count=1&b=0&g%5B0%5D=h&g%5B1%5D=i&a%5Bb%5D=c"
        );
        assert_eq!(
            rawurlencode("rust async / ~.a-"),
            "rust%20async%20%2F%20~.a-"
        );
    }
}
