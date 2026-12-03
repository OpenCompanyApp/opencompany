//! The OAuth HTTP client: every request the OAuth state machine makes, through `SafeClient`.
//!
//! `rmcp`'s auth module never opens a connection itself. It hands each request to an
//! [`OAuthHttpClient`], which is where the network policy goes: protected resource
//! metadata, authorization server metadata, dynamic client registration, the token
//! exchange and every refresh pass through here. The URLs come from documents the
//! servers wrote, so each one is checked as it is used, not once up front:
//! [`SafeClient::execute`] runs the full URL policy (scheme, embedded credentials,
//! literal addresses, local and metadata host names, ports) before sending, and the
//! client's resolver filters every DNS answer at connect time.
//!
//! # Redirects
//!
//! The MCP client never follows a redirect, because a redirect can bounce a POST with
//! its `Authorization` header to an internal address. OAuth needs a little more: an
//! authorization server may legitimately redirect a registration or metadata request
//! within its own origin. The rule here is therefore narrower than a browser's:
//!
//! * `Stop` returns the 3xx response untouched. `rmcp` uses it for discovery and
//!   follows same-origin redirects itself, re-checking each hop.
//! * `Follow` follows a redirect only while it stays on the **same origin** and only
//!   when the request has no body or the status preserves the method (307, 308). A
//!   cross-origin redirect, or one that would turn a POST into a GET, is returned
//!   unanswered so the caller sees the status. A registration body, an authorization
//!   code or a client secret never leaves the origin it was addressed to.
//!
//! # Bodies
//!
//! Bodies are read through `read_bounded`, which stops at the cap and drops the
//! connection, so a hostile endpoint cannot exhaust memory.

use oauth2::http::header::LOCATION;
use rmcp::transport::auth::{
    OAuthHttpClient, OAuthHttpClientError, OAuthHttpClientFuture, OAuthHttpRedirectPolicy,
    OAuthHttpRequest,
};

use crate::error::Error;
use net::SafeClient;

/// Largest OAuth response body read: metadata documents and token responses are a
/// few kilobytes. Matches the bound `rmcp`'s own client applies.
pub const MAX_OAUTH_RESPONSE_BYTES: usize = 1024 * 1024;

/// Most redirects followed for one `Follow` request.
pub(crate) const MAX_REDIRECT_HOPS: usize = 10;

/// An [`OAuthHttpClient`] whose requests all go through one [`SafeClient`].
///
/// Build it with [`SafeOAuthHttpClient::new`]; the crate passes it to
/// `AuthorizationManager::new_with_oauth_http_client` and uses
/// `SafeOAuthHttpClient::send` for the one request it makes on its own (dynamic
/// client registration).
#[derive(Clone)]
pub struct SafeOAuthHttpClient {
    http: SafeClient,
    max_body: usize,
}

impl std::fmt::Debug for SafeOAuthHttpClient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SafeOAuthHttpClient")
            .field("max_body", &self.max_body)
            .finish_non_exhaustive()
    }
}

impl SafeOAuthHttpClient {
    /// Wraps `http` with the default body cap ([`MAX_OAUTH_RESPONSE_BYTES`]).
    pub fn new(http: SafeClient) -> Self {
        Self {
            http,
            max_body: MAX_OAUTH_RESPONSE_BYTES,
        }
    }

    /// Sends one OAuth request and honours its redirect policy.
    ///
    /// # Errors
    ///
    /// [`Error::Blocked`] when the policy refuses the URL or a redirect target,
    /// [`Error::InvalidUrl`] when the request's URI is relative, [`Error::TooLarge`]
    /// when the body exceeds the cap, and the network variants otherwise. A redirect
    /// that is not followed is not an error: the 3xx response is returned.
    pub(crate) async fn send(
        &self,
        request: oauth2::HttpRequest,
        redirect_policy: OAuthHttpRedirectPolicy,
    ) -> Result<oauth2::HttpResponse, Error> {
        let (method, headers, body, url) = split(request)?;
        let first_origin = origin_of(&url);
        let mut current = url;
        let mut hops = 0;
        loop {
            let mut builder = self
                .http
                .reqwest_client()
                .request(method.clone(), current.clone());
            for (name, value) in &headers {
                builder = builder.header(name.clone(), value.clone());
            }
            let outbound = builder
                .body(body.clone())
                .build()
                .map_err(|_| Error::InvalidUrl)?;
            // Invariant: the only door a request leaves through. It re-checks the URL,
            // which is what makes a redirect target as guarded as the first request.
            let response = self.http.execute(outbound).await?;

            let follow = matches!(redirect_policy, OAuthHttpRedirectPolicy::Follow)
                && response.status().is_redirection();
            let Some(location) = follow
                .then(|| response.headers().get(LOCATION))
                .flatten()
                .and_then(|value| value.to_str().ok())
            else {
                return read_bounded(response, self.max_body).await;
            };
            let next = match current.join(location) {
                Ok(next) => next,
                // An unusable Location is the server's problem; report its response.
                Err(_) => return read_bounded(response, self.max_body).await,
            };
            if origin_of(&next) != first_origin
                || hops >= MAX_REDIRECT_HOPS
                || !(body.is_empty() || matches!(response.status().as_u16(), 307 | 308))
            {
                return read_bounded(response, self.max_body).await;
            }
            hops += 1;
            current = next;
        }
    }
}

impl OAuthHttpClient for SafeOAuthHttpClient {
    fn execute(&self, request: OAuthHttpRequest) -> OAuthHttpClientFuture<'_> {
        // The trait borrows `self` for the future's lifetime; the client is cloned
        // into the future so the boxed future is free of that borrow.
        let this = self.clone();
        Box::pin(async move {
            // `rmcp` suggests a timeout; the client's own total timeout applies.
            let redirect_policy = request.redirect_policy;
            let request = request.request;
            this.send(request, redirect_policy)
                .await
                .map_err(|error| Box::new(error) as OAuthHttpClientError)
        })
    }
}

/// Takes a request apart into the pieces needed to rebuild it per redirect hop.
///
/// The body is kept as plain bytes so the identical request can be resent to a
/// same-origin redirect target.
fn split(
    request: oauth2::HttpRequest,
) -> Result<(reqwest::Method, oauth2::http::HeaderMap, Vec<u8>, url::Url), Error> {
    let (parts, body) = request.into_parts();
    let url = url::Url::parse(&parts.uri.to_string()).map_err(|_| Error::InvalidUrl)?;
    let method = reqwest::Method::from_bytes(parts.method.as_str().as_bytes())
        .map_err(|_| Error::InvalidUrl)?;
    Ok((method, parts.headers, body, url))
}

/// The `(scheme, host, effective port)` triple two URLs must share for a redirect to
/// be followed.
fn origin_of(url: &url::Url) -> (String, String, u16) {
    (
        url.scheme().to_owned(),
        url.host_str().unwrap_or_default().to_ascii_lowercase(),
        url.port_or_known_default().unwrap_or(80),
    )
}

/// Reads a response body up to `max_body` bytes into an `oauth2` response.
///
/// # Errors
///
/// [`Error::TooLarge`] once the body passes the cap; the connection is dropped so the
/// rest is never received. Network failures while streaming are the usual variants.
pub(crate) async fn read_bounded(
    response: reqwest::Response,
    max_body: usize,
) -> Result<oauth2::HttpResponse, Error> {
    let status = oauth2::http::StatusCode::from_u16(response.status().as_u16()).map_err(|_| {
        Error::Internal {
            detail: "invalid HTTP status",
        }
    })?;
    let mut builder = oauth2::http::Response::builder()
        .status(status)
        .version(response.version());
    for (name, value) in response.headers() {
        builder = builder.header(name, value);
    }
    let mut body = Vec::new();
    if let Some(length) = response.content_length()
        && length > max_body as u64
    {
        return Err(Error::TooLarge {
            limit: max_body as u64,
        });
    }
    let mut response = response;
    while let Some(chunk) = response.chunk().await.map_err(crate::error::from_reqwest)? {
        if chunk.len() > max_body.saturating_sub(body.len()) {
            return Err(Error::TooLarge {
                limit: max_body as u64,
            });
        }
        body.extend_from_slice(&chunk);
    }
    builder.body(body).map_err(|_| Error::Internal {
        detail: "invalid HTTP response headers",
    })
}
