//! The client everything goes through.
//!
//! [`SafeClient`] owns one `reqwest::Client` that is built so that it cannot be pointed at a
//! private address: a filtering resolver, no proxy, a redirect policy that re-validates every
//! hop, and timeouts. On top of it, the client checks each URL's literal host before the
//! request exists, and offers a response-size cap that is enforced while the body streams.
//!
//! Three doors lead out of this module:
//!
//! * [`SafeClient::request`] and friends return this crate's own [`RequestBuilder`], whose
//!   `send` methods check the URL again and return [`Error`]. This is the intended door.
//! * [`SafeClient::execute`] sends a `reqwest::Request` built anywhere, after the same check.
//! * [`SafeClient::reqwest_client`] hands out the underlying client for libraries that insist
//!   on a `reqwest::Client` (`rmcp`, `oauth2`, `crates/ai`). It filters DNS answers, follows
//!   no or re-validated redirects and uses no proxy, but it cannot see IP literals: hyper-util
//!   connects to a literal host without asking a resolver. Callers on this door run
//!   [`NetPolicy::check_url`] themselves, and [`policy_denial`] turns a resolver refusal back
//!   into a typed error.

use std::error::Error as StdError;
use std::fmt;
use std::io;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::Duration;

use bytes::{Bytes, BytesMut};
use futures_util::{Stream, StreamExt};
use reqwest::header::{HeaderMap, HeaderName, HeaderValue};
use reqwest::{Body, IntoUrl, Method, StatusCode, Url};

use crate::addr::AddressClass;
use crate::error::{DeniedAddress, Error, Reason, TransportError, TransportKind};
use crate::policy::{NetPolicy, RedirectPolicy};
use crate::resolve::{HickoryLookup, Lookup, ResolveFailure, SafeResolver};

/// The HTTP client with the network policy built in.
///
/// Clone it freely: every clone shares one connection pool and one resolver.
///
/// The request builders it hands out ([`RequestBuilder`]) are the ones to send requests
/// with: their `send` methods return this crate's [`Error`]. The underlying
/// [`reqwest::Client`](SafeClient::reqwest_client) is available for libraries that need the
/// raw type; see its documentation for the one rule that door cannot enforce.
#[derive(Clone, Debug)]
pub struct SafeClient {
    http: reqwest::Client,
    policy: Arc<NetPolicy>,
}

impl SafeClient {
    /// Builds a client from `policy`, resolving names with the system's DNS configuration.
    ///
    /// # Errors
    ///
    /// [`Error::InvalidPolicy`] for a zero timeout, and
    /// [`Error::Transport`] when the system resolver configuration or the TLS backend could
    /// not be initialised.
    pub fn new(policy: NetPolicy) -> Result<Self, Error> {
        Self::with_lookup(policy, Arc::new(HickoryLookup::from_system_conf()?))
    }

    /// Builds a client from `policy` that resolves names through `lookup`.
    ///
    /// Use it for a resolver of your own (DNS over HTTPS, a corporate resolver) and in
    /// tests, where [`StaticLookup`](crate::StaticLookup) maps host names to chosen addresses
    /// without touching the network.
    ///
    /// # Errors
    ///
    /// [`Error::InvalidPolicy`] for a zero timeout, and
    /// [`Error::Transport`] when the TLS backend could not be initialised.
    pub fn with_lookup(policy: NetPolicy, lookup: Arc<dyn Lookup>) -> Result<Self, Error> {
        policy.validate()?;

        let policy = Arc::new(policy);
        let http = reqwest::Client::builder()
            // Invariant: the next five settings are what make this client safe to hand to a
            // library that builds its own URLs. None of them may be dropped or made optional.
            //
            // A proxy would resolve the proxy's address, not the target's, and would then
            // connect to the target from wherever the proxy runs: the resolver filter would
            // never see the real destination.
            .no_proxy()
            // Redirects are either not followed, or every hop goes through the same URL rules.
            .redirect(redirect_policy(Arc::clone(&policy)))
            // Every host name is resolved through the filtering resolver, at connect time.
            .dns_resolver(SafeResolver::new(Arc::clone(&policy), lookup))
            .connect_timeout(policy.connect_timeout_limit())
            .timeout(policy.total_timeout_limit())
            // A `Referer` header would disclose the previous URL's path and query to the
            // redirect target.
            .referer(false)
            .build()
            .map_err(TransportError::from_reqwest)?;

        Ok(SafeClient { http, policy })
    }

    /// The policy this client enforces.
    pub fn policy(&self) -> &NetPolicy {
        &self.policy
    }

    /// The underlying `reqwest::Client`, for libraries that require one.
    ///
    /// # Safety of the raw client
    ///
    /// It resolves every host name through the filtering resolver, so a name that answers
    /// with a private address is refused at connect time. It does **not** check IP literals
    /// (`http://127.0.0.1/` connects): for a literal host the HTTP connector never asks a
    /// resolver. Run [`NetPolicy::check_url`] on every URL before giving it to this client,
    /// and use [`policy_denial`] to tell a policy refusal from a network failure.
    pub fn reqwest_client(&self) -> &reqwest::Client {
        &self.http
    }

    /// Starts a `GET` request. See [`SafeClient::request`].
    pub fn get(&self, url: impl IntoUrl) -> Result<RequestBuilder, Error> {
        self.request(Method::GET, url)
    }

    /// Starts a `POST` request. See [`SafeClient::request`].
    pub fn post(&self, url: impl IntoUrl) -> Result<RequestBuilder, Error> {
        self.request(Method::POST, url)
    }

    /// Starts a `PUT` request. See [`SafeClient::request`].
    pub fn put(&self, url: impl IntoUrl) -> Result<RequestBuilder, Error> {
        self.request(Method::PUT, url)
    }

    /// Starts a `PATCH` request. See [`SafeClient::request`].
    pub fn patch(&self, url: impl IntoUrl) -> Result<RequestBuilder, Error> {
        self.request(Method::PATCH, url)
    }

    /// Starts a `DELETE` request. See [`SafeClient::request`].
    pub fn delete(&self, url: impl IntoUrl) -> Result<RequestBuilder, Error> {
        self.request(Method::DELETE, url)
    }

    /// Starts a `HEAD` request. See [`SafeClient::request`].
    pub fn head(&self, url: impl IntoUrl) -> Result<RequestBuilder, Error> {
        self.request(Method::HEAD, url)
    }

    /// Starts a request and returns a builder for headers and body.
    ///
    /// The URL is checked here, so a refused URL fails before any header work is done, and
    /// once more when the request is sent.
    ///
    /// # Errors
    ///
    /// [`Error::InvalidUrl`] when the text is not a URL, [`Error::Blocked`] when the policy
    /// refuses it.
    pub fn request(&self, method: Method, url: impl IntoUrl) -> Result<RequestBuilder, Error> {
        // The parse error itself is dropped: its text may quote a credential.
        let parsed = url.into_url().map_err(|_| Error::InvalidUrl)?;
        self.policy.check_url(&parsed)?;
        Ok(RequestBuilder {
            client: self.clone(),
            inner: self.http.request(method, parsed),
        })
    }

    /// Sends a `reqwest::Request` built anywhere, after checking its URL.
    ///
    /// This is the one door a request leaves through. Use it for a request that was built
    /// with reqwest's own builder (from [`RequestBuilder::into_reqwest`], or by a library).
    ///
    /// The body is not size-limited on this path.
    ///
    /// # Errors
    ///
    /// [`Error::Blocked`] when the policy refuses the URL, a redirect target, or every
    /// address a host name resolves to. [`Error::TooManyRedirects`] when a chain is longer
    /// than the policy allows. [`Error::Transport`] for every network failure.
    pub async fn execute(&self, request: reqwest::Request) -> Result<reqwest::Response, Error> {
        self.policy.check_url(request.url())?;
        self.http.execute(request).await.map_err(classify)
    }
}

/// A request being built: the builder [`SafeClient::request`] returns.
///
/// Headers, authentication and body are set as on reqwest's builder. Sending goes through
/// [`RequestBuilder::send`], [`RequestBuilder::send_capped`] or [`RequestBuilder::fetch_bytes`],
/// which check the URL once more and return this crate's [`Error`].
///
/// There is deliberately no `json` or `form` helper: serialise the body and pass it to
/// [`RequestBuilder::body`] with the content type. This crate stays free of JSON
/// dependencies that way.
#[derive(Debug)]
pub struct RequestBuilder {
    client: SafeClient,
    inner: reqwest::RequestBuilder,
}

impl RequestBuilder {
    /// Adds a `Header` to the request. An invalid value is reported when the request is sent.
    pub fn header<K, V>(mut self, key: K, value: V) -> Self
    where
        HeaderName: TryFrom<K>,
        <HeaderName as TryFrom<K>>::Error: Into<http::Error>,
        HeaderValue: TryFrom<V>,
        <HeaderValue as TryFrom<V>>::Error: Into<http::Error>,
    {
        self.inner = self.inner.header(key, value);
        self
    }

    /// Replaces all the headers with `headers`.
    pub fn headers(mut self, headers: HeaderMap) -> Self {
        self.inner = self.inner.headers(headers);
        self
    }

    /// Sets the `Authorization` header to basic auth with the given user name and password.
    pub fn basic_auth(self, username: &str, password: Option<&str>) -> Self {
        Self {
            client: self.client,
            inner: self.inner.basic_auth(username, password),
        }
    }

    /// Sets the `Authorization` header to a bearer token.
    pub fn bearer_auth(self, token: &str) -> Self {
        Self {
            client: self.client,
            inner: self.inner.bearer_auth(token),
        }
    }

    /// Sets the request body.
    pub fn body(self, body: impl Into<Body>) -> Self {
        Self {
            client: self.client,
            inner: self.inner.body(body),
        }
    }

    /// Overrides the client's total timeout for this request, including the response body.
    pub fn timeout(self, timeout: Duration) -> Self {
        Self {
            client: self.client,
            inner: self.inner.timeout(timeout),
        }
    }

    /// Produces the request without sending it. Send it with [`SafeClient::execute`].
    ///
    /// # Errors
    ///
    /// [`Error::Transport`] with [`TransportKind::Build`] when a header value was invalid.
    pub fn build(self) -> Result<reqwest::Request, Error> {
        self.inner
            .build()
            .map_err(TransportError::from_reqwest)
            .map_err(Error::Transport)
    }

    /// Hands the request over to reqwest's own builder, for anything this type does not
    /// forward. Send the result through [`SafeClient::execute`], not reqwest's `send`, to
    /// keep the typed error and the final URL check.
    pub fn into_reqwest(self) -> reqwest::RequestBuilder {
        self.inner
    }

    /// Sends the request, following the policy's redirect setting, and returns the response
    /// with its body unread.
    ///
    /// The body is not size-limited on this path: read it through [`Self::send_capped`] when
    /// the size is not otherwise known to be bounded.
    ///
    /// # Errors
    ///
    /// [`Error::Blocked`] when the policy refuses the URL, a redirect target, or every
    /// address a host name resolves to. [`Error::TooManyRedirects`] when a chain is longer
    /// than the policy allows. [`Error::Transport`] for every network failure.
    pub async fn send(self) -> Result<reqwest::Response, Error> {
        let Self { client, inner } = self;
        let request = inner
            .build()
            .map_err(TransportError::from_reqwest)
            .map_err(Error::Transport)?;
        client.execute(request).await
    }

    /// Like [`RequestBuilder::send`], with the response body capped at `max_bytes`.
    ///
    /// A `Content-Length` above the cap is refused without reading the body. Otherwise the
    /// cap is enforced while the body streams: reading past it fails with
    /// [`Error::TooLarge`] and drops the connection, so a server that lies about its length,
    /// or streams without end, cannot make the process buffer more than the cap plus one
    /// chunk.
    pub async fn send_capped(self, max_bytes: u64) -> Result<CappedResponse, Error> {
        let response = self.send().await?;
        if response
            .content_length()
            .is_some_and(|length| length > max_bytes)
        {
            return Err(Error::TooLarge { limit: max_bytes });
        }
        Ok(CappedResponse::new(response, max_bytes))
    }

    /// Sends the request and reads the whole body, failing with [`Error::TooLarge`] once it
    /// exceeds `max_bytes`.
    ///
    /// The status is not an error: callers decide what a 4xx or 5xx means for them.
    pub async fn fetch_bytes(self, max_bytes: u64) -> Result<Fetched, Error> {
        let response = self.send_capped(max_bytes).await?;
        response.fetch().await
    }
}

/// The policy error behind a failure of the raw [`reqwest::Client`], if there was one.
///
/// Returns the [`Error`] the policy produced: a host name whose addresses were all refused
/// ([`Error::Blocked`]), a redirect target the policy refused, or a chain that was too long.
/// `None` when the request failed for a network reason.
pub fn policy_denial(error: &reqwest::Error) -> Option<Error> {
    if let Some(ResolveFailure::Blocked { host, ip, class }) =
        find_in_chain::<ResolveFailure>(error)
    {
        return Some(blocked_address(host, *ip, *class));
    }
    find_in_chain::<Error>(error).cloned()
}

/// Builds reqwest's redirect policy from the network policy.
fn redirect_policy(policy: Arc<NetPolicy>) -> reqwest::redirect::Policy {
    match policy.redirect_policy() {
        RedirectPolicy::None | RedirectPolicy::Revalidate { max_hops: 0 } => {
            reqwest::redirect::Policy::none()
        }
        RedirectPolicy::Revalidate { max_hops } => {
            reqwest::redirect::Policy::custom(move |attempt| {
                // reqwest lists the initial URL in `previous`, so the first redirect sees
                // one entry.
                if attempt.previous().len() > max_hops {
                    return attempt.error(Error::TooManyRedirects { limit: max_hops });
                }
                // Same rules as the first request. The new host is resolved through the same
                // client, so its addresses go through the same filter.
                match policy.check_url(attempt.url()) {
                    Ok(()) => attempt.follow(),
                    Err(error) => attempt.error(error),
                }
            })
        }
    }
}

/// Turns a `reqwest` failure into the crate's error.
///
/// Policy decisions made below reqwest (the resolver refusing every address, the redirect
/// policy refusing a hop) are recovered from the cause chain and returned as themselves; the
/// rest is a URL-free [`TransportError`].
fn classify(error: reqwest::Error) -> Error {
    if let Some(policy_error) = policy_denial(&error) {
        return policy_error;
    }
    if let Some(failure) = find_in_chain::<ResolveFailure>(&error) {
        return TransportError::new(TransportKind::Dns, failure.to_string()).into();
    }
    TransportError::from_reqwest(error).into()
}

fn blocked_address(host: &str, ip: std::net::IpAddr, class: AddressClass) -> Error {
    Error::Blocked(Reason::Address {
        denied: DeniedAddress {
            host: host.to_owned(),
            ip,
            class,
        },
    })
}

/// Finds a `T` anywhere in an error's cause chain.
///
/// `io::Error::source` reports the wrapped error's own source and skips the wrapped error
/// itself, so at an `io::Error` the walk follows the wrapping instead of `source`.
fn find_in_chain<'a, T: StdError + 'static>(error: &'a (dyn StdError + 'static)) -> Option<&'a T> {
    let mut current = Some(error);
    loop {
        let error = current?;
        if let Some(found) = error.downcast_ref::<T>() {
            return Some(found);
        }
        current = match error.downcast_ref::<io::Error>() {
            Some(io_error) => io_error
                .get_ref()
                .map(|wrapped| wrapped as &(dyn StdError + 'static)),
            None => error.source(),
        };
    }
}

/// A response whose body is capped while it streams.
///
/// Built by [`RequestBuilder::send_capped`]. Headers and status are available before the
/// body is read; take the body with [`CappedResponse::into_body`] (a [`Stream`]) or
/// [`CappedResponse::bytes`]. There is no way to read past the cap through this type.
#[derive(Debug)]
pub struct CappedResponse {
    response: reqwest::Response,
    limit: u64,
}

impl CappedResponse {
    fn new(response: reqwest::Response, limit: u64) -> Self {
        Self { response, limit }
    }

    /// The status code.
    pub fn status(&self) -> StatusCode {
        self.response.status()
    }

    /// The response headers.
    pub fn headers(&self) -> &HeaderMap {
        self.response.headers()
    }

    /// The final URL: after any redirects the policy allowed.
    pub fn url(&self) -> &Url {
        self.response.url()
    }

    /// The cap, in bytes.
    pub fn limit(&self) -> u64 {
        self.limit
    }

    /// Takes the body as a stream that fails with [`Error::TooLarge`] one byte past the cap.
    pub fn into_body(self) -> CappedBody {
        CappedBody::new(self.response, self.limit)
    }

    /// Reads the whole body, failing with [`Error::TooLarge`] once it exceeds the cap.
    pub async fn bytes(self) -> Result<Bytes, Error> {
        self.into_body().collect().await
    }

    async fn fetch(self) -> Result<Fetched, Error> {
        let status = self.response.status();
        let headers = self.response.headers().clone();
        let url = self.response.url().clone();
        let bytes = self.into_body().collect().await?;
        Ok(Fetched {
            status,
            headers,
            url,
            bytes,
        })
    }
}

/// A response body read through [`RequestBuilder::fetch_bytes`].
#[derive(Debug, Clone)]
pub struct Fetched {
    /// The status code. Not an error on its own.
    pub status: StatusCode,
    /// The response headers.
    pub headers: HeaderMap,
    /// The final URL: after any redirects the policy allowed.
    pub url: Url,
    /// The body, at most as long as the cap.
    pub bytes: Bytes,
}

/// The body of a [`CappedResponse`], as a stream that enforces the cap.
///
/// The items are body chunks in order. Reading one byte past the cap yields
/// [`Error::TooLarge`] and ends the stream; the connection is dropped, so the rest of the
/// body is never received. The client's total timeout keeps running while the body streams,
/// and surfaces as [`Error::Transport`] with [`TransportKind::Timeout`].
pub struct CappedBody {
    inner: Pin<Box<dyn Stream<Item = reqwest::Result<Bytes>> + Send>>,
    seen: u64,
    limit: u64,
    finished: bool,
}

impl fmt::Debug for CappedBody {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // The stream is not printed: it holds response content.
        f.debug_struct("CappedBody")
            .field("seen", &self.seen)
            .field("limit", &self.limit)
            .field("finished", &self.finished)
            .finish()
    }
}

impl CappedBody {
    fn new(response: reqwest::Response, limit: u64) -> Self {
        CappedBody {
            inner: Box::pin(response.bytes_stream()),
            seen: 0,
            limit,
            finished: false,
        }
    }

    /// The cap, in bytes.
    pub fn limit(&self) -> u64 {
        self.limit
    }

    /// Reads the rest of the body, failing with [`Error::TooLarge`] once it exceeds the cap.
    pub async fn collect(mut self) -> Result<Bytes, Error> {
        // The common case is a body that arrives as one chunk; it is returned without a copy.
        let mut first: Option<Bytes> = None;
        let mut rest = BytesMut::new();
        while let Some(chunk) = self.next().await {
            let chunk = chunk?;
            if first.is_none() && rest.is_empty() {
                first = Some(chunk);
            } else {
                rest.extend_from_slice(&chunk);
            }
        }
        match first {
            Some(single) if rest.is_empty() => Ok(single),
            Some(first) => {
                let mut whole = BytesMut::with_capacity(first.len() + rest.len());
                whole.extend_from_slice(&first);
                whole.extend_from_slice(&rest);
                Ok(whole.freeze())
            }
            None => Ok(Bytes::new()),
        }
    }
}

impl Stream for CappedBody {
    type Item = Result<Bytes, Error>;

    fn poll_next(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        let this = self.get_mut();
        if this.finished {
            return Poll::Ready(None);
        }

        match this.inner.as_mut().poll_next(cx) {
            Poll::Ready(Some(Ok(chunk))) => {
                // Invariant: `seen` never exceeds `limit`; the first chunk that would cross
                // it ends the stream, and the chunk itself is dropped unread.
                if chunk.len() as u64 > this.limit - this.seen {
                    this.finished = true;
                    Poll::Ready(Some(Err(Error::TooLarge { limit: this.limit })))
                } else {
                    this.seen += chunk.len() as u64;
                    Poll::Ready(Some(Ok(chunk)))
                }
            }
            // reqwest's body errors embed the request URL; they are reduced like every
            // other transport failure.
            Poll::Ready(Some(Err(error))) => {
                this.finished = true;
                Poll::Ready(Some(Err(TransportError::from_reqwest(error).into())))
            }
            Poll::Ready(None) => Poll::Ready(None),
            Poll::Pending => Poll::Pending,
        }
    }
}

#[cfg(test)]
mod tests {
    use futures_util::stream;

    use super::*;

    /// A real `reqwest::Error`, carrying a URL with a path, a query and a credential.
    fn reqwest_error_with_secret_url() -> reqwest::Error {
        let client = reqwest::Client::builder().build().expect("client builds");
        client
            .get("http://user:secret@example.com/private/path?token=abc")
            // A header value with a newline cannot be built, which fails `build()` after
            // the URL was attached to the error.
            .header("x-test", "bad\nvalue")
            .build()
            .expect_err("an invalid header value cannot be built")
    }

    /// Reports another error as its `source`, the way hyper-util's connect error does.
    #[derive(Debug)]
    struct Outer(Box<dyn StdError + Send + Sync>);

    impl fmt::Display for Outer {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str("outer")
        }
    }

    impl StdError for Outer {
        fn source(&self) -> Option<&(dyn StdError + 'static)> {
            Some(&*self.0)
        }
    }

    fn no_address() -> ResolveFailure {
        ResolveFailure::NoAddress {
            host: "a.example".to_owned(),
        }
    }

    /// hyper-util wraps the resolver's failure in an `io::Error`, and the resolver's own
    /// lookup failure is another `io::Error` inside it; the walk must see through both.
    #[test]
    fn find_in_chain_unwraps_nested_io_errors() {
        let outer: Box<dyn StdError + Send + Sync> =
            Box::new(io::Error::other(io::Error::other(no_address())));
        let found = find_in_chain::<ResolveFailure>(&*outer).expect("the failure is found");
        assert_eq!(found.host(), "a.example");
        assert!(find_in_chain::<Error>(&*outer).is_none());
    }

    #[test]
    fn find_in_chain_follows_plain_sources() {
        let plain = Outer(Box::new(no_address()));
        assert!(find_in_chain::<ResolveFailure>(&plain).is_some());

        let nested = Outer(Box::new(io::Error::other(Outer(Box::new(no_address())))));
        assert!(find_in_chain::<ResolveFailure>(&nested).is_some());
    }

    #[test]
    fn policy_denial_is_none_for_ordinary_failures() {
        // (A refused resolution is recovered through a real request in tests/client.rs.)
        assert!(policy_denial(&reqwest_error_with_secret_url()).is_none());
    }

    #[test]
    fn transport_errors_never_carry_the_url() {
        let transport = TransportError::from_reqwest(reqwest_error_with_secret_url());
        assert_eq!(transport.kind(), TransportKind::Build);
        for text in [transport.to_string(), format!("{transport:?}")] {
            for secret in ["secret", "token", "private", "example.com"] {
                assert!(
                    !text.contains(secret),
                    "{text:?} must not contain {secret:?}"
                );
            }
        }
    }

    #[test]
    fn transport_details_are_bounded() {
        let detail = "é".repeat(5000);
        let transport = TransportError::new(TransportKind::Request, detail);
        assert_eq!(transport.detail().chars().count(), 1025);
        assert!(transport.detail().ends_with('…'));
        let short = TransportError::new(TransportKind::Request, "x".to_owned());
        assert_eq!(short.to_string(), "request failed: x");
        let empty = TransportError::new(TransportKind::Timeout, String::new());
        assert_eq!(empty.to_string(), "timed out");
    }

    fn body(chunks: Vec<reqwest::Result<Bytes>>, limit: u64) -> CappedBody {
        CappedBody {
            inner: Box::pin(stream::iter(chunks)),
            seen: 0,
            limit,
            finished: false,
        }
    }

    fn chunk(len: usize) -> reqwest::Result<Bytes> {
        Ok(Bytes::from(vec![b'x'; len]))
    }

    async fn items(body: CappedBody) -> Vec<Result<usize, Error>> {
        body.map(|item| item.map(|chunk| chunk.len()))
            .collect()
            .await
    }

    /// A body that fits is passed through chunk by chunk, and a body that ends exactly at
    /// the cap is complete.
    #[tokio::test]
    async fn chunks_up_to_the_cap_pass() {
        assert_eq!(
            items(body(vec![chunk(15), chunk(5)], 20)).await,
            [Ok(15), Ok(5)]
        );
        assert_eq!(
            body(vec![chunk(15), chunk(5)], 20)
                .collect()
                .await
                .unwrap()
                .len(),
            20
        );
    }

    /// The chunk that crosses the cap is dropped and ends the stream with `TooLarge`;
    /// nothing after it is read.
    #[tokio::test]
    async fn a_chunk_that_crosses_the_cap_ends_the_stream_with_too_large() {
        assert_eq!(
            items(body(vec![chunk(15), chunk(10), chunk(1)], 20)).await,
            [Ok(15), Err(Error::TooLarge { limit: 20 })]
        );
        assert_eq!(
            items(body(vec![chunk(1)], 0)).await,
            [Err(Error::TooLarge { limit: 0 })]
        );
    }

    #[tokio::test]
    async fn an_empty_body_passes_a_zero_cap() {
        assert_eq!(body(vec![], 0).collect().await.unwrap().len(), 0);
        assert_eq!(
            body(vec![chunk(0), chunk(0)], 0)
                .collect()
                .await
                .unwrap()
                .len(),
            0
        );
    }

    #[tokio::test]
    async fn an_inner_error_is_a_transport_error_without_the_url() {
        let items = items(body(vec![Err(reqwest_error_with_secret_url())], 10)).await;
        assert!(matches!(
            &items[..],
            [Err(Error::Transport(transport))] if transport.kind() == TransportKind::Build
        ));
        assert!(!format!("{:?}", items[0]).contains("secret"));
    }

    #[test]
    fn debug_output_of_a_body_carries_no_content() {
        let body = body(vec![chunk(3)], 10);
        assert_eq!(
            format!("{body:?}"),
            "CappedBody { seen: 0, limit: 10, finished: false }"
        );
    }
}
