//! Errors.
//!
//! One rule for every error in this crate: its `Display` and `Debug` output may name a host,
//! a port, an address and a reason, and nothing else. Paths, query strings, headers and bodies
//! never appear, because URLs carry credentials, signatures and tokens in exactly those
//! positions and these errors end up in logs, audit records and agent-visible messages.
//!
//! `reqwest`'s own errors embed the full request URL, so they are never kept as sources.
//! [`TransportError`] stores a flattened, URL-free description of the cause chain instead.

use std::error::Error as _;
use std::fmt;
use std::net::IpAddr;

use crate::addr::AddressClass;

/// Longest cause-chain description kept in a [`TransportError`]. Hostile servers can put
/// arbitrary text in protocol errors; this bounds what reaches a log line.
const MAX_DETAIL_CHARS: usize = 1024;

/// The error type for everything this crate does.
///
/// Every variant is safe to show to a user, an agent or a log: none of them contains a path,
/// a query string, a header or a credential.
#[derive(Debug, Clone, thiserror::Error, PartialEq, Eq)]
#[non_exhaustive]
pub enum Error {
    /// The network policy refused the request before anything was sent.
    #[error("request blocked by the network policy: {0}")]
    Blocked(#[from] Reason),

    /// The response body was larger than the caller's cap. The body is not returned and the
    /// connection is dropped, so the remaining bytes are never read.
    #[error("response body exceeds the limit of {limit} bytes")]
    TooLarge {
        /// The cap that was exceeded, in bytes.
        limit: u64,
    },

    /// A redirect chain was longer than [`RedirectPolicy::Revalidate`] allows.
    ///
    /// [`RedirectPolicy::Revalidate`]: crate::RedirectPolicy::Revalidate
    #[error("redirect chain is longer than the limit of {limit} hops")]
    TooManyRedirects {
        /// The hop limit that was exceeded.
        limit: usize,
    },

    /// The policy itself could not be used (an unparsable allowlist entry, a zero timeout).
    /// Raised when the client is built, never per request.
    #[error("invalid network policy: {0}")]
    InvalidPolicy(#[from] ConfigError),

    /// A URL string could not be parsed. The text is not echoed: an unparsable URL may still
    /// carry a credential.
    #[error("URL could not be parsed")]
    InvalidUrl,

    /// The request passed the policy and failed on the network or in the HTTP layer.
    #[error("{0}")]
    Transport(#[from] TransportError),
}

impl Error {
    /// `true` when the network policy refused the request ([`Error::Blocked`]).
    pub fn is_blocked(&self) -> bool {
        matches!(self, Error::Blocked(_))
    }

    /// The policy reason, when the network policy refused the request.
    pub fn reason(&self) -> Option<&Reason> {
        match self {
            Error::Blocked(reason) => Some(reason),
            _ => None,
        }
    }

    /// `true` when the response body exceeded the caller's cap ([`Error::TooLarge`]).
    pub fn is_too_large(&self) -> bool {
        matches!(self, Error::TooLarge { .. })
    }

    /// `true` when a connect or total timeout elapsed while the request was under way.
    pub fn is_timeout(&self) -> bool {
        matches!(self, Error::Transport(error) if error.kind() == TransportKind::Timeout)
    }
}

/// Why the network policy refused a request or a redirect target.
///
/// Carries a host, a port or an address so the message is actionable ("which server was
/// refused, and why"), and never a path, a query or a credential.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum Reason {
    /// The URL text is longer than the policy allows.
    #[error("URL is longer than {} characters", crate::policy::MAX_URL_LEN)]
    UrlTooLong,

    /// Only `http` and `https` may be requested.
    #[error("only http and https URLs are allowed, not {scheme}")]
    Scheme {
        /// The scheme that was used (for example `file` or `ftp`).
        scheme: String,
    },

    /// The URL carried `user:password@` text.
    #[error("URLs with embedded credentials are not allowed")]
    Credentials,

    /// The destination port is not on the port allowlist.
    #[error("port {port} is not allowed")]
    Port {
        /// The port the URL named, or the scheme's default port.
        port: u16,
    },

    /// The host name is a local or cloud metadata name that no resolution may bypass.
    #[error("blocked internal hostname: {host}")]
    Hostname {
        /// The host name, in lower case without a trailing dot.
        host: String,
    },

    /// The target address is not globally routable and no allowlist entry covers it.
    #[error("{denied}")]
    Address {
        /// The address that was refused, and for which host.
        #[from]
        denied: DeniedAddress,
    },
}

/// The target address behind [`Reason::Address`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeniedAddress {
    /// The host the URL named (an IP literal for literal URLs, otherwise the host name).
    pub host: String,
    /// The refused address in its canonical form (IPv4-mapped IPv6 is reported as the IPv4
    /// address it carries).
    pub ip: IpAddr,
    /// Why it is refused: [`AddressClass::Private`] means no allowlist entry covers it,
    /// [`AddressClass::Forbidden`] means no entry ever could.
    pub class: AddressClass,
}

impl fmt::Display for DeniedAddress {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.host == self.ip.to_string() {
            write!(f, "blocked {} address {}", self.class, self.ip)
        } else {
            write!(
                f,
                "blocked {} address {} for host {}",
                self.class, self.ip, self.host
            )
        }
    }
}

impl std::error::Error for DeniedAddress {}

/// A policy setting that could not be used. Returned by the builders, so a bad value is
/// reported when the client is built rather than when the first request is refused.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum ConfigError {
    /// An allowlist entry is not a host name, an IP address or a CIDR, or names something the
    /// allowlist can never open (cloud metadata, link-local, documentation and similar).
    #[error("allowlist entry {entry:?} is invalid: {reason}")]
    AllowlistEntry {
        /// The entry as written, without surrounding whitespace.
        entry: String,
        /// What is wrong with it.
        reason: &'static str,
    },

    /// A timeout was set to zero.
    #[error("the {which} must be longer than zero")]
    ZeroTimeout {
        /// Which timeout: `connect timeout` or `total timeout`.
        which: &'static str,
    },
}

/// Which stage a transport failure happened in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TransportKind {
    /// The request could not be built (a malformed header value and the like).
    Build,
    /// A TCP or TLS connection could not be established.
    Connect,
    /// The DNS lookup failed (no records, a broken resolver). A lookup that only returned
    /// blocked addresses is [`Error::Blocked`], not this.
    Dns,
    /// The connect or total timeout elapsed.
    Timeout,
    /// Sending the request or receiving the response headers failed.
    Request,
    /// Reading the response body failed.
    Body,
}

impl fmt::Display for TransportKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            TransportKind::Build => "request could not be built",
            TransportKind::Connect => "connection failed",
            TransportKind::Dns => "name resolution failed",
            TransportKind::Timeout => "timed out",
            TransportKind::Request => "request failed",
            TransportKind::Body => "reading the response body failed",
        })
    }
}

/// A network or HTTP failure, with the `reqwest` error reduced to a URL-free description.
///
/// The description is the cause chain below `reqwest::Error`, joined with `: ` (for example
/// `connection failed: tcp connect error: Connection refused (os error 111)`). The top-level
/// `reqwest` message is dropped on purpose: it prints the full request URL.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TransportError {
    kind: TransportKind,
    detail: String,
}

impl TransportError {
    /// Builds a transport error from a `reqwest` failure without keeping the request URL.
    ///
    /// `reqwest::Error` prints `for url (...)`, and a URL can carry a path or query the
    /// caller regards as secret, so only its cause chain is copied.
    pub fn from_reqwest(error: reqwest::Error) -> Self {
        let kind = if error.is_timeout() {
            TransportKind::Timeout
        } else if error.is_builder() {
            TransportKind::Build
        } else if error.is_connect() {
            TransportKind::Connect
        } else if error.is_body() || error.is_decode() {
            TransportKind::Body
        } else {
            TransportKind::Request
        };

        let mut detail = String::new();
        let mut cause = error.source();
        while let Some(current) = cause {
            if !detail.is_empty() {
                detail.push_str(": ");
            }
            detail.push_str(&current.to_string());
            cause = current.source();
        }

        Self::new(kind, detail)
    }

    /// Builds a transport error of the given kind from an already URL-free description.
    pub(crate) fn new(kind: TransportKind, detail: String) -> Self {
        Self {
            kind,
            detail: truncate(&detail, MAX_DETAIL_CHARS),
        }
    }

    /// Which stage failed.
    pub fn kind(&self) -> TransportKind {
        self.kind
    }

    /// The URL-free description of the failure.
    pub fn detail(&self) -> &str {
        &self.detail
    }
}

impl fmt::Display for TransportError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.detail.is_empty() {
            fmt::Display::fmt(&self.kind, f)
        } else {
            write!(f, "{}: {}", self.kind, self.detail)
        }
    }
}

impl std::error::Error for TransportError {}

/// Cuts `text` to at most `max` characters, on a character boundary, marking the cut.
fn truncate(text: &str, max: usize) -> String {
    match text.char_indices().nth(max) {
        Some((end, _)) => {
            let mut bounded = String::with_capacity(end + '…'.len_utf8());
            bounded.push_str(&text[..end]);
            bounded.push('…');
            bounded
        }
        None => text.to_owned(),
    }
}
