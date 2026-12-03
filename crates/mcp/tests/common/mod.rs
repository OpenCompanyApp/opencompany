//! Shared harness for the integration tests: loopback servers behind the net allowlist.
//!
//! Nothing here leaves loopback. Every server binds `127.0.0.1:0`, and every client
//! is a real [`SafeClient`] whose policy allowlists the loopback range and any port.
//! Reaching the servers therefore walks through the same door production traffic
//! does: the URL policy, the filtering resolver, the size caps and the timeouts.

// Each test binary includes this module and uses a different subset of it.
#![allow(dead_code)]

use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::Router;
use axum::body::Body;
use axum::http::{HeaderMap, HeaderName, HeaderValue, Request, Response, StatusCode};
use axum::routing::any;
use net::{NetPolicy, SafeClient, StaticLookup};
use rmcp::transport::streamable_http_server::session::local::LocalSessionManager;
use rmcp::transport::streamable_http_server::{StreamableHttpServerConfig, StreamableHttpService};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

/// The one policy the tests use: loopback is allowlisted, every port is open.
pub fn loopback_policy() -> NetPolicy {
    let mut policy = NetPolicy::new();
    policy
        .allow_private_hosts(["127.0.0.0/8"])
        .expect("loopback is allowlistable");
    policy.any_port();
    policy
}

/// A [`SafeClient`] over the loopback policy that resolves no names.
pub fn safe_client() -> SafeClient {
    SafeClient::with_lookup(loopback_policy(), Arc::new(StaticLookup::empty()))
        .expect("the loopback client builds")
}

/// How long a test waits for anything before failing.
pub const WAIT: Duration = Duration::from_secs(20);

/// One HTTP server on loopback, stopped when dropped.
pub struct TestServer {
    addr: SocketAddr,
    cancellation: CancellationToken,
}

/// A loopback port that is bound but not yet served, for a stub whose handlers
/// must know their own address (an authorization server names its own issuer).
pub struct BoundListener {
    listener: tokio::net::TcpListener,
    addr: SocketAddr,
}

impl BoundListener {
    /// Binds a loopback port.
    pub async fn bind() -> Self {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("binds loopback");
        let addr = listener.local_addr().expect("bound address");
        Self { listener, addr }
    }

    /// The address that will be served.
    pub fn base(&self) -> String {
        format!("http://{}", self.addr)
    }

    /// Serves `router` on the bound port until the returned server is dropped.
    pub async fn serve(self, router: Router) -> TestServer {
        let cancellation = CancellationToken::new();
        let shutdown = cancellation.clone();
        tokio::spawn(async move {
            let _ = axum::serve(self.listener, router)
                .with_graceful_shutdown(shutdown.cancelled_owned())
                .await;
        });
        TestServer {
            addr: self.addr,
            cancellation,
        }
    }
}

impl Drop for TestServer {
    fn drop(&mut self) {
        self.cancellation.cancel();
    }
}

impl TestServer {
    /// Serves `router` until dropped.
    pub async fn start(router: Router) -> Self {
        BoundListener::bind().await.serve(router).await
    }

    /// The server's base URL.
    pub fn base(&self) -> String {
        format!("http://{}", self.addr)
    }

    /// `path` on this server.
    pub fn url(&self, path: &str) -> String {
        format!("{}{path}", self.base())
    }

    /// A server record for the MCP endpoint at `/mcp` with a short request timeout,
    /// so a server that never answers fails the test quickly instead of after the
    /// default 30 seconds.
    pub fn mcp(&self) -> mcp::Server {
        mcp::Server::new(&self.url("/mcp"), mcp::Authentication::None)
            .expect("the URL parses")
            .with_timeout(Duration::from_secs(3))
            .expect("a non-zero timeout")
    }
}

/// Serves `rmcp`'s own Streamable HTTP server for `handler` at `/mcp`, with `extra`
/// routes mounted beside it.
pub async fn rmcp_server<S>(handler: S, extra: Router) -> TestServer
where
    S: rmcp::ServerHandler + Clone + Send + Sync + 'static,
{
    let service_cancellation = CancellationToken::new();
    let config = StreamableHttpServerConfig::default()
        .with_cancellation_token(service_cancellation.child_token());
    let service = StreamableHttpService::new(
        move || Ok(handler.clone()),
        Arc::new(LocalSessionManager::default()),
        config,
    );
    let server = TestServer::start(extra.nest_service("/mcp", service)).await;
    // The service keeps its sessions alive on its own token; release them when
    // the test ends.
    tokio::spawn({
        let shutdown = server.cancellation.clone();
        let service_cancellation = service_cancellation;
        async move {
            shutdown.cancelled().await;
            service_cancellation.cancel();
        }
    });
    server
}

/// A raw HTTP handler: the request's headers and body, answered however the test
/// scripts it.
pub type RawHandler = Arc<dyn Fn(&HeaderMap, &[u8]) -> Response<Body> + Send + Sync>;

/// What a raw server was asked.
#[derive(Clone, Debug)]
pub struct Seen {
    /// The request's path.
    pub path: String,
    /// The method of the JSON-RPC request, when the body was one.
    pub method: Option<String>,
    /// Every request header.
    pub headers: HeaderMap,
    /// The request body, when it parsed as JSON.
    pub body: Value,
}

impl Seen {
    /// A header's value, when the request carried it.
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.get(name).and_then(|value| value.to_str().ok())
    }
}

/// Records what a raw server receives.
#[derive(Clone, Default)]
pub struct Recorder {
    requests: Arc<Mutex<Vec<Seen>>>,
}

impl Recorder {
    /// Every request so far, in order.
    pub fn requests(&self) -> Vec<Seen> {
        self.requests.lock().expect("recorder lock").clone()
    }

    /// The bodies of every request with `method`, in order.
    pub fn bodies(&self, method: &str) -> Vec<Value> {
        self.requests()
            .iter()
            .filter(|seen| seen.method.as_deref() == Some(method))
            .map(|seen| seen.body.clone())
            .collect()
    }

    /// How many requests arrived.
    pub fn count(&self) -> usize {
        self.requests.lock().expect("recorder lock").len()
    }
}

/// Serves `handler` on every path and records what it receives.
pub async fn raw_server(handler: RawHandler) -> (TestServer, Recorder) {
    let recorder = Recorder::default();
    let router = raw_router(&recorder, handler);
    (TestServer::start(router).await, recorder)
}

/// The router behind [`raw_server`]: every path and method, recorded.
///
/// A raw stub stands for an MCP endpoint, which only ever receives `POST`; anything
/// else is answered with `405`, as a server without an SSE stream does.
pub fn raw_router(recorder: &Recorder, handler: RawHandler) -> Router {
    let seen = Arc::clone(&recorder.requests);
    Router::new().fallback(any(move |request: Request<Body>| {
        let handler = Arc::clone(&handler);
        let seen = Arc::clone(&seen);
        async move {
            let (parts, body) = request.into_parts();
            let body = axum::body::to_bytes(body, 16 * 1024 * 1024)
                .await
                .expect("the test body reads");
            let parsed = serde_json::from_slice::<Value>(&body).ok();
            seen.lock().expect("recorder lock").push(Seen {
                path: parts.uri.path().to_owned(),
                method: parsed
                    .as_ref()
                    .and_then(|body| body["method"].as_str())
                    .map(str::to_owned),
                headers: parts.headers.clone(),
                body: parsed.unwrap_or(Value::Null),
            });
            if parts.method != axum::http::Method::POST {
                return empty_response(StatusCode::METHOD_NOT_ALLOWED);
            }
            handler(&parts.headers, &body)
        }
    }))
}

fn empty_response(status: StatusCode) -> Response<Body> {
    Response::builder()
        .status(status)
        .body(Body::empty())
        .expect("a static response builds")
}

/// A JSON-RPC result response with `Content-Type: application/json`.
pub fn result(id: Value, result: Value) -> Response<Body> {
    respond(
        StatusCode::OK,
        &["content-type=application/json"],
        json!({"jsonrpc": "2.0", "id": id, "result": result}).to_string(),
    )
}

/// A JSON-RPC error response.
pub fn rpc_error(id: Value, code: i64, message: &str) -> Response<Body> {
    respond(
        StatusCode::OK,
        &["content-type=application/json"],
        json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}})
            .to_string(),
    )
}

/// The answer to a legacy `initialize`, offering `version`.
pub fn initialize(id: Value, version: &str) -> Response<Body> {
    result(
        id,
        json!({
            "protocolVersion": version,
            "capabilities": {"tools": {}},
            "serverInfo": {"name": "stub", "version": "0.0.0"}
        }),
    )
}

/// `202 Accepted` with an empty body, as a server answers a notification.
pub fn accepted() -> Response<Body> {
    Response::builder()
        .status(StatusCode::ACCEPTED)
        .body(Body::empty())
        .expect("a static response builds")
}

/// A `200` carrying `messages` as an SSE body, the way a Streamable HTTP server
/// answers a request it streams.
pub fn sse(messages: &[Value]) -> Response<Body> {
    let mut body = String::new();
    for message in messages {
        body.push_str(&format!("event: message\ndata: {message}\n\n"));
    }
    respond(StatusCode::OK, &["content-type=text/event-stream"], body)
}

/// A response with `status`, `headers` as `name=value` pairs, and a UTF-8 `body`.
pub fn respond(status: StatusCode, headers: &[&str], body: impl AsRef<str>) -> Response<Body> {
    let mut response = Response::new(Body::from(body.as_ref().to_owned()));
    *response.status_mut() = status;
    for header in headers {
        let (name, value) = header.split_once('=').expect("headers are name=value");
        response.headers_mut().insert(
            HeaderName::from_bytes(name.as_bytes()).expect("a test header name"),
            HeaderValue::from_str(value).expect("a test header value"),
        );
    }
    response
}

/// A plain-text response.
pub fn text(status: StatusCode, body: &str) -> Response<Body> {
    respond(status, &["content-type=text/plain"], body)
}
