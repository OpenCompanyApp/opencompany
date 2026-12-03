//! Errors.
//!
//! One rule for every error this crate returns: its `Display` and `Debug` output is
//! safe to put in a log line, an audit record and an agent-visible message. None of
//! them carries a URL, a header, a token or a response body.
//!
//! That rule matters more here than elsewhere. An MCP endpoint URL is stored
//! encrypted in the application because hosted servers commonly put a bearer token in
//! its query string; `reqwest`'s own errors print the full request URL; and
//! `rmcp`'s transport errors quote a prefix of whatever body the server sent. So
//! nothing from those errors is kept: [`Error`] stores a category, a status code, a
//! host-and-address policy reason, or a URL-free transport description.
//!
//! The one exception is by design: [`Error::JsonRpc`] and the two authorization
//! challenges carry text the *server* wrote (a tool's error message, a
//! `WWW-Authenticate` value). It is untrusted input, not a secret of ours, and the
//! application needs it to show the tool's failure and to start OAuth. Challenges are
//! wrapped in [`Challenge`], which prints as redacted.

use std::error::Error as StdError;
use std::io;
use std::time::Duration;

use rmcp::transport::auth::AuthError;
use rmcp::transport::streamable_http_client::StreamableHttpError;

use crate::client::Limits;
use crate::oauth::OAuthError;

/// The fixed phrase for a definition that cannot be hashed.
pub(crate) const NOT_FINITE_DETAIL: &str = "a tool definition holds a number that is not finite";

/// The error type for everything this crate does.
///
/// Every variant is safe to show to a user, an agent or a log. See the module
/// documentation for the server-written text that is kept on purpose.
#[derive(Debug, Clone, thiserror::Error, PartialEq)]
#[non_exhaustive]
pub enum Error {
    /// The network policy refused the endpoint, an OAuth endpoint or a redirect
    /// target before anything was sent. The reason names a host, a port or an
    /// address and never a path or a query.
    #[error("{0}")]
    Blocked(#[from] net::Reason),

    /// A URL string could not be parsed. The text is not echoed: an unparsable URL
    /// may still carry a token.
    #[error("the URL could not be parsed")]
    InvalidUrl,

    /// A request passed the policy and failed on the network or in the HTTP layer.
    /// The description never contains a URL.
    #[error("{0}")]
    Transport(#[from] net::TransportError),

    /// Reading or writing a stream failed at the I/O level.
    #[error("the connection failed ({kind:?})")]
    Io {
        /// The `std::io` kind, which carries no text from the peer.
        kind: io::ErrorKind,
    },

    /// A response body, or one SSE event, was larger than the configured cap. The
    /// body is not returned and the rest of it is never read.
    #[error("the server's response exceeded the limit of {limit} bytes")]
    TooLarge {
        /// The cap that was exceeded, in bytes.
        limit: u64,
    },

    /// A request did not complete in the time the caller allowed.
    ///
    /// The request was sent, so the server may have acted on it; see
    /// [`Error::outcome_unknown`].
    #[error("the request did not complete within {after:?}")]
    Timeout {
        /// How long the request was allowed to take.
        after: Duration,
    },

    /// The server answered with a redirect. Redirects are never followed for MCP
    /// requests: a public endpoint could otherwise bounce the POST, and its
    /// `Authorization` header, to an internal address.
    #[error(
        "the server answered with HTTP {status}, a redirect; redirects are not followed for MCP servers. Update the server URL to the final endpoint."
    )]
    Redirect {
        /// The 3xx status the server answered with.
        status: u16,
    },

    /// The server answered with an HTTP error that carried no JSON-RPC error.
    #[error("the server answered HTTP {status}")]
    HttpStatus {
        /// The status code.
        status: u16,
        /// The `Retry-After` header when the server sent a valid one (at most 128
        /// bytes, as `rmcp` bounds it).
        retry_after: Option<String>,
    },

    /// The server requires OAuth 2.1 authorization: it answered 401 with a
    /// `WWW-Authenticate` challenge, or the stored token cannot be refreshed.
    #[error("the server requires authorization")]
    AuthorizationRequired {
        /// The challenge to seed discovery with, when the server sent one.
        challenge: Option<Challenge>,
    },

    /// The server answered 403 because the token lacks a scope (step-up).
    #[error("the server requires a wider scope")]
    InsufficientScope {
        /// The scope the challenge asked for, when it named one.
        required_scope: Option<String>,
        /// The full challenge.
        challenge: Challenge,
    },

    /// The server answered a request with a JSON-RPC error object.
    ///
    /// The message and data are written by the server and are untrusted input. They
    /// are kept because a tool's failure text is the result of calling it.
    #[error("the server returned an error ({code}): {message}")]
    JsonRpc {
        /// The JSON-RPC error code.
        code: i32,
        /// The server's message, untrusted.
        message: String,
        /// The server's optional error data, untrusted.
        data: Option<serde_json::Value>,
    },

    /// The server's response was not something the MCP protocol allows, or a
    /// definition could not be reduced to its hash.
    #[error("invalid protocol response: {detail}")]
    Protocol {
        /// What was wrong, as a fixed phrase.
        detail: &'static str,
    },

    /// The server negotiated a protocol version this client does not support.
    #[error("the server negotiated protocol version {version}, which is not supported")]
    UnsupportedProtocolVersion {
        /// The version(s) the server offered, as it wrote them.
        version: String,
    },

    /// A tool listing kept returning a cursor. An absent `nextCursor` is the only
    /// way a listing ends, so the walk needs a page cap.
    #[error("the tool listing did not finish within {max_pages} pages")]
    PaginationLimit {
        /// The page cap that was exceeded.
        max_pages: usize,
    },

    /// The server listed two tools with the same name. Which one `tools/call` would
    /// run is undefined, so a duplicate can never be approved or called.
    #[error("the server listed two tools named {name:?}")]
    DuplicateToolName {
        /// The name that appeared more than once.
        name: String,
    },

    /// A custom authentication header conflicts with one the transport sets itself.
    #[error("the header {name:?} is reserved by the MCP transport")]
    ReservedHeader {
        /// The header name, in lower case.
        name: String,
    },

    /// The transport closed before a response arrived.
    #[error("the connection was closed before the server answered")]
    ConnectionClosed,

    /// The server ended the session and re-initializing it did not bring the
    /// request through. The server may have processed the request.
    #[error(
        "the session expired and could not be recovered; the server may have processed the request"
    )]
    SessionExpired,

    /// The request was cancelled, by this side or by the server.
    #[error("the request was cancelled")]
    Cancelled,

    /// A failure in the OAuth 2.1 flow. Network failures during the flow are the
    /// network variants of this enum.
    #[error(transparent)]
    OAuth(#[from] OAuthError),

    /// A configuration document, server definition or stored pin could not be used.
    #[error("{0}")]
    InvalidConfig(#[from] ConfigError),

    /// A failure inside this crate or inside `rmcp` that no other variant describes.
    /// The text is a fixed phrase from this crate, never from a response.
    #[error("internal error: {detail}")]
    Internal {
        /// What failed, as a fixed phrase.
        detail: &'static str,
    },
}

/// A `WWW-Authenticate` challenge from an MCP server.
///
/// It is kept because the OAuth flow is seeded from it, but it is written by the
/// server: it can quote a URL and an error description. Its `Debug` output is
/// redacted, so it never reaches a log by accident; read it with [`Challenge::as_str`].
#[derive(Clone, PartialEq, Eq)]
pub struct Challenge(String);

impl Challenge {
    /// Wraps a challenge header value.
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    /// The challenge as the server wrote it.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Debug for Challenge {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Challenge(<redacted>)")
    }
}

impl std::fmt::Display for Challenge {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("<redacted challenge>")
    }
}

/// Why a configuration document, server definition or stored pin could not be used.
#[derive(Debug, Clone, thiserror::Error, PartialEq, Eq)]
#[non_exhaustive]
pub enum ConfigError {
    /// The document is not a JSON object.
    #[error("the configuration is not a JSON object")]
    NotAnObject,

    /// A server entry is not an object.
    #[error("server {entry:?} is not an object")]
    EntryNotAnObject {
        /// The entry's name.
        entry: String,
    },

    /// The `mcpServers` or `servers` member is not an object.
    #[error("member {member:?} is not an object")]
    ServersNotAnObject {
        /// The member that was wrong.
        member: String,
    },

    /// A stored definition hash is not 64 lowercase hexadecimal characters.
    #[error("a stored definition hash is malformed")]
    InvalidDefinitionHash,

    /// A per-request timeout was set to zero.
    #[error("the request timeout must be longer than zero")]
    ZeroTimeout,

    /// The client was configured with no protocol version it can offer.
    #[error("no protocol versions are configured")]
    NoProtocolVersions,

    /// The OAuth redirect URI is not an HTTPS URL (or HTTP on loopback), or it has
    /// a fragment.
    #[error(
        "the redirect URI must be an HTTPS URL without a fragment (HTTP is allowed on loopback)"
    )]
    InvalidRedirectUri,

    /// The Client ID Metadata Document URL is not an HTTPS URL with a path.
    #[error("the client metadata URL must be an HTTPS URL with a path")]
    InvalidClientMetadataUrl,

    /// An authentication header name or value is not a valid HTTP header. The value
    /// is a credential and is never reported.
    #[error("the authentication header {name:?} is not a valid HTTP header")]
    InvalidHeader {
        /// The header name, in lower case.
        name: String,
    },
}

/// A tool definition holds a number that cannot be written canonically, so it has
/// no hash.
///
/// Only `serde_json/arbitrary_precision` can produce it (a spelling such as
/// `1e999`); the default parser refuses the number before it gets here.
#[derive(Debug, Clone, Copy, thiserror::Error, PartialEq, Eq)]
#[error("a tool definition holds a number that is not finite")]
pub struct NotFinite;

impl From<NotFinite> for Error {
    fn from(_: NotFinite) -> Self {
        Error::Protocol {
            detail: NOT_FINITE_DETAIL,
        }
    }
}

impl From<crate::canonical::CanonicalError> for NotFinite {
    fn from(_: crate::canonical::CanonicalError) -> Self {
        // Only strings take the other branch, and serialising a `&str` to JSON does
        // not fail; both are reported as the one fixed phrase.
        NotFinite
    }
}

impl Error {
    /// `true` when the network policy refused something ([`Error::Blocked`]).
    pub fn is_blocked(&self) -> bool {
        matches!(self, Error::Blocked(_))
    }

    /// `true` when the caller can fix this by authorizing
    /// ([`Error::AuthorizationRequired`]).
    pub fn is_authorization_required(&self) -> bool {
        matches!(self, Error::AuthorizationRequired { .. })
    }

    /// The `WWW-Authenticate` challenge, for a 401 or a 403.
    pub fn challenge(&self) -> Option<&Challenge> {
        match self {
            Error::AuthorizationRequired { challenge } => challenge.as_ref(),
            Error::InsufficientScope { challenge, .. } => Some(challenge),
            _ => None,
        }
    }

    /// `true` when the request may have reached the server and been acted on.
    ///
    /// A caller that retries must treat the call as possibly already performed. This
    /// holds for a timeout, a connection that failed after the request was sent, a
    /// cancelled request, a session that expired mid-request and a response stream
    /// that broke. A refused URL, a JSON-RPC error or an HTTP error status means
    /// the server did nothing.
    pub fn outcome_unknown(&self) -> bool {
        match self {
            Error::Timeout { .. }
            | Error::Io { .. }
            | Error::ConnectionClosed
            | Error::SessionExpired
            | Error::Cancelled => true,
            Error::Protocol { detail } if *detail == STREAM_FAILED => true,
            Error::Transport(transport) => matches!(
                transport.kind(),
                net::TransportKind::Request
                    | net::TransportKind::Body
                    | net::TransportKind::Timeout
            ),
            _ => false,
        }
    }
}

impl From<net::Error> for Error {
    fn from(error: net::Error) -> Self {
        match error {
            net::Error::Blocked(reason) => Error::Blocked(reason),
            net::Error::TooLarge { limit } => Error::TooLarge { limit },
            // This client never follows redirects itself, so this is only reachable
            // through a policy that does; it is reported as the redirect it is.
            net::Error::TooManyRedirects { .. } => Error::OAuth(OAuthError::RedirectLoop),
            net::Error::InvalidUrl => Error::InvalidUrl,
            net::Error::Transport(transport) => Error::Transport(transport),
            // A policy that was valid when the client was built stays valid.
            _ => Error::Internal {
                detail: "network policy became invalid",
            },
        }
    }
}

/// The fixed phrase for an event stream that failed or was interrupted. A request
/// whose stream broke may have been processed, so this phrase is what
/// [`Error::outcome_unknown`] looks for.
pub(crate) const STREAM_FAILED: &str = "the event stream failed or was interrupted";

/// Maps a `reqwest` failure: a policy refusal is recovered from its cause chain and
/// returned as itself; everything else is reduced to a URL-free description.
pub(crate) fn from_reqwest(error: reqwest::Error) -> Error {
    match net::policy_denial(&error) {
        Some(policy) => Error::from(policy),
        None => Error::Transport(net::TransportError::from_reqwest(error)),
    }
}

/// What a borrowed `reqwest` failure can still say: whether the policy refused it
/// and whether it was a timeout. Its description needs the owned error, which a
/// cause chain cannot give up.
fn from_reqwest_ref(error: &reqwest::Error) -> Option<Error> {
    net::policy_denial(error).map(Error::from).or_else(|| {
        error.is_timeout().then_some(Error::Io {
            kind: io::ErrorKind::TimedOut,
        })
    })
}

/// Maps an `rmcp` transport failure by taking apart its cause chain.
///
/// The outermost error is `rmcp`'s dynamic wrapper; the interesting one is the
/// streamable-HTTP error underneath it, and below that possibly a `reqwest` error,
/// an `AuthError` or an I/O error. The first recognised type wins.
pub(crate) fn from_dynamic(
    error: rmcp::transport::DynamicTransportError,
    limits: &Limits,
) -> Error {
    match error
        .error
        .downcast::<StreamableHttpError<reqwest::Error>>()
    {
        Ok(streamable) => from_streamable(*streamable, limits),
        Err(other) => from_chain(other.as_ref()),
    }
}

/// Walks a borrowed cause chain for the types that need no ownership.
pub(crate) fn from_chain(error: &(dyn StdError + 'static)) -> Error {
    let mut current = Some(error);
    while let Some(step) = current {
        if let Some(auth) = step.downcast_ref::<AuthError>() {
            return Error::OAuth(OAuthError::from_auth(auth));
        }
        if let Some(reqwest_error) = step.downcast_ref::<reqwest::Error>()
            && let Some(mapped) = from_reqwest_ref(reqwest_error)
        {
            return mapped;
        }
        if let Some(io_error) = step.downcast_ref::<io::Error>() {
            return Error::Io {
                kind: io_error.kind(),
            };
        }
        current = step.source();
    }
    Error::Internal {
        detail: "unrecognised transport failure",
    }
}

/// An SSE stream failure that reached the caller as a transport error.
///
/// `rmcp` keeps the event-size failure as a private type whose message is its only
/// distinguishing feature, so that message is recognised and reported with the cap
/// that was in force; the wording is pinned by a test below. More often `rmcp`
/// reports a stream that ended before its answer as a closed connection instead
/// (see [`Limits::max_sse_event_bytes`](crate::Limits::max_sse_event_bytes)).
/// Anything else here is a stream that broke, which may have carried a request.
fn from_sse(sse: &(dyn StdError + 'static), limits: &Limits) -> Error {
    if sse
        .to_string()
        .contains("SSE event exceeded the maximum size")
    {
        return Error::TooLarge {
            limit: limits.max_sse_event_bytes,
        };
    }
    from_chain(sse).or_stream_failed()
}

impl Error {
    /// An unrecognised failure inside a stream is still a stream failure.
    fn or_stream_failed(self) -> Self {
        match self {
            Error::Internal { .. } => Error::Protocol {
                detail: STREAM_FAILED,
            },
            other => other,
        }
    }
}

/// Maps one streamable-HTTP transport failure.
fn from_streamable(error: StreamableHttpError<reqwest::Error>, limits: &Limits) -> Error {
    match error {
        StreamableHttpError::Client(reqwest_error) => from_reqwest(reqwest_error),
        StreamableHttpError::Sse(sse) => from_sse(&sse, limits),
        StreamableHttpError::Io(io_error) => Error::Io {
            kind: io_error.kind(),
        },
        StreamableHttpError::Auth(auth) => Error::OAuth(OAuthError::from_auth(&auth)),
        StreamableHttpError::HttpStatus(status) => Error::HttpStatus {
            status: status.status,
            retry_after: status.retry_after,
        },
        StreamableHttpError::UnexpectedServerResponse(text) => {
            // Without following redirects, a 3xx arrives here as "HTTP 301: <body>".
            // The status is read from that prefix and the body preview is dropped.
            match status_prefix(&text) {
                Some(status) if (300..=399).contains(&status) => Error::Redirect { status },
                Some(status) => Error::HttpStatus {
                    status,
                    retry_after: None,
                },
                None => Error::Protocol {
                    detail: "unexpected server response",
                },
            }
        }
        StreamableHttpError::ResponseBodyTooLarge { max_size } => Error::TooLarge {
            limit: u64::try_from(max_size).unwrap_or(u64::MAX),
        },
        StreamableHttpError::UnexpectedContentType(_) => Error::Protocol {
            detail: "unexpected content type",
        },
        StreamableHttpError::ServerDoesNotSupportSse => Error::Protocol {
            detail: "the server does not support SSE streams",
        },
        StreamableHttpError::UnexpectedEndOfStream => Error::Protocol {
            detail: "unexpected end of stream",
        },
        StreamableHttpError::Deserialize(_) => Error::Protocol {
            detail: "the response was not a valid JSON-RPC message",
        },
        StreamableHttpError::TransportChannelClosed => Error::ConnectionClosed,
        StreamableHttpError::MissingSessionIdInResponse => Error::Protocol {
            detail: "the initialize response carried no session id",
        },
        StreamableHttpError::AuthRequired(required) => Error::AuthorizationRequired {
            challenge: Some(Challenge::new(required.www_authenticate_header)),
        },
        StreamableHttpError::InsufficientScope(insufficient) => Error::InsufficientScope {
            required_scope: insufficient.required_scope,
            challenge: Challenge::new(insufficient.www_authenticate_header),
        },
        StreamableHttpError::ReservedHeaderConflict(name) => Error::ReservedHeader { name },
        StreamableHttpError::SessionExpired | StreamableHttpError::SessionRecoveryTimeout => {
            Error::SessionExpired
        }
        StreamableHttpError::ReinitializationFailed(rpc) => Error::from(rpc),
        StreamableHttpError::ControlRequestTimeout => Error::Internal {
            detail: "a cancellation or reply did not complete in time",
        },
        StreamableHttpError::TokioJoinError(_) => Error::Internal {
            detail: "a background task failed",
        },
        _ => Error::Internal {
            detail: "unrecognised transport failure",
        },
    }
}

/// Reads the status from the `HTTP <status>: ` prefix `rmcp` puts on a non-JSON
/// error response.
fn status_prefix(text: &str) -> Option<u16> {
    let digits = text.strip_prefix("HTTP ")?.get(..3)?;
    digits.parse().ok()
}

impl From<&rmcp::ErrorData> for Error {
    fn from(data: &rmcp::ErrorData) -> Self {
        Error::JsonRpc {
            code: data.code.0,
            message: data.message.to_string(),
            data: data.data.clone(),
        }
    }
}

impl From<rmcp::ErrorData> for Error {
    fn from(data: rmcp::ErrorData) -> Self {
        Error::from(&data)
    }
}

/// Maps the failure of the handshake that opens a connection.
pub(crate) fn from_initialize(
    error: rmcp::service::ClientInitializeError,
    limits: &Limits,
) -> Error {
    use rmcp::service::ClientInitializeError as Init;
    // A 401 on the fallback `initialize` is the one error that must win over the
    // discovery failure recorded beside it.
    if let Some(challenge) = error.auth_challenge() {
        return Error::AuthorizationRequired {
            challenge: Some(Challenge::new(challenge)),
        };
    }
    match error {
        Init::TransportError { error, .. } => from_dynamic(error, limits),
        Init::JsonRpcError(rpc) => Error::from(&rpc),
        Init::NoCompatibleProtocolVersion {
            server_supported, ..
        } => Error::UnsupportedProtocolVersion {
            version: server_supported
                .iter()
                .map(|version| version.as_str().to_owned())
                .collect::<Vec<_>>()
                .join(", "),
        },
        Init::ConnectionClosed(_) => Error::ConnectionClosed,
        Init::Cancelled => Error::Cancelled,
        Init::LegacyFallbackFailed { fallback, .. } => from_initialize(*fallback, limits),
        _ => Error::Protocol {
            detail: "unexpected response to the handshake",
        },
    }
}

/// Maps the failure of a request on an open connection.
pub(crate) fn from_service(error: rmcp::service::ServiceError, limits: &Limits) -> Error {
    use rmcp::service::ServiceError as Service;
    match error {
        Service::McpError(rpc) => Error::from(&rpc),
        Service::TransportSend(transport) => from_dynamic(transport, limits),
        Service::TransportClosed => Error::ConnectionClosed,
        Service::UnexpectedResponse => Error::Protocol {
            detail: "unexpected response type",
        },
        Service::Cancelled { .. } => Error::Cancelled,
        Service::Timeout { timeout } => Error::Timeout { after: timeout },
        Service::ListPaginationExceeded { max_pages } => Error::PaginationLimit { max_pages },
        _ => Error::Internal {
            detail: "request could not be completed",
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn limits() -> Limits {
        Limits::default()
    }

    /// An error standing in for `rmcp`'s private event-size failure.
    #[derive(Debug, thiserror::Error)]
    #[error("{0}")]
    struct Message(&'static str);

    #[test]
    fn an_oversized_event_is_reported_with_the_cap_that_was_in_force() {
        let oversized = Message("SSE event exceeded the maximum size of 1024 bytes");
        let smaller = Limits {
            max_sse_event_bytes: 512,
            ..Limits::default()
        };

        assert_eq!(
            from_sse(&oversized, &limits()),
            Error::TooLarge {
                limit: 5 * 1024 * 1024
            }
        );
        assert_eq!(
            from_sse(&oversized, &smaller),
            Error::TooLarge { limit: 512 }
        );
    }

    #[test]
    fn a_broken_stream_may_have_carried_a_request() {
        let broken = Message("body error: connection reset");

        let error = from_sse(&broken, &limits());

        assert!(matches!(error, Error::Protocol { detail } if detail == STREAM_FAILED));
        assert!(error.outcome_unknown());
        // An I/O failure keeps its kind.
        assert_eq!(
            from_sse(
                &io::Error::new(io::ErrorKind::ConnectionReset, "reset"),
                &limits()
            ),
            Error::Io {
                kind: io::ErrorKind::ConnectionReset
            }
        );
    }

    #[test]
    fn a_challenge_never_prints_its_value() {
        let error = Error::AuthorizationRequired {
            challenge: Some(Challenge::new(
                "Bearer resource_metadata=\"http://x/t?token=abc\"",
            )),
        };

        assert!(!format!("{error}").contains("abc"));
        assert!(!format!("{error:?}").contains("abc"));
        assert_eq!(
            error.challenge().map(Challenge::as_str),
            Some("Bearer resource_metadata=\"http://x/t?token=abc\"")
        );
    }

    #[test]
    fn a_redirect_status_is_read_from_the_transport_message_without_keeping_the_body() {
        let error = StreamableHttpError::<reqwest::Error>::UnexpectedServerResponse(
            "HTTP 307 Temporary Redirect: <html>secret</html>".into(),
        );

        let mapped = from_streamable(error, &limits());

        assert_eq!(mapped, Error::Redirect { status: 307 });
        assert!(!mapped.to_string().contains("secret"));
        let not_found = StreamableHttpError::<reqwest::Error>::UnexpectedServerResponse(
            "HTTP 404: <html>secret</html>".into(),
        );
        assert_eq!(
            from_streamable(not_found, &limits()),
            Error::HttpStatus {
                status: 404,
                retry_after: None
            }
        );
    }

    #[test]
    fn a_body_over_the_cap_reports_the_cap() {
        let error = StreamableHttpError::<reqwest::Error>::ResponseBodyTooLarge { max_size: 4096 };

        assert_eq!(
            from_streamable(error, &limits()),
            Error::TooLarge { limit: 4096 }
        );
    }

    #[test]
    fn a_json_rpc_error_is_kept_as_untrusted_data() {
        let rpc = rmcp::ErrorData::new(
            rmcp::model::ErrorCode::INVALID_PARAMS,
            "unknown tool",
            Some(serde_json::json!({"tool": "x"})),
        );

        assert_eq!(
            Error::from(&rpc),
            Error::JsonRpc {
                code: -32602,
                message: "unknown tool".to_owned(),
                data: Some(serde_json::json!({"tool": "x"})),
            }
        );
    }

    #[test]
    fn only_failures_after_sending_leave_the_outcome_unknown() {
        assert!(
            Error::Timeout {
                after: Duration::from_secs(1)
            }
            .outcome_unknown()
        );
        assert!(Error::SessionExpired.outcome_unknown());
        assert!(!Error::Blocked(net::Reason::Credentials).outcome_unknown());
        assert!(
            !Error::HttpStatus {
                status: 500,
                retry_after: None,
            }
            .outcome_unknown()
        );
    }

    #[test]
    fn a_network_error_keeps_its_category() {
        assert_eq!(
            Error::from(net::Error::Blocked(net::Reason::Port { port: 8080 })),
            Error::Blocked(net::Reason::Port { port: 8080 })
        );
        assert_eq!(
            Error::from(net::Error::TooLarge { limit: 1024 }),
            Error::TooLarge { limit: 1024 }
        );
        assert_eq!(Error::from(net::Error::InvalidUrl), Error::InvalidUrl);
    }
}
