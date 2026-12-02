//! Building `rmcp`'s Streamable HTTP transport over the [`SafeClient`].
//!
//! The transport is `rmcp`'s own, unchanged: session ids, the `MCP-Protocol-Version`
//! header, SSE and JSON responses, resuming an interrupted stream, re-initializing an
//! expired session. This module only decides what it sends and how much it reads:
//!
//! * The HTTP client inside it is the `reqwest::Client` that [`SafeClient`] built, so
//!   the network policy applies to every request (see [`client`](crate::client) for
//!   the one rule the caller keeps: checking the endpoint before the transport
//!   exists). This crate never builds a `reqwest::Client` of its own.
//! * The endpoint is the URL string that was checked, and nothing else.
//! * Redirects are never followed, because the network policy's default is to return
//!   a 3xx; the transport surfaces it as [`Error::Redirect`](crate::Error).
//! * Byte limits from [`Limits`] are handed to `rmcp`, which enforces them before it
//!   parses anything.
//!
//! Only the Streamable HTTP transport of MCP 2025-03-26 and later is here. The legacy
//! HTTP+SSE transport of 2024-11-05 (a GET stream plus a separate POST endpoint) is
//! not: the PHP client never supported SSE-only servers either (it posted to one URL
//! and accepted an SSE *response*), so no server that worked before stops working.

use http::{HeaderName, HeaderValue};
use rmcp::transport::auth::{AuthClient, AuthorizationManager};
use rmcp::transport::streamable_http_client::{
    StreamableHttpClientTransport, StreamableHttpClientTransportConfig,
};

use crate::client::{Authentication, Limits, Server};
use crate::error::Error;
use net::SafeClient;

/// The transport for a server authenticated with a static credential or none.
pub(crate) fn plain(
    http: &SafeClient,
    server: &Server,
    limits: Limits,
) -> Result<StreamableHttpClientTransport<reqwest::Client>, Error> {
    let mut config = config(server, limits);
    match server.authentication() {
        Authentication::None | Authentication::OAuth => {}
        Authentication::Bearer(token) => config = config.auth_header(token.expose()),
        Authentication::Header { name, value } => {
            // Both were validated when the authentication was built.
            let header_name =
                HeaderName::from_bytes(name.as_bytes()).map_err(|_| Error::ReservedHeader {
                    name: name.to_ascii_lowercase(),
                })?;
            let mut header_value =
                HeaderValue::from_str(value.expose()).map_err(|_| Error::ReservedHeader {
                    name: name.to_ascii_lowercase(),
                })?;
            header_value.set_sensitive(true);
            let mut headers = server.headers().clone();
            headers.insert(header_name, header_value);
            config = config.custom_headers(headers);
        }
    }
    Ok(StreamableHttpClientTransport::with_client(
        http.reqwest_client().clone(),
        config,
    ))
}

/// The transport for a server authenticated with OAuth: the same client, wrapped by
/// `rmcp`'s [`AuthClient`], which attaches the token from `manager` and refreshes it.
pub(crate) fn authorized(
    http: &SafeClient,
    server: &Server,
    limits: Limits,
    manager: AuthorizationManager,
) -> Result<StreamableHttpClientTransport<AuthClient<reqwest::Client>>, Error> {
    let backend = AuthClient::new(http.reqwest_client().clone(), manager);
    Ok(StreamableHttpClientTransport::with_client(
        backend,
        config(server, limits),
    ))
}

/// The transport configuration every server gets.
fn config(server: &Server, limits: Limits) -> StreamableHttpClientTransportConfig {
    StreamableHttpClientTransportConfig::with_uri(server.endpoint())
        .custom_headers(server.headers().clone())
        .max_json_response_size(limits.json_limit())
        .max_sse_event_size(limits.sse_limit())
        .max_error_response_size(limits.error_limit())
}
