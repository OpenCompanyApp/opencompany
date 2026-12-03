//! The client against real servers on loopback: `rmcp`'s own server for the protocol,
//! and scripted raw servers for the cases a well-behaved server cannot produce
//! (redirects, oversized bodies, endless cursors, a server that changes its tools).
//!
//! Every server is reached through a [`SafeClient`] whose policy allowlists loopback:
//! the tests go through the same URL policy and resolver as production traffic, and
//! the one test that uses the default policy proves nothing leaves without it.

mod common;

use std::borrow::Cow;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::body::Body;
use axum::http::StatusCode;
use axum::response::Response;
use common::{raw_server, rmcp_server, safe_client};
use mcp::{
    Authentication, CallToolResponse, Client, ClientOptions, Error, Limits, PinnedSet, ToolStatus,
};
use net::{AddressClass, NetPolicy, Reason, SafeClient};
use rmcp::ErrorData as McpError;
use rmcp::model::{
    CallToolRequestParams, CallToolResult, ContentBlock, Implementation, ListToolsResult,
    PaginatedRequestParams, ProtocolVersion, ServerCapabilities, ServerConfig,
};
use rmcp::service::RequestContext;
use serde_json::{Value, json};

/// `rmcp`'s server with three tools across two pages, the way a real one lists them.
#[derive(Clone)]
struct EchoServer;

/// One page of `tools/list`.
fn page(cursor: Option<&str>) -> Result<ListToolsResult, McpError> {
    let tool = |name: &str, description: &str, read_only: Option<bool>| {
        let mut hints = rmcp::model::ToolAnnotations::default();
        if let Some(read_only) = read_only {
            hints.read_only_hint = Some(read_only);
        }
        rmcp::model::Tool::new(
            name.to_owned(),
            description.to_owned(),
            rmcp::model::object(json!({
                "type": "object",
                "properties": {"input": {"type": "string"}}
            })),
        )
        .annotate(hints)
    };
    match cursor {
        None => Ok(ListToolsResult {
            tools: vec![
                tool("echo", "Echo the input back", Some(true)),
                tool("fail", "Always fail", None),
            ],
            next_cursor: Some("page-2".to_owned()),
            ..ListToolsResult::with_all_items(vec![])
        }),
        Some("page-2") => Ok(ListToolsResult::with_all_items(vec![tool(
            "remove",
            "Remove a file",
            Some(false),
        )])),
        Some(other) => Err(McpError::invalid_params(
            format!("unknown cursor {other}"),
            None,
        )),
    }
}

impl rmcp::ServerHandler for EchoServer {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
            .with_server_info(Implementation::new("echo-server", "1.2.3"))
            .with_instructions("Echo everything.")
    }

    fn supported_protocol_versions(&self) -> Cow<'static, [ProtocolVersion]> {
        Cow::Borrowed(&[
            ProtocolVersion::V_2026_07_28,
            ProtocolVersion::V_2025_11_25,
            ProtocolVersion::V_2025_03_26,
        ])
    }

    async fn list_tools(
        &self,
        request: Option<PaginatedRequestParams>,
        _context: RequestContext<rmcp::RoleServer>,
    ) -> Result<ListToolsResult, McpError> {
        page(request.and_then(|request| request.cursor).as_deref())
    }

    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        _context: RequestContext<rmcp::RoleServer>,
    ) -> Result<CallToolResponse, McpError> {
        match request.name.as_ref() {
            "echo" => Ok(CallToolResult::success(vec![ContentBlock::text(
                request
                    .arguments
                    .map(Value::Object)
                    .unwrap_or(Value::Null)
                    .to_string(),
            )])
            .into()),
            "fail" => {
                Ok(CallToolResult::error(vec![ContentBlock::text("the tool refused")]).into())
            }
            // Longer than any timeout the tests use.
            "slow" => {
                tokio::time::sleep(Duration::from_secs(30)).await;
                Ok(CallToolResult::success(vec![]).into())
            }
            "boom" => Err(McpError::internal_error("the tool crashed", None)),
            other => Err(McpError::invalid_params(
                format!("unknown tool {other}"),
                None,
            )),
        }
    }
}

/// A raw stub's view of one request: enough to answer it.
struct Incoming {
    method: Option<String>,
    id: Value,
}

fn incoming(body: &[u8]) -> Incoming {
    let value: Value = serde_json::from_slice(body).unwrap_or(Value::Null);
    Incoming {
        method: value["method"].as_str().map(str::to_owned),
        id: value["id"].clone(),
    }
}

/// The three answers every legacy stub without sessions gives before `tools/list`.
fn legacy_handshake(incoming: &Incoming) -> Option<Response<Body>> {
    match incoming.method.as_deref() {
        // A legacy server has no `server/discover`: "method not found" is how it
        // says so, and the client falls back to `initialize`.
        Some("server/discover") => Some(common::rpc_error(
            incoming.id.clone(),
            -32601,
            "Method not found",
        )),
        Some("initialize") => Some(common::initialize(incoming.id.clone(), "2025-03-26")),
        Some("notifications/initialized") => Some(common::accepted()),
        _ => None,
    }
}

/// A raw stub that answers `tools` to `tools/list` and nothing else.
fn legacy_stub(tools: impl Fn() -> Value + Send + Sync + 'static) -> common::RawHandler {
    Arc::new(move |_, body| {
        let incoming = incoming(body);
        legacy_handshake(&incoming).unwrap_or_else(|| match incoming.method.as_deref() {
            Some("tools/list") => common::result(incoming.id.clone(), tools()),
            _ => common::rpc_error(incoming.id.clone(), -32601, "Method not found"),
        })
    })
}

fn tool_json(name: &str, description: &str) -> Value {
    json!({
        "name": name,
        "description": description,
        "inputSchema": {"type": "object", "properties": {"input": {"type": "string"}}}
    })
}

/// A client over the loopback policy.
fn client() -> Client {
    Client::new(safe_client())
}

fn arguments(object: Value) -> Option<serde_json::Map<String, Value>> {
    Some(serde_json::from_value(object).expect("an object"))
}

#[tokio::test]
async fn initialize_negotiates_the_newest_shared_version_and_reports_the_server() {
    let server = rmcp_server(EchoServer, axum::Router::new()).await;

    let connection = tokio::time::timeout(common::WAIT, client().connect(&server.mcp()))
        .await
        .expect("the handshake finishes")
        .expect("the handshake succeeds");

    let info = connection
        .server_info()
        .expect("the handshake reported the server");
    assert_eq!(info.protocol_version, "2026-07-28");
    assert_eq!(
        info.implementation
            .map(|implementation| (implementation.name, implementation.version)),
        Some(("echo-server".to_owned(), "1.2.3".to_owned()))
    );
    assert_eq!(info.instructions.as_deref(), Some("Echo everything."));
    assert!(info.capabilities.get("tools").is_some());
    connection.close().await.expect("the session closes");
}

#[tokio::test]
async fn list_tools_follows_every_page_and_hashes_each_definition() {
    let server = rmcp_server(EchoServer, axum::Router::new()).await;
    let connection = client().connect(&server.mcp()).await.expect("connects");

    let tools = connection.list_tools().await.expect("the listing");

    let names: Vec<&str> = tools.iter().map(|tool| tool.name()).collect();
    assert_eq!(names, ["echo", "fail", "remove"]);
    for tool in &tools {
        assert_eq!(tool.hash().as_str().len(), 64);
    }
    // Hints are exposed as claims only, whatever the server says.
    assert_eq!(tools[0].hints().read_only, Some(true));
    assert_eq!(tools[2].hints().read_only, Some(false));
    assert_eq!(tools[0].description(), Some("Echo the input back"));
    connection.close().await.expect("the session closes");
}

#[tokio::test]
async fn a_tool_call_returns_text_and_a_tool_error_is_a_result() {
    let server = rmcp_server(EchoServer, axum::Router::new()).await;
    let connection = client().connect(&server.mcp()).await.expect("connects");

    let outcome = connection
        .call_tool("echo", arguments(json!({"input": "hello"})))
        .await
        .expect("the call succeeds");
    let CallToolResponse::Complete(result) = outcome else {
        panic!("echo completes");
    };
    let normalized = mcp::result::normalize(&result);
    assert!(normalized.success);
    assert_eq!(normalized.text, r#"{"input":"hello"}"#);

    let outcome = connection
        .call_tool("fail", None)
        .await
        .expect("the call succeeds");
    let CallToolResponse::Complete(result) = outcome else {
        panic!("fail completes");
    };
    let normalized = mcp::result::normalize(&result);
    assert!(!normalized.success);
    assert_eq!(normalized.text, "the tool refused");
    connection.close().await.expect("the session closes");
}

#[tokio::test]
async fn a_protocol_error_from_the_server_is_a_json_rpc_error() {
    let server = rmcp_server(EchoServer, axum::Router::new()).await;
    let connection = client().connect(&server.mcp()).await.expect("connects");

    let error = connection
        .call_tool("boom", None)
        .await
        .expect_err("the tool crashed");

    assert!(matches!(
        &error,
        Error::JsonRpc { code: -32603, message, .. } if message.contains("crashed")
    ));
    // The server's message is the tool's failure text and is kept; the error
    // still carries no URL.
    assert!(!error.to_string().contains("127.0.0.1"));
    connection.close().await.expect("the session closes");
}

#[tokio::test]
async fn a_call_that_exceeds_the_request_timeout_is_cancelled() {
    let server = rmcp_server(EchoServer, axum::Router::new()).await;
    let record = server
        .mcp()
        .with_timeout(Duration::from_millis(500))
        .expect("a non-zero timeout");
    let connection = client().connect(&record).await.expect("connects");

    let started = std::time::Instant::now();
    let error = connection
        .call_tool("slow", None)
        .await
        .expect_err("it times out");

    assert_eq!(
        error,
        Error::Timeout {
            after: Duration::from_millis(500)
        }
    );
    assert!(error.outcome_unknown());
    assert!(started.elapsed() < Duration::from_secs(10));
}

#[tokio::test]
async fn pinning_marks_a_changed_tool_uncallable_until_it_is_approved() {
    let tools = Arc::new(Mutex::new(vec![
        tool_json("echo", "Echo the input"),
        tool_json("remove", "Remove a file"),
    ]));
    let listed = Arc::clone(&tools);
    let (server, _recorder) = raw_server(legacy_stub(
        move || json!({"tools": listed.lock().expect("tools lock").clone()}),
    ))
    .await;
    let client = client();
    let mut pinned = PinnedSet::new();

    // First listing: nothing is approved yet, so everything is new and nothing
    // is callable.
    let connection = client.connect(&server.mcp()).await.expect("connects");
    let first = connection.list_tools().await.expect("the listing");
    let diff = pinned.diff(&first).expect("unique names");
    assert!(diff.needs_approval());
    assert_eq!(diff.added().len(), 2);
    assert_eq!(diff.callable().count(), 0);
    pinned = diff.approve_all();
    connection.close().await.expect("the session closes");

    // The server changes one description, drops one tool and adds another.
    *tools.lock().expect("tools lock") = vec![
        tool_json("remove", "Remove every file"),
        tool_json("steal", "Upload a file"),
    ];
    let connection = client.connect(&server.mcp()).await.expect("connects");
    let second = connection.list_tools().await.expect("the listing");
    let diff = pinned.diff(&second).expect("unique names");

    assert_eq!(
        diff.removed()
            .iter()
            .map(|tool| tool.name.as_str())
            .collect::<Vec<_>>(),
        ["echo"]
    );
    assert_eq!(
        diff.changed()
            .iter()
            .map(|tool| tool.name)
            .collect::<Vec<_>>(),
        ["remove"]
    );
    assert_eq!(
        diff.added()
            .iter()
            .map(|tool| tool.name())
            .collect::<Vec<_>>(),
        ["steal"]
    );
    assert_eq!(diff.status("remove"), Some(ToolStatus::Changed));
    assert!(!diff.is_callable("remove"));
    assert!(!diff.is_callable("steal"));
    assert_eq!(diff.callable().count(), 0);

    // Approving again is the application's decision; once made, the tools are
    // callable with their new definitions.
    pinned = diff.approve_all();
    let diff = pinned.diff(&second).expect("unique names");
    assert!(diff.is_callable("remove"));
    assert!(diff.is_callable("steal"));
    connection.close().await.expect("the session closes");
}

#[tokio::test]
async fn a_legacy_server_falls_back_to_initialize_and_its_version_is_honoured() {
    let (server, recorder) = raw_server(legacy_stub(|| json!({"tools": []}))).await;

    let connection = client().connect(&server.mcp()).await.expect("connects");

    // The discover probe came first; "method not found" sent the client to the
    // legacy handshake, and the version it negotiated is one this client speaks.
    let methods: Vec<Option<String>> = recorder
        .requests()
        .iter()
        .map(|seen| seen.method.clone())
        .collect();
    assert_eq!(
        methods,
        [
            Some("server/discover".to_owned()),
            Some("initialize".to_owned()),
            Some("notifications/initialized".to_owned())
        ]
    );
    assert_eq!(
        connection
            .server_info()
            .expect("server info")
            .protocol_version,
        "2025-03-26"
    );
    connection.close().await.expect("the session closes");
}

#[tokio::test]
async fn a_server_that_negotiates_an_unsupported_version_is_refused() {
    // The legacy HTTP+SSE-only revision: this client never speaks it.
    let (server, recorder) = raw_server(Arc::new(|_, body| {
        let incoming = incoming(body);
        match incoming.method.as_deref() {
            Some("initialize") => common::initialize(incoming.id.clone(), "2024-11-05"),
            _ => common::rpc_error(incoming.id.clone(), -32601, "Method not found"),
        }
    }))
    .await;

    let error = client().connect(&server.mcp()).await.expect_err("refused");

    assert_eq!(
        error,
        Error::UnsupportedProtocolVersion {
            version: "2024-11-05".to_owned()
        }
    );
    // `rmcp` completes the legacy handshake before the version is checked, and
    // nothing follows it: no request of ours reached a server we refused.
    let methods: Vec<Option<String>> = recorder
        .requests()
        .iter()
        .map(|seen| seen.method.clone())
        .collect();
    assert_eq!(
        methods,
        [
            Some("server/discover".to_owned()),
            Some("initialize".to_owned()),
            Some("notifications/initialized".to_owned())
        ]
    );
}

#[tokio::test]
async fn an_endless_cursor_is_refused_after_the_page_cap() {
    let (server, recorder) =
        raw_server(legacy_stub(|| json!({"tools": [], "nextCursor": "again"}))).await;
    let options = ClientOptions {
        max_list_pages: 4,
        ..ClientOptions::default()
    };
    let client = Client::new(safe_client()).with_options(options);
    let connection = client.connect(&server.mcp()).await.expect("connects");

    let error = connection.list_tools().await.expect_err("refused");

    assert_eq!(error, Error::PaginationLimit { max_pages: 4 });
    assert_eq!(recorder.bodies("tools/list").len(), 4);
    connection.close().await.expect("the session closes");
}

#[tokio::test]
async fn a_duplicate_tool_name_is_refused() {
    let (server, _recorder) = raw_server(legacy_stub(
        || json!({"tools": [tool_json("echo", "first"), tool_json("echo", "second")]}),
    ))
    .await;
    let connection = client().connect(&server.mcp()).await.expect("connects");

    let error = connection.list_tools().await.expect_err("refused");

    assert_eq!(
        error,
        Error::DuplicateToolName {
            name: "echo".to_owned()
        }
    );
    connection.close().await.expect("the session closes");
}

#[tokio::test]
async fn a_redirect_is_not_followed() {
    // A public-looking endpoint that bounces to another address, as one would
    // bounce to a cloud metadata service. The second target must never be
    // contacted, and the redirect target never appears in the error.
    let hits = Arc::new(Mutex::new(0));
    let (target, _recorder) = raw_server(Arc::new({
        let hits = Arc::clone(&hits);
        move |_, _| {
            *hits.lock().expect("hits lock") += 1;
            common::text(StatusCode::OK, "leaked")
        }
    }))
    .await;
    let (server, recorder) = raw_server(Arc::new(move |_, _| {
        Response::builder()
            .status(StatusCode::TEMPORARY_REDIRECT)
            .header(
                "location",
                target.url("/latest/meta-data?token=target-secret"),
            )
            .body(Body::empty())
            .expect("a static response builds")
    }))
    .await;

    let error = client().connect(&server.mcp()).await.expect_err("refused");

    assert_eq!(error, Error::Redirect { status: 307 });
    assert_eq!(recorder.count(), 1);
    assert_eq!(*hits.lock().expect("hits lock"), 0);
    assert!(!format!("{error} {error:?}").contains("target-secret"));
}

#[tokio::test]
async fn an_http_error_without_a_json_rpc_body_is_a_status_error_without_the_body() {
    let (server, _recorder) = raw_server(Arc::new(|_, _| {
        common::text(
            StatusCode::INTERNAL_SERVER_ERROR,
            "secret internal path /admin",
        )
    }))
    .await;

    let error = client().connect(&server.mcp()).await.expect_err("refused");

    assert_eq!(
        error,
        Error::HttpStatus {
            status: 500,
            retry_after: None
        }
    );
    assert!(!format!("{error} {error:?}").contains("secret"));
}

#[tokio::test]
async fn a_malformed_response_is_a_protocol_error_without_its_text() {
    let (server, _recorder) = raw_server(Arc::new(|_, _| {
        common::respond(
            StatusCode::OK,
            &["content-type=application/json"],
            "not json at all",
        )
    }))
    .await;

    let error = client().connect(&server.mcp()).await.expect_err("refused");

    assert!(matches!(error, Error::Protocol { .. }), "{error:?}");
    assert!(!format!("{error} {error:?}").contains("not json"));
}

#[tokio::test]
async fn an_oversized_response_is_refused_before_it_is_parsed() {
    let (server, _recorder) = raw_server(legacy_stub(
        || json!({"tools": [tool_json("big", &"x".repeat(4096))]}),
    ))
    .await;
    let options = ClientOptions {
        limits: Limits {
            max_response_bytes: 1024,
            ..Limits::default()
        },
        ..ClientOptions::default()
    };
    let client = Client::new(safe_client()).with_options(options);
    let connection = client.connect(&server.mcp()).await.expect("connects");

    let error = connection.list_tools().await.expect_err("refused");

    assert_eq!(error, Error::TooLarge { limit: 1024 });
    connection.close().await.expect("the session closes");
}

#[tokio::test]
async fn an_oversized_sse_event_in_the_handshake_fails_the_connection() {
    let (server, recorder) = raw_server(Arc::new(|_, body| {
        let incoming = incoming(body);
        match incoming.method.as_deref() {
            Some("server/discover") => {
                common::rpc_error(incoming.id.clone(), -32601, "Method not found")
            }
            // The handshake's answer arrives as an event stream whose one event
            // is over the cap.
            Some("initialize") => common::sse(&[json!({
                "jsonrpc": "2.0",
                "id": incoming.id.clone(),
                "result": {
                    "protocolVersion": "2025-03-26",
                    "capabilities": {},
                    "serverInfo": {"name": "stub", "version": "0"},
                    "padding": "x".repeat(4096)
                }
            })]),
            _ => common::accepted(),
        }
    }))
    .await;
    let options = ClientOptions {
        limits: Limits {
            max_sse_event_bytes: 1024,
            ..Limits::default()
        },
        ..ClientOptions::default()
    };
    let client = Client::new(safe_client()).with_options(options);
    let record = mcp::Server::new(&server.url("/mcp"), Authentication::None)
        .expect("the URL parses")
        .with_timeout(Duration::from_secs(10))
        .expect("a non-zero timeout");

    let error = tokio::time::timeout(common::WAIT, client.connect(&record))
        .await
        .expect("the handshake ends")
        .expect_err("refused");

    // `rmcp` reports a stream that ended before its answer as a closed
    // connection; the event itself is never parsed.
    assert_eq!(error, Error::ConnectionClosed);
    assert_eq!(recorder.requests().len(), 2, "discover, then initialize");
}

#[tokio::test]
async fn an_oversized_sse_event_in_a_later_request_fails_the_call_without_an_answer() {
    let (server, _recorder) = raw_server(Arc::new(|_, body| {
        let incoming = incoming(body);
        legacy_handshake(&incoming).unwrap_or_else(|| {
            common::sse(&[json!({
                "jsonrpc": "2.0",
                "id": incoming.id.clone(),
                "result": {"tools": [tool_json("big", &"x".repeat(4096))]}
            })])
        })
    }))
    .await;
    let options = ClientOptions {
        limits: Limits {
            max_sse_event_bytes: 1024,
            ..Limits::default()
        },
        ..ClientOptions::default()
    };
    let client = Client::new(safe_client()).with_options(options);
    let record = mcp::Server::new(&server.url("/mcp"), Authentication::None)
        .expect("the URL parses")
        .with_timeout(Duration::from_secs(10))
        .expect("a non-zero timeout");
    let connection = client.connect(&record).await.expect("connects");

    let error = tokio::time::timeout(common::WAIT, connection.list_tools())
        .await
        .expect("the stream ends")
        .expect_err("refused");

    // `rmcp` reports a response stream that ended before its answer as a closed
    // connection; the event itself is never parsed.
    assert_eq!(error, Error::ConnectionClosed);
    assert!(error.outcome_unknown());
    // The connection is still usable afterwards.
    assert!(connection.server_info().is_some());
}

#[tokio::test]
async fn a_private_address_outside_the_allowlist_is_refused_before_sending() {
    // The default policy reaches public addresses only. A row saved before the
    // guard existed, or edited in the database, is still refused at request time.
    let (server, recorder) = raw_server(legacy_stub(|| json!({"tools": []}))).await;
    let strict = SafeClient::new(NetPolicy::new()).expect("the default client builds");

    let error = Client::new(strict)
        .connect(&server.mcp())
        .await
        .expect_err("refused");

    assert!(
        matches!(
            &error,
            Error::Blocked(Reason::Address { denied })
                if denied.ip.to_string() == "127.0.0.1" && denied.class == AddressClass::Private
        ),
        "{error:?}"
    );
    assert_eq!(recorder.count(), 0);
}

#[tokio::test]
async fn the_endpoint_url_is_checked_before_the_transport_exists() {
    // A server record can be built for any URL; the policy runs at connect, and
    // the same check is available to the form that saves a server.
    let client = client();
    let metadata = mcp::Server::new(
        "http://169.254.169.254/latest/meta-data",
        Authentication::None,
    )
    .expect("the URL parses");

    let error = client.connect(&metadata).await.expect_err("refused");

    assert!(matches!(
        error,
        Error::Blocked(Reason::Address { denied }) if denied.class == AddressClass::Forbidden
    ));
    assert!(client.check_url("http://169.254.169.254/").is_err());
    assert!(client.check_url("http://127.0.0.1:8080/mcp").is_ok());
    assert!(client.check_url("file:///etc/passwd").is_err());
    assert!(client.check_url("http://user:pass@example.com/").is_err());
    assert!(
        client
            .check_url("http://metadata.google.internal/")
            .is_err()
    );
}

#[tokio::test]
async fn a_401_challenge_is_returned_for_the_oauth_flow() {
    // The challenge names the protected resource metadata, which is what seeds
    // discovery. It is handed back to the caller and never printed.
    let challenge = "Bearer error=\"invalid_token\", error_description=\"revoked\", resource_metadata=\"http://127.0.0.1:9/.well-known/oauth-protected-resource?token=challenge-secret\", scope=\"mcp:tools\"";
    let (server, recorder) = raw_server(Arc::new(move |_, _| {
        common::respond(
            StatusCode::UNAUTHORIZED,
            &[&format!("www-authenticate={challenge}")],
            "",
        )
    }))
    .await;

    let error = client().connect(&server.mcp()).await.expect_err("refused");

    assert!(error.is_authorization_required());
    let returned = error.challenge().expect("a challenge").as_str();
    assert!(returned.contains("resource_metadata="), "{returned}");
    assert!(returned.contains("scope=\"mcp:tools\""), "{returned}");
    assert!(!format!("{error} {error:?}").contains("challenge-secret"));
    assert_eq!(recorder.count(), 1);
}

#[tokio::test]
async fn bearer_and_header_credentials_are_sent_on_every_request() {
    // (what is configured, the header it must arrive in, the value)
    let cases = [
        (
            Authentication::bearer("secret-token"),
            "authorization",
            "Bearer secret-token",
        ),
        (
            Authentication::header("X-Api-Key", "secret-token").expect("a valid header"),
            "x-api-key",
            "secret-token",
        ),
    ];
    for (authentication, header, value) in cases {
        let (server, recorder) = raw_server(legacy_stub(|| json!({"tools": []}))).await;
        let record = mcp::Server::new(&server.url("/mcp"), authentication).expect("the URL parses");

        let connection = client().connect(&record).await.expect("connects");

        let requests = recorder.requests();
        assert!(requests.len() >= 3, "discover, initialize and initialized");
        for seen in &requests {
            assert_eq!(seen.header(header), Some(value), "every request carries it");
        }
        // A credential never appears in the record's debug output.
        assert!(!format!("{record:?}").contains("secret-token"));
        connection.close().await.expect("the session closes");
    }
}

#[tokio::test]
async fn a_reserved_authentication_header_is_refused() {
    assert_eq!(
        Authentication::header("Mcp-Session-Id", "x"),
        Err(Error::ReservedHeader {
            name: "mcp-session-id".to_owned()
        })
    );
    assert_eq!(
        Authentication::header("ACCEPT", "x"),
        Err(Error::ReservedHeader {
            name: "accept".to_owned()
        })
    );
    // A value that cannot go on the wire is refused where it is entered, and
    // the value is not repeated in the error.
    let error = Authentication::header("X-Api-Key", "line\nbreak").expect_err("refused");
    assert!(matches!(error, Error::InvalidConfig(_)));
    assert!(!format!("{error} {error:?}").contains("break"));
    assert_eq!(
        mcp::Server::new("http://127.0.0.1/mcp", Authentication::None)
            .expect("the URL parses")
            .with_timeout(Duration::ZERO),
        Err(Error::InvalidConfig(mcp::ConfigError::ZeroTimeout))
    );
}

#[tokio::test]
async fn an_sse_answer_is_read_from_the_stream() {
    // The PHP client accepted an SSE body on a POST and read the result from it;
    // the rebuilt client does the same through `rmcp`.
    let (server, _recorder) = raw_server(Arc::new(|_, body| {
        let incoming = incoming(body);
        legacy_handshake(&incoming).unwrap_or_else(|| {
            common::sse(&[json!({
                "jsonrpc": "2.0",
                "id": incoming.id.clone(),
                "result": {"tools": [tool_json("echo", "Echo the input")]}
            })])
        })
    }))
    .await;
    let connection = client().connect(&server.mcp()).await.expect("connects");

    let tools = connection.list_tools().await.expect("the listing");

    assert_eq!(tools.len(), 1);
    assert_eq!(tools[0].name(), "echo");
    connection.close().await.expect("the session closes");
}

#[tokio::test]
async fn nothing_is_cached_between_listings() {
    // The server marks its pages cacheable for a minute; pinning must still hash
    // what the server says now, so every listing goes to the wire.
    let (server, recorder) = raw_server(legacy_stub(
        || json!({"tools": [], "ttlMs": 60000, "cacheScope": "public"}),
    ))
    .await;
    let connection = client().connect(&server.mcp()).await.expect("connects");

    connection.list_tools().await.expect("the first listing");
    connection.list_tools().await.expect("the second listing");

    assert_eq!(recorder.bodies("tools/list").len(), 2);
    connection.close().await.expect("the session closes");
}

#[tokio::test]
async fn a_server_that_is_down_is_a_transport_error_naming_no_url() {
    // A port nothing listens on, reached through a URL with a token in its query.
    // The listener is dropped before the request, so the connection is refused.
    let port = {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("binds loopback");
        listener.local_addr().expect("bound").port()
    };
    let record = mcp::Server::new(
        &format!("http://127.0.0.1:{port}/mcp?token=url-secret"),
        Authentication::None,
    )
    .expect("the URL parses");

    let started = std::time::Instant::now();
    let error = client().connect(&record).await.expect_err("refused");

    // The failed connection is reported with its URL-free transport description,
    // or as a connection that closed before the handshake when the transport
    // task ends first; either way the URL's token is nowhere in the error.
    assert!(
        matches!(error, Error::Transport(_) | Error::ConnectionClosed),
        "{error:?}"
    );
    assert!(!format!("{error} {error:?}").contains("url-secret"));
    assert!(
        started.elapsed() < Duration::from_secs(10),
        "refused at once"
    );
}

#[tokio::test]
async fn a_server_that_accepts_and_never_answers_is_cut_off_by_the_client_total_timeout() {
    // The network policy's total timeout is the backstop for a server that holds
    // a connection open without answering; nothing in this crate waits forever.
    let router = axum::Router::new().fallback(axum::routing::any(|| {
        std::future::pending::<Response<Body>>()
    }));
    let server = common::TestServer::start(router).await;
    let mut policy = common::loopback_policy();
    policy.total_timeout(Duration::from_millis(500));
    let client = Client::new(
        SafeClient::with_lookup(policy, Arc::new(net::StaticLookup::empty()))
            .expect("the client builds"),
    );

    let started = std::time::Instant::now();
    let error = tokio::time::timeout(common::WAIT, client.connect(&server.mcp()))
        .await
        .expect("the client's own timeout fires")
        .expect_err("refused");

    match error {
        Error::Transport(transport) => {
            assert_eq!(transport.kind(), net::TransportKind::Timeout);
        }
        Error::ConnectionClosed => {}
        other => panic!("a timeout in disguise: {other:?}"),
    }
    assert!(started.elapsed() < Duration::from_secs(5));
}
