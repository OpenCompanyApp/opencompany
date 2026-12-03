//! The client: one server, one connection, the three things OpenCompany does with MCP.
//!
//! [`Client`] is built once from the application's [`SafeClient`] and holds no state
//! about any server. [`Client::connect`] opens a [`Connection`] to one server:
//! it runs the MCP handshake (protocol negotiation included), checks the result, and
//! hands back a connection with [`Connection::list_tools`], [`Connection::call_tool`]
//! and [`Connection::close`].
//!
//! # Every request goes through one door
//!
//! The HTTP behind the connection is `rmcp`'s Streamable HTTP transport, built on the
//! `reqwest::Client` that [`SafeClient`] constructed: the filtering resolver, the
//! absence of a proxy, the redirect policy and the timeouts of the network policy all
//! apply to every request, and the DNS answer is filtered at connect time, which is
//! the only place a re-binding attack can be caught. What that door cannot see is an
//! IP-literal host, so the endpoint URL is checked with the full URL policy before
//! the transport is built ([`Client::connect`]); the transport then sends to exactly
//! that URL string and nowhere else.
//!
//! # Sessions and caching
//!
//! A connection is one MCP session. Nothing is registered globally: the application
//! builds a connection per request or job, in the workspace that owns the server, and
//! drops it when done. `rmcp`'s response cache is switched off on every connection,
//! because a tool listing that came from a cache is not what the server says now and
//! pinning must hash the server's current definitions.
//!
//! # Timeouts
//!
//! Two timeouts apply. The network policy's total timeout bounds each HTTP request,
//! including a stream, and should be set long enough for the slowest tool call the
//! application allows. [`Server::timeout`] is the per-request timeout of PHP's
//! per-server `timeout`: it bounds one JSON-RPC round trip, and when it passes the
//! request is cancelled towards the server.

use std::{collections::HashMap, time::Duration};

use http::{HeaderName, HeaderValue};

use rmcp::RoleClient;
use rmcp::model::{
    CallToolRequest, CallToolRequestParams, ClientCapabilities, ClientConfig, ClientRequest,
    Implementation, ListToolsRequest, PaginatedRequestParams, ProtocolVersion, ServerPeerInfo,
    ServerResult,
};
use rmcp::service::{ClientCacheConfig, ClientLifecycleMode, ClientServiceExt, PeerRequestOptions};
use serde::Serialize;
use serde_json::Value;
use url::Url;

use crate::error::{ConfigError, Error};
use crate::oauth::{OAuth, OAuthError};
use crate::pinning::ToolDefinition;
use crate::result::{self, CallToolResponse};
use crate::transport;
use net::SafeClient;

/// The name this client announces in the MCP handshake.
pub const CLIENT_NAME: &str = "opencompany";

/// Default per-request timeout: the PHP client's default per server.
pub const DEFAULT_REQUEST_TIMEOUT: Duration = Duration::from_secs(30);

/// The handshake's `server/discover` probe, which `rmcp` bounds itself; a legacy
/// server that ignores the probe costs this much before the `initialize` fallback.
pub const DISCOVER_PROBE: Duration = Duration::from_secs(10);

/// Byte limits on what one server may send back.
///
/// They replace PHP's single `mcp.max_response_bytes` cap on a whole response body.
/// A body is streamed here, so the caps apply to what is actually buffered: one JSON
/// response, one SSE event, and the diagnostic prefix of an HTTP error.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    /// Largest complete JSON response accepted, read before it is parsed. The
    /// default is PHP's 5 MiB.
    pub max_response_bytes: u64,
    /// Largest single SSE event accepted. A longer event is never parsed: the
    /// response stream that carried it ends, and the handshake or the call fails
    /// with [`Error::ConnectionClosed`], because that is how `rmcp` reports a
    /// stream that closed before its answer.
    pub max_sse_event_bytes: u64,
    /// Largest prefix of a non-JSON HTTP error body read for diagnostics.
    pub max_error_response_bytes: u64,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            max_response_bytes: 5 * 1024 * 1024,
            max_sse_event_bytes: 5 * 1024 * 1024,
            max_error_response_bytes: 64 * 1024,
        }
    }
}

impl Limits {
    pub(crate) fn json_limit(&self) -> usize {
        usize::try_from(self.max_response_bytes).unwrap_or(usize::MAX)
    }

    pub(crate) fn sse_limit(&self) -> usize {
        usize::try_from(self.max_sse_event_bytes).unwrap_or(usize::MAX)
    }

    pub(crate) fn error_limit(&self) -> usize {
        usize::try_from(self.max_error_response_bytes).unwrap_or(usize::MAX)
    }
}

/// Everything the application sets once for every server.
#[derive(Debug, Clone)]
pub struct ClientOptions {
    /// The version this client announces in the handshake, beside [`CLIENT_NAME`].
    pub client_version: String,
    /// Byte limits on server responses.
    pub limits: Limits,
    /// Protocol versions this client speaks, newest first, as the product direction
    /// lists them: 2026-07-28 with fallback to 2025-11-25 and 2025-03-26. A server
    /// that negotiates another version is refused.
    pub protocol_versions: Vec<ProtocolVersion>,
    /// Most pages read from one tool listing. A server that keeps returning a
    /// cursor is refused after this many.
    pub max_list_pages: usize,
}

impl Default for ClientOptions {
    fn default() -> Self {
        Self {
            client_version: env!("CARGO_PKG_VERSION").to_owned(),
            limits: Limits::default(),
            protocol_versions: vec![
                ProtocolVersion::V_2026_07_28,
                ProtocolVersion::V_2025_11_25,
                ProtocolVersion::V_2025_03_26,
            ],
            max_list_pages: 64,
        }
    }
}

/// A secret the client sends and never prints: a bearer token or a header value.
#[derive(Clone, PartialEq, Eq)]
pub struct Secret(String);

impl Secret {
    /// Wraps a secret.
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    /// The secret, for sending. Never log the result.
    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Debug for Secret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Secret(<redacted>)")
    }
}

impl std::fmt::Display for Secret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("<redacted>")
    }
}

/// How a server is authenticated.
#[derive(Clone, PartialEq, Eq)]
pub enum Authentication {
    /// No credentials.
    None,
    /// A bearer token in the `Authorization` header.
    Bearer(Secret),
    /// A named header with a fixed value (`X-Api-Key`, or `Authorization` with a
    /// non-bearer scheme).
    Header {
        /// The header name.
        name: String,
        /// The header value.
        value: Secret,
    },
    /// OAuth 2.1: the token comes from the client's [`OAuth`] flow and its token
    /// store. The [`Client`] must have been given one with [`Client::with_oauth`].
    OAuth,
}

impl std::fmt::Debug for Authentication {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Authentication::None => f.write_str("Authentication::None"),
            Authentication::Bearer(_) => f.write_str("Authentication::Bearer(<redacted>)"),
            Authentication::Header { name, .. } => f
                .debug_struct("Authentication::Header")
                .field("name", name)
                .field("value", &"<redacted>")
                .finish(),
            Authentication::OAuth => f.write_str("Authentication::OAuth"),
        }
    }
}

impl Authentication {
    /// A bearer token.
    pub fn bearer(token: impl Into<String>) -> Self {
        Authentication::Bearer(Secret::new(token))
    }

    /// A fixed header. `Mcp-Session-Id`, `Last-Event-Id` and `Accept` belong to the
    /// transport and are refused.
    ///
    /// # Errors
    ///
    /// [`Error::ReservedHeader`] for a header the transport sets itself, and
    /// [`Error::InvalidConfig`] for a name or value that is not a valid header.
    pub fn header(name: impl Into<String>, value: impl Into<String>) -> Result<Self, Error> {
        let name = name.into();
        let value = value.into();
        if ["accept", "mcp-session-id", "last-event-id"]
            .iter()
            .any(|reserved| name.eq_ignore_ascii_case(reserved))
        {
            return Err(Error::ReservedHeader {
                name: name.to_ascii_lowercase(),
            });
        }
        // Both are validated now, so a bad header is reported where it is entered
        // and not on the first request. The value is never echoed.
        let invalid = || {
            Error::InvalidConfig(ConfigError::InvalidHeader {
                name: name.to_ascii_lowercase(),
            })
        };
        http::HeaderName::from_bytes(name.as_bytes()).map_err(|_| invalid())?;
        http::HeaderValue::from_str(&value).map_err(|_| invalid())?;
        Ok(Authentication::Header {
            name,
            value: Secret::new(value),
        })
    }
}

/// One MCP server as the application has it on record.
#[derive(Clone, PartialEq, Eq)]
pub struct Server {
    url: Url,
    authentication: Authentication,
    headers: HashMap<HeaderName, HeaderValue>,
    timeout: Duration,
}

impl std::fmt::Debug for Server {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Server")
            .field("url", &"<redacted>")
            .field("authentication", &self.authentication)
            .field("timeout", &self.timeout)
            .finish_non_exhaustive()
    }
}

impl Server {
    /// Describes a server by URL and authentication, with the default request
    /// timeout.
    ///
    /// # Errors
    ///
    /// [`Error::InvalidUrl`] when the URL does not parse. Nothing is sent and
    /// nothing is checked against the network policy here: call
    /// [`Client::check_url`] for that, as the application does when a server is
    /// saved, and [`Client::connect`] does it again before every session.
    pub fn new(url: &str, authentication: Authentication) -> Result<Self, Error> {
        let url = Url::parse(url).map_err(|_| Error::InvalidUrl)?;
        Ok(Self {
            url,
            authentication,
            headers: HashMap::new(),
            timeout: DEFAULT_REQUEST_TIMEOUT,
        })
    }

    /// Carry forward fixed headers from an existing server definition. Values
    /// may contain credentials and are kept sensitive on outbound requests.
    ///
    /// # Errors
    ///
    /// [`Error::ReservedHeader`] for names owned by the HTTP or MCP transport,
    /// or for authorization supplied alongside another authentication method.
    pub fn with_headers(
        mut self,
        mut headers: HashMap<HeaderName, HeaderValue>,
    ) -> Result<Self, Error> {
        for (name, value) in &mut headers {
            if matches!(
                name.as_str(),
                "accept"
                    | "content-type"
                    | "host"
                    | "connection"
                    | "content-length"
                    | "transfer-encoding"
                    | "upgrade"
                    | "proxy-authorization"
                    | "proxy-connection"
                    | "te"
                    | "trailer"
                    | "mcp-protocol-version"
                    | "mcp-session-id"
                    | "last-event-id"
            ) || (name == http::header::AUTHORIZATION
                && self.authentication != Authentication::None)
            {
                return Err(Error::ReservedHeader {
                    name: name.to_string(),
                });
            }
            value.set_sensitive(true);
        }
        self.headers = headers;
        Ok(self)
    }

    pub(crate) fn headers(&self) -> &HashMap<HeaderName, HeaderValue> {
        &self.headers
    }

    /// Sets the per-request timeout. A zero timeout means no request will be sent
    /// in time, so it is refused.
    ///
    /// # Errors
    ///
    /// [`Error::InvalidConfig`] for a zero timeout.
    pub fn with_timeout(mut self, timeout: Duration) -> Result<Self, Error> {
        if timeout.is_zero() {
            return Err(Error::InvalidConfig(ConfigError::ZeroTimeout));
        }
        self.timeout = timeout;
        Ok(self)
    }

    /// The server's endpoint, as the URL parser normalised it.
    pub fn url(&self) -> &Url {
        &self.url
    }

    /// The endpoint to send to: the URL's own serialisation, which is what was
    /// checked against the policy.
    pub(crate) fn endpoint(&self) -> &str {
        self.url.as_str()
    }

    /// How the server is authenticated.
    pub fn authentication(&self) -> &Authentication {
        &self.authentication
    }

    /// The per-request timeout.
    pub fn timeout(&self) -> Duration {
        self.timeout
    }
}

/// The client. Clone it freely: every clone shares one `SafeClient`.
#[derive(Clone)]
pub struct Client {
    http: SafeClient,
    oauth: Option<OAuth>,
    options: ClientOptions,
}

impl std::fmt::Debug for Client {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Client")
            .field("options", &self.options)
            .field("oauth", &self.oauth.is_some())
            .finish()
    }
}

impl Client {
    /// Builds a client over `http` with the default options.
    pub fn new(http: SafeClient) -> Self {
        Self {
            http,
            oauth: None,
            options: ClientOptions::default(),
        }
    }

    /// Gives the client the OAuth flow used by servers with
    /// [`Authentication::OAuth`].
    pub fn with_oauth(mut self, oauth: OAuth) -> Self {
        self.oauth = Some(oauth);
        self
    }

    /// Replaces the options.
    pub fn with_options(mut self, options: ClientOptions) -> Self {
        self.options = options;
        self
    }

    /// The options in force.
    pub fn options(&self) -> &ClientOptions {
        &self.options
    }

    /// The OAuth flow, when one was given with [`Client::with_oauth`].
    pub fn oauth(&self) -> Option<&OAuth> {
        self.oauth.as_ref()
    }

    /// The network policy in force, for the application's own checks.
    pub fn policy(&self) -> &net::NetPolicy {
        self.http.policy()
    }

    /// Checks a URL against the network policy without sending anything: what the
    /// application runs when a server is saved or edited, so a refused address is
    /// reported to the person at the form. [`Client::connect`] runs the same check
    /// again before every session.
    ///
    /// # Errors
    ///
    /// [`Error::InvalidUrl`] when the text is not a URL, [`Error::Blocked`] when the
    /// policy refuses it.
    pub fn check_url(&self, url: &str) -> Result<(), Error> {
        let parsed = Url::parse(url).map_err(|_| Error::InvalidUrl)?;
        self.http.policy().check_url(&parsed)?;
        Ok(())
    }

    /// Opens a session to `server`.
    ///
    /// The handshake is `rmcp`'s automatic one: a `server/discover` probe for
    /// servers that speak 2026-07-28, falling back to `initialize` for older ones.
    ///
    /// # Errors
    ///
    /// [`Error::Blocked`] and [`Error::InvalidUrl`] before anything is sent;
    /// [`Error::AuthorizationRequired`] when the server answers 401 (the challenge
    /// is on the error, to start the OAuth flow with); the network variants;
    /// [`Error::UnsupportedProtocolVersion`] when the server negotiates a version
    /// outside [`ClientOptions::protocol_versions`], [`Error::InvalidConfig`] when
    /// that list is empty; and
    /// [`Error::OAuth`] when [`Authentication::OAuth`] was used without an OAuth
    /// flow or the stored token cannot be used.
    pub async fn connect(&self, server: &Server) -> Result<Connection, Error> {
        // Invariant: this check runs before the transport exists. The raw client
        // cannot see an IP-literal host, and the transport sends nowhere but here.
        self.http.policy().check_url(&server.url)?;
        let limits = self.options.limits;
        let timeout = server.timeout;
        let supported = self.options.protocol_versions.clone();
        if supported.is_empty() {
            // Nothing can be negotiated without a version to offer.
            return Err(Error::InvalidConfig(ConfigError::NoProtocolVersions));
        }

        let handshake = ClientConfig::new(
            ClientCapabilities::default(),
            Implementation::new(CLIENT_NAME, self.options.client_version.clone()),
        );
        // The `initialize` fallback announces the newest version that still has the
        // handshake; `server/discover` negotiates from `preferred_versions`.
        let lifecycle = ClientLifecycleMode::Auto {
            preferred_versions: supported.clone(),
            legacy_version: Some(ProtocolVersion::LATEST_WITH_INITIALIZE),
        };

        let service = match (&server.authentication, &self.oauth) {
            (Authentication::OAuth, Some(oauth)) => {
                match oauth.transport(&self.http, server, limits).await {
                    Ok(transport) => start(handshake, transport, lifecycle, timeout, &limits).await,
                    // No usable token (none stored, or one the issuer changed for):
                    // the handshake goes out without one, so the server's 401
                    // challenge is what the caller gets to start the flow with.
                    Err(Error::OAuth(OAuthError::AuthorizationRequired)) => {
                        let transport = transport::plain(&self.http, server, limits)?;
                        start(handshake, transport, lifecycle, timeout, &limits).await
                    }
                    Err(error) => Err(error),
                }
            }
            (Authentication::OAuth, None) => {
                return Err(Error::OAuth(OAuthError::NotConfigured));
            }
            _ => {
                let transport = transport::plain(&self.http, server, limits)?;
                start(handshake, transport, lifecycle, timeout, &limits).await
            }
        }?;

        let connection = Connection {
            service,
            limits,
            timeout,
            supported,
            max_list_pages: self.options.max_list_pages,
        };
        connection.check_protocol_version()?;
        // Invariant: a listing used for pinning is what the server says now. `rmcp`
        // would otherwise serve a cached page, or a stale one when a re-fetch fails.
        connection
            .service
            .peer()
            .set_response_cache_config(ClientCacheConfig::disabled())
            .await;
        Ok(connection)
    }
}

/// Runs the handshake over `transport`, whatever HTTP client it wraps.
///
/// The discover probe is bounded by `rmcp`; the handshake that follows by the
/// server's own request timeout.
async fn start<T, E, A>(
    handshake: ClientConfig,
    transport: T,
    lifecycle: ClientLifecycleMode,
    timeout: Duration,
    limits: &Limits,
) -> Result<rmcp::service::RunningService<RoleClient, ClientConfig>, Error>
where
    T: rmcp::transport::IntoTransport<RoleClient, E, A>,
    E: std::error::Error + Send + Sync + 'static,
{
    tokio::time::timeout(
        timeout + DISCOVER_PROBE,
        handshake.serve_with_lifecycle(transport, lifecycle),
    )
    .await
    .map_err(|_| Error::Timeout {
        after: timeout + DISCOVER_PROBE,
    })?
    .map_err(|error| crate::error::from_initialize(error, limits))
}

/// What a server said about itself in the handshake.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ServerInfo {
    /// The protocol version that was negotiated.
    pub protocol_version: String,
    /// The server's name, title and version, when it sent them.
    pub implementation: Option<Implementation>,
    /// Free text the server wrote for clients. Untrusted.
    pub instructions: Option<String>,
    /// The capabilities the server advertises, as it advertised them.
    pub capabilities: Value,
}

impl From<&ServerPeerInfo> for ServerInfo {
    fn from(info: &ServerPeerInfo) -> Self {
        Self {
            protocol_version: info.protocol_version.as_str().to_owned(),
            implementation: info.server_info.clone(),
            instructions: info.instructions.clone(),
            capabilities: serde_json::to_value(&info.capabilities).unwrap_or(Value::Null),
        }
    }
}

/// One open session with one MCP server.
///
/// It is not `Clone`: one session, one owner. Requests on it may run concurrently.
/// Dropping it closes the session; use [`Connection::close`] to wait for that.
pub struct Connection {
    service: rmcp::service::RunningService<RoleClient, ClientConfig>,
    limits: Limits,
    timeout: Duration,
    supported: Vec<ProtocolVersion>,
    max_list_pages: usize,
}

impl std::fmt::Debug for Connection {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Connection")
            .field("server", &self.server_info())
            .finish_non_exhaustive()
    }
}

impl Connection {
    fn check_protocol_version(&self) -> Result<(), Error> {
        let negotiated = self
            .service
            .peer()
            .peer_info()
            .map(|info| info.protocol_version.clone());
        match negotiated {
            Some(version) if self.supported.contains(&version) => Ok(()),
            Some(version) => Err(Error::UnsupportedProtocolVersion {
                version: version.as_str().to_owned(),
            }),
            None => Err(Error::Protocol {
                detail: "the handshake returned no server info",
            }),
        }
    }

    /// What the server said about itself in the handshake.
    pub fn server_info(&self) -> Option<ServerInfo> {
        self.service
            .peer()
            .peer_info()
            .map(|info| ServerInfo::from(info.as_ref()))
    }

    /// Lists every tool the server offers, following pagination to the end.
    ///
    /// The definitions are what the server publishes now; compare them with the
    /// approved [`PinnedSet`](crate::PinnedSet) to find what changed.
    ///
    /// # Errors
    ///
    /// [`Error::DuplicateToolName`] when the server names a tool twice,
    /// [`Error::PaginationLimit`] when it never stops returning a cursor,
    /// [`Error::Protocol`] when a definition cannot be hashed, and the request
    /// errors ([`Error::Timeout`], the network variants, [`Error::JsonRpc`]).
    pub async fn list_tools(&self) -> Result<Vec<ToolDefinition>, Error> {
        let mut tools = Vec::new();
        let mut cursor: Option<String> = None;
        let mut pages_left = self.max_list_pages;
        loop {
            // An absent `nextCursor` is the only way a listing ends (an empty string
            // is a valid cursor), so the walk needs a page cap.
            if pages_left == 0 {
                return Err(Error::PaginationLimit {
                    max_pages: self.max_list_pages,
                });
            }
            pages_left -= 1;
            let params = PaginatedRequestParams::default().with_cursor(cursor.take());
            let request = ClientRequest::ListToolsRequest(ListToolsRequest::with_param(params));
            let response = self.request(request).await?;
            let ServerResult::ListToolsResult(result) = response else {
                return Err(Error::Protocol {
                    detail: "unexpected response type",
                });
            };
            tools.extend(result.tools);
            if result.next_cursor.is_none() {
                return Self::definitions(tools);
            }
            cursor = result.next_cursor;
        }
    }

    /// Turns a complete listing into hashed definitions, refusing duplicate names.
    fn definitions(tools: Vec<rmcp::model::Tool>) -> Result<Vec<ToolDefinition>, Error> {
        let mut names = std::collections::BTreeSet::new();
        let mut definitions = Vec::with_capacity(tools.len());
        for tool in &tools {
            // Invariant: two tools with one name can never be told apart at call
            // time, so neither can be approved. Refuse the listing.
            if !names.insert(tool.name.to_string()) {
                return Err(Error::DuplicateToolName {
                    name: tool.name.to_string(),
                });
            }
            definitions.push(ToolDefinition::from_tool(tool).map_err(Error::from)?);
        }
        Ok(definitions)
    }

    /// Calls a tool and returns the server's answer.
    ///
    /// `arguments` is the JSON object the tool's input schema describes; `None`
    /// sends no `arguments` member. The result is a [`CallToolResponse`]: a complete
    /// result ([`result::normalize`] reduces it for the runtime), or, on protocol
    /// 2026-07-28, a request for more input or a background task, which the caller
    /// decides about. Everything in it is untrusted server output.
    ///
    /// # Errors
    ///
    /// [`Error::Timeout`] when the call exceeds [`Server::timeout`] (the request is
    /// cancelled towards the server), [`Error::AuthorizationRequired`] when the
    /// token was revoked mid-session, [`Error::JsonRpc`] when the server rejects the
    /// call, and the network variants. A tool that reports `isError` is a result,
    /// not an error.
    pub async fn call_tool(
        &self,
        name: &str,
        arguments: Option<serde_json::Map<String, Value>>,
    ) -> Result<CallToolResponse, Error> {
        let mut params = CallToolRequestParams::new(name.to_owned());
        if let Some(arguments) = arguments {
            params = params.with_arguments(arguments);
        }
        let response = self
            .request(ClientRequest::CallToolRequest(CallToolRequest::new(params)))
            .await?;
        result::outcome(response)
    }

    /// Sends one request with the server's request timeout and maps its failure.
    async fn request(&self, request: ClientRequest) -> Result<ServerResult, Error> {
        let handle = self
            .service
            .peer()
            .send_request_with_option(request, PeerRequestOptions::with_timeout(self.timeout))
            .await
            .map_err(|error| crate::error::from_service(error, &self.limits))?;
        handle
            .await_response()
            .await
            .map_err(|error| crate::error::from_service(error, &self.limits))
    }

    /// Closes the session and waits (briefly) for the transport to finish.
    ///
    /// # Errors
    ///
    /// [`Error::Internal`] when the background task did not finish in time. The
    /// session is closed either way.
    pub async fn close(mut self) -> Result<(), Error> {
        self.service
            .close_with_timeout(Duration::from_secs(2))
            .await
            .map(|_| ())
            .map_err(|_| Error::Internal {
                detail: "the transport did not stop in time",
            })
    }
}
