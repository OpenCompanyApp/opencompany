//! Bounded provider and page requests. The production implementation uses SafeClient exclusively.

use std::{future::Future, pin::Pin, time::Duration};

use net::{Method, RedirectPolicy, SafeClient, Url};

use crate::{WebError, php_compat::json::php_json_encode, value_objects::JsonMap};

/// A boxed borrow-scoped operation for application implementations.
pub type WebFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// One HTTP request with an explicit timeout and maximum response size.
/// Headers may contain credentials, so this type deliberately omits Debug.
pub struct HttpRequest {
    /// HTTP method.
    pub method: Method,
    /// Destination URL.
    pub url: String,
    /// Headers to send.
    pub headers: Vec<(String, String)>,
    /// Encoded request body.
    pub body: String,
    /// Total request timeout.
    pub timeout: Duration,
    /// Maximum response bytes.
    pub max_bytes: u64,
}

impl HttpRequest {
    /// Construct a bounded GET.
    pub fn get(url: String, timeout: i64, max_bytes: u64) -> Self {
        Self {
            url,
            method: Method::GET,
            headers: Vec::new(),
            body: String::new(),
            timeout: Duration::from_secs(timeout.clamp(1, 120) as u64),
            max_bytes,
        }
    }

    /// Attach a PHP-compatible JSON body and content type.
    pub fn json(mut self, body: JsonMap) -> Self {
        self.method = Method::POST;
        self.body = php_json_encode(&body.into(), 0);
        self.header("Content-Type", "application/json");
        self
    }

    /// Add a request header.
    pub fn header(&mut self, name: &str, value: impl Into<String>) {
        self.headers.push((name.to_owned(), value.into()));
    }
}

/// A bounded HTTP response from a single hop.
pub struct HttpResponse {
    /// HTTP status code.
    pub status: u16,
    /// Case-insensitive response headers.
    pub headers: Vec<(String, String)>,
    /// Response bytes.
    pub body: Vec<u8>,
}

impl HttpResponse {
    /// Retrieve the first value for a case-insensitive header name.
    pub fn header(&self, name: &str) -> &str {
        self.headers
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .map_or("", |(_, value)| value)
    }

    /// Whether this hop returned a successful status.
    pub fn successful(&self) -> bool {
        (200..300).contains(&self.status)
    }
}

/// Single-hop HTTP boundary. Implementations must enforce response limits and disable redirects.
pub trait Egress: Send + Sync {
    /// Send a bounded request, without following redirects.
    fn send(&self, request: HttpRequest) -> WebFuture<'_, Result<HttpResponse, WebError>>;
}

/// Production single-hop transport. Direct fetch follows approved hops itself.
pub struct NetEgress(SafeClient);

impl NetEgress {
    /// Accept an operator-configured client with automatic redirects disabled.
    pub fn new(client: SafeClient) -> Result<Self, WebError> {
        if client.policy().redirect_policy() != RedirectPolicy::None {
            return Err(WebError::provider(
                "Web transport requires a single-hop client.",
            ));
        }
        Ok(Self(client))
    }
}

impl Egress for NetEgress {
    fn send(&self, request: HttpRequest) -> WebFuture<'_, Result<HttpResponse, WebError>> {
        Box::pin(async move {
            let url =
                Url::parse(&request.url).map_err(|_| WebError::permanent("Invalid HTTP URL."))?;
            let mut builder = self
                .0
                .request(request.method, url)
                .map_err(crate::safety::network_error)?
                .timeout(request.timeout);
            for (name, value) in request.headers {
                builder = builder.header(name, value);
            }
            if !request.body.is_empty() {
                builder = builder.body(request.body);
            }
            let response = builder
                .fetch_bytes(request.max_bytes)
                .await
                .map_err(|error| {
                    if error.is_too_large() {
                        WebError::provider("Fetched page exceeds the maximum allowed size.")
                    } else {
                        crate::safety::network_error(error)
                    }
                })?;
            Ok(HttpResponse {
                status: response.status.as_u16(),
                headers: response
                    .headers
                    .iter()
                    .filter_map(|(name, value)| {
                        Some((name.as_str().to_owned(), value.to_str().ok()?.to_owned()))
                    })
                    .collect(),
                body: response.bytes.to_vec(),
            })
        })
    }
}
