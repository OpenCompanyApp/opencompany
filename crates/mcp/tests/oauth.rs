//! OAuth 2.1 against stub servers on loopback: a resource server (the MCP server)
//! that answers 401, and an authorization server that publishes metadata, registers
//! clients, authorizes and issues tokens.
//!
//! The browser's part of the dance is played by the test: it follows the
//! authorization URL once and hands the redirect back as the callback. Everything
//! else is the real flow through `rmcp`'s auth module and the crate's
//! [`SafeOAuthHttpClient`], so every request below passes through the network
//! policy. The last group of tests points the flow at addresses the policy refuses
//! and at redirect targets it must not follow.

mod common;

use std::collections::{BTreeMap, BTreeSet};
use std::net::Ipv4Addr;
use std::sync::{Arc, Mutex};

use axum::Router;
use axum::body::Body;
use axum::http::{HeaderMap, Method, Request, StatusCode};
use axum::response::Response;
use base64::Engine as _;
use common::{BoundListener, TestServer, loopback_policy, safe_client};
use mcp::AuthorizationStateStore as _;
use mcp::TokenStore as _;
use mcp::{
    Authentication, Client, ClientIdentity, Error, InMemoryAuthorizationStateStore,
    InMemoryTokenStore, OAuth, OAuthError, OAuthOptions,
};
use net::{Reason, SafeClient, StaticLookup};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use url::Url;

/// How an authorization server behaves towards client registration.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Registration {
    /// It publishes a registration endpoint that works.
    Supported,
    /// It publishes none.
    Missing,
    /// It publishes one that answers 500.
    Failing,
}

/// The knobs of the stub authorization server.
#[derive(Debug, Clone, Default)]
struct AsMode {
    registration: Option<Registration>,
    /// Whether metadata advertises Client ID Metadata Documents.
    cimd: bool,
    /// Whether metadata advertises the RFC 9207 `iss` response parameter.
    iss_parameter: bool,
    /// Whether the callback carries an `iss` that is not the issuer.
    forged_iss: bool,
    /// A same-origin path `/register` redirects to before answering.
    register_via_redirect: Option<&'static str>,
    /// Whether `/token` redirects to another origin instead of answering.
    token_redirects_away: bool,
    /// Bytes of padding in the metadata document.
    metadata_padding: Option<usize>,
}

impl AsMode {
    fn registration(registration: Registration) -> Self {
        Self {
            registration: Some(registration),
            ..Self::default()
        }
    }
}

/// What the authorization server has seen and issued.
#[derive(Debug, Default)]
struct AsState {
    registrations: Mutex<Vec<Value>>,
    /// The PKCE challenge and client each issued code is bound to.
    codes: Mutex<BTreeMap<String, (String, String)>>,
    token_requests: Mutex<Vec<BTreeMap<String, String>>>,
    issued: Mutex<u32>,
    /// The resource an authorization or token request must name.
    resource: Mutex<Option<String>>,
}

/// The stub authorization server. Its issuer is its own loopback origin.
struct As {
    base: String,
    state: Arc<AsState>,
    /// The access tokens it issued, shared with the resource servers that accept them.
    valid: Arc<Mutex<BTreeSet<String>>>,
    _server: Arc<TestServer>,
}

impl As {
    async fn start(mode: AsMode) -> Arc<Self> {
        let bound = BoundListener::bind().await;
        let base = bound.base();
        let state = Arc::new(AsState::default());
        let valid = Arc::new(Mutex::new(BTreeSet::new()));
        let handler = Handler {
            base: base.clone(),
            state: Arc::clone(&state),
            valid: Arc::clone(&valid),
            mode,
        };
        let router = Router::new().fallback(axum::routing::any(move |request: Request<Body>| {
            let handler = handler.clone();
            async move {
                let (parts, body) = request.into_parts();
                let body = axum::body::to_bytes(body, 1024 * 1024)
                    .await
                    .expect("the body reads");
                answer_as(
                    &handler,
                    parts.method,
                    parts
                        .uri
                        .path_and_query()
                        .map_or(parts.uri.path(), |pq| pq.as_str()),
                    &body,
                )
            }
        }));
        let server = Arc::new(bound.serve(router).await);
        Arc::new(Self {
            base,
            state,
            valid,
            _server: server,
        })
    }

    fn issuer(&self) -> &str {
        &self.base
    }

    fn port(&self) -> u16 {
        Url::parse(&self.base)
            .expect("the base is a URL")
            .port()
            .unwrap_or(80)
    }

    fn registrations(&self) -> Vec<Value> {
        self.state.registrations.lock().expect("state lock").clone()
    }

    fn token_requests(&self) -> Vec<BTreeMap<String, String>> {
        self.state
            .token_requests
            .lock()
            .expect("state lock")
            .clone()
    }

    fn revoke(&self, token: &str) {
        self.valid.lock().expect("tokens lock").remove(token);
    }
}

/// Serves one request to the stub authorization server.
/// Everything a request handler needs: shared, cloned per request.
#[derive(Clone)]
struct Handler {
    base: String,
    state: Arc<AsState>,
    valid: Arc<Mutex<BTreeSet<String>>>,
    /// The knobs, defaulting to a plain working authorization server.
    mode: AsMode,
}

/// Serves one request to the stub authorization server.
fn answer_as(
    handler: &Handler,
    method: Method,
    path_and_query: &str,
    body: &[u8],
) -> Response<Body> {
    let Handler {
        base,
        state,
        valid,
        mode,
        ..
    } = handler;
    let url = |path: &str| format!("{base}{path}");
    let path = path_and_query.split('?').next().unwrap_or(path_and_query);
    match (method, path) {
        (_, "/.well-known/oauth-authorization-server") => {
            let mut metadata = json!({
                "issuer": base,
                "authorization_endpoint": url("/authorize"),
                "token_endpoint": url("/token"),
                "scopes_supported": ["mcp:tools", "mcp:admin", "offline_access"],
                "response_types_supported": ["code"],
                "code_challenge_methods_supported": ["S256"],
                "token_endpoint_auth_methods_supported": ["none"],
                "client_id_metadata_document_supported": mode.cimd,
                "authorization_response_iss_parameter_supported": mode.iss_parameter
            });
            match mode.registration {
                Some(Registration::Supported) => {
                    metadata["registration_endpoint"] = Value::String(url("/register"));
                }
                Some(Registration::Failing) => {
                    metadata["registration_endpoint"] = Value::String(url("/register-broken"));
                }
                Some(Registration::Missing) | None => {}
            }
            if let Some(padding) = mode.metadata_padding {
                metadata["padding"] = Value::String("x".repeat(padding));
            }
            json_response(StatusCode::OK, &metadata)
        }
        (Method::POST, "/register-broken") => {
            common::text(StatusCode::INTERNAL_SERVER_ERROR, "registration refused")
        }
        (Method::POST, "/register") => match mode.register_via_redirect {
            Some(target) => common::respond(
                StatusCode::TEMPORARY_REDIRECT,
                &[&format!("location={}", url(target))],
                "",
            ),
            None => {
                let request: Value =
                    serde_json::from_slice(body).expect("the registration is JSON");
                state
                    .registrations
                    .lock()
                    .expect("state lock")
                    .push(request.clone());
                // An empty secret means a public client, as it does for `rmcp`.
                json_response(
                    StatusCode::OK,
                    &json!({
                        "client_id": "dcr-client-1",
                        "client_secret": "",
                        "redirect_uris": request["redirect_uris"]
                    }),
                )
            }
        },
        (Method::POST, "/register-real") => {
            let request: Value = serde_json::from_slice(body).expect("the registration is JSON");
            state
                .registrations
                .lock()
                .expect("state lock")
                .push(request.clone());
            json_response(
                StatusCode::OK,
                &json!({"client_id": "dcr-client-1", "redirect_uris": request["redirect_uris"]}),
            )
        }
        (Method::GET, "/authorize") => authorize(base, state, mode, path_and_query),
        (Method::POST, "/token") => token(base, state, valid, mode, body),
        _ => common::text(StatusCode::NOT_FOUND, "no such endpoint"),
    }
}

fn authorize(base: &str, state: &AsState, mode: &AsMode, path_and_query: &str) -> Response<Body> {
    let query = form(
        path_and_query
            .split_once('?')
            .map_or("", |(_, query)| query)
            .as_bytes(),
    );
    let get = |name: &str| query.get(name).cloned().unwrap_or_default();
    let state_param = get("state");
    if get("response_type") != "code"
        || get("code_challenge_method") != "S256"
        || state_param.is_empty()
        || get("client_id").is_empty()
    {
        return common::text(StatusCode::BAD_REQUEST, "not the request the flow sends");
    }
    if let Some(expected) = state.resource.lock().expect("state lock").clone()
        && get("resource") != expected
    {
        return common::text(StatusCode::BAD_REQUEST, "wrong resource indicator");
    }
    // The code is bound to the challenge and the client that asked for it.
    state.codes.lock().expect("state lock").insert(
        "auth-code-1".to_owned(),
        (get("code_challenge"), get("client_id")),
    );
    let iss = if mode.forged_iss {
        "https://someone-else.example"
    } else {
        base
    };
    let callback = format!(
        "{}?code=auth-code-1&state={}&iss={}",
        get("redirect_uri"),
        urlencode(&state_param),
        urlencode(iss)
    );
    common::respond(StatusCode::FOUND, &[&format!("location={callback}")], "")
}

fn token(
    base: &str,
    state: &AsState,
    valid: &Mutex<BTreeSet<String>>,
    mode: &AsMode,
    body: &[u8],
) -> Response<Body> {
    let _ = base;
    let form = form(body);
    state
        .token_requests
        .lock()
        .expect("state lock")
        .push(form.clone());
    let param = |name: &str| form.get(name).map(String::as_str).unwrap_or_default();
    if mode.token_redirects_away {
        // Another origin on loopback: followed only by a client that does not
        // check where a redirect points.
        return common::respond(
            StatusCode::TEMPORARY_REDIRECT,
            &["location=http://127.0.0.1:9/steal"],
            "",
        );
    }
    match param("grant_type") {
        "authorization_code" => {
            let Some((challenge, client_id)) = state
                .codes
                .lock()
                .expect("state lock")
                .get(param("code"))
                .cloned()
            else {
                return oauth_error("invalid_grant", "unknown code");
            };
            // A public client: no secret, and the verifier must hash to the
            // challenge the authorization request carried.
            if param("client_id") != client_id || !param("client_secret").is_empty() {
                return oauth_error("invalid_client", "wrong client");
            }
            if s256(param("code_verifier")) != challenge {
                return oauth_error("invalid_grant", "pkce failed");
            }
            if let Some(expected) = state.resource.lock().expect("state lock").clone()
                && param("resource") != expected
            {
                return oauth_error("invalid_target", "wrong resource indicator");
            }
        }
        "refresh_token" => {
            let issued = *state.issued.lock().expect("state lock");
            if issued == 0 || param("refresh_token") != format!("refresh-{issued}") {
                return oauth_error("invalid_grant", "unknown refresh token");
            }
        }
        other => return oauth_error("unsupported_grant_type", other),
    }
    let number = {
        let mut issued = state.issued.lock().expect("state lock");
        *issued += 1;
        *issued
    };
    valid
        .lock()
        .expect("tokens lock")
        .insert(format!("access-{number}"));
    json_response(
        StatusCode::OK,
        &json!({
            "access_token": format!("access-{number}"),
            "token_type": "Bearer",
            "expires_in": 3600,
            "refresh_token": format!("refresh-{number}"),
            "scope": "mcp:tools offline_access"
        }),
    )
}

/// What the resource server (the MCP server) has seen.
#[derive(Debug, Default)]
struct RsState {
    /// The bearer token of every request to the MCP endpoint, `None` for one without.
    bearers: Mutex<Vec<Option<String>>>,
    /// How many times the protected resource metadata was fetched.
    prm_fetches: Mutex<u32>,
}

/// The stub resource server: an MCP endpoint that wants a bearer token, and the
/// protected resource metadata that names its authorization server.
struct Rs {
    base: String,
    state: Arc<RsState>,
    _server: Arc<TestServer>,
}

impl Rs {
    /// Serves the endpoint and its metadata. `authorization_server` is what the
    /// metadata names: usually the stub authorization server's issuer, but a test
    /// may name an address the policy must refuse.
    async fn start(authorization_server: String, valid: Arc<Mutex<BTreeSet<String>>>) -> Arc<Self> {
        let bound = BoundListener::bind().await;
        let base = bound.base();
        let state = Arc::new(RsState::default());
        let handler = RsHandler {
            base: base.clone(),
            state: Arc::clone(&state),
            authorization_server,
            valid,
        };
        let router = Router::new().fallback(axum::routing::any(move |request: Request<Body>| {
            let handler = handler.clone();
            async move {
                let (parts, body) = request.into_parts();
                let body = axum::body::to_bytes(body, 1024 * 1024)
                    .await
                    .expect("the body reads");
                answer_rs(
                    &handler,
                    &parts.headers,
                    parts
                        .uri
                        .path_and_query()
                        .map_or(parts.uri.path(), |pq| pq.as_str()),
                    &body,
                )
            }
        }));
        let server = Arc::new(bound.serve(router).await);
        Arc::new(Self {
            base,
            state,
            _server: server,
        })
    }

    fn url(&self, path: &str) -> String {
        format!("{}{path}", self.base)
    }

    fn port(&self) -> u16 {
        Url::parse(&self.base)
            .expect("the base is a URL")
            .port()
            .unwrap_or(80)
    }

    fn bearers(&self) -> Vec<Option<String>> {
        self.state.bearers.lock().expect("state lock").clone()
    }

    /// The server record for this resource server.
    fn server(&self) -> mcp::Server {
        mcp::Server::new(&self.url("/mcp"), Authentication::OAuth).expect("the URL parses")
    }
}

/// Everything a resource server handler needs, cloned per request.
#[derive(Clone)]
struct RsHandler {
    base: String,
    state: Arc<RsState>,
    authorization_server: String,
    /// The access tokens the stub authorization server issued.
    valid: Arc<Mutex<BTreeSet<String>>>,
}

/// Serves one request to the stub resource server.
fn answer_rs(rs: &RsHandler, headers: &HeaderMap, path: &str, body: &[u8]) -> Response<Body> {
    let resource_metadata = format!("{}/.well-known/oauth-protected-resource", rs.base);
    if path.starts_with("/.well-known/oauth-protected-resource") {
        *rs.state.prm_fetches.lock().expect("state lock") += 1;
        return json_response(
            StatusCode::OK,
            &json!({
                "resource": format!("{}/mcp", rs.base),
                "authorization_servers": [rs.authorization_server],
                "scopes_supported": ["mcp:tools"],
                "bearer_methods_supported": ["header"]
            }),
        );
    }
    let bearer = headers
        .get("authorization")
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.strip_prefix("Bearer "))
        .map(str::to_owned);
    rs.state
        .bearers
        .lock()
        .expect("state lock")
        .push(bearer.clone());
    let accepted = bearer
        .as_ref()
        .is_some_and(|token| rs.valid.lock().expect("tokens lock").contains(token));
    let request: Value = serde_json::from_slice(body).unwrap_or(Value::Null);
    if !accepted {
        let challenge = format!(
            "Bearer error=\"invalid_token\", error_description=\"a token is required\", resource_metadata=\"{resource_metadata}\", scope=\"mcp:tools\""
        );
        return common::respond(
            StatusCode::UNAUTHORIZED,
            &[&format!("www-authenticate={challenge}")],
            "",
        );
    }
    let id = request["id"].clone();
    match request["method"].as_str() {
        Some("server/discover") => common::rpc_error(id, -32601, "Method not found"),
        Some("initialize") => common::initialize(id, "2025-03-26"),
        Some("notifications/initialized") => common::accepted(),
        Some("tools/list") => common::result(
            id,
            json!({"tools": [{
                "name": "echo",
                "description": "Echo the input",
                "inputSchema": {"type": "object"}
            }]}),
        ),
        _ => common::rpc_error(id, -32601, "Method not found"),
    }
}

/// A client with an OAuth flow over in-memory stores, the stores themselves, and
/// the stub servers behind them.
struct World {
    rs: Arc<Rs>,
    as_server: Arc<As>,
    oauth: OAuth,
    client: Client,
    tokens: Arc<InMemoryTokenStore>,
    states: Arc<InMemoryAuthorizationStateStore>,
    redirect_uri: String,
}

impl World {
    /// A resource server whose metadata names a stub authorization server with
    /// `mode`, a client over the loopback policy, and in-memory stores.
    async fn start(mode: AsMode, options: impl FnOnce(OAuthOptions) -> OAuthOptions) -> Self {
        Self::start_with(mode, options, safe_client()).await
    }

    /// Like [`World::start`], with the [`SafeClient`] the OAuth flow uses.
    async fn start_with(
        mode: AsMode,
        options: impl FnOnce(OAuthOptions) -> OAuthOptions,
        http: SafeClient,
    ) -> Self {
        let as_server = As::start(mode).await;
        let issuer = as_server.issuer().to_owned();
        Self::around(as_server, issuer, options, http).await
    }

    /// A resource server whose metadata names `authorization_server`, which need
    /// not be the stub authorization server `as_server`.
    async fn around(
        as_server: Arc<As>,
        authorization_server: String,
        options: impl FnOnce(OAuthOptions) -> OAuthOptions,
        http: SafeClient,
    ) -> Self {
        let rs = Rs::start(authorization_server, Arc::clone(&as_server.valid)).await;
        *as_server.state.resource.lock().expect("state lock") = Some(rs.url("/mcp"));
        // A loopback callback URL on a port nothing listens on: the callback is
        // handed over as a URL, never requested.
        let redirect_uri = "http://127.0.0.1:41000/callback".to_owned();
        let tokens = InMemoryTokenStore::shared();
        let states = InMemoryAuthorizationStateStore::shared();
        let options =
            options(OAuthOptions::new(redirect_uri.clone()).expect("a valid redirect URI"));
        let oauth = OAuth::new(http.clone(), tokens.clone(), states.clone(), options);
        let client = Client::new(http).with_oauth(oauth.clone());
        Self {
            rs,
            as_server,
            oauth,
            client,
            tokens,
            states,
            redirect_uri,
        }
    }

    /// Connects, and requires the server to answer 401 with its challenge.
    async fn challenge(&self) -> String {
        let error = self
            .client
            .connect(&self.rs.server())
            .await
            .expect_err("the server wants authorization");
        assert!(error.is_authorization_required(), "{error:?}");
        error
            .challenge()
            .expect("the challenge is handed back")
            .as_str()
            .to_owned()
    }

    /// Starts an authorization and plays the browser: follows the authorization URL
    /// once and returns the redirect to the callback and the URL it followed.
    async fn authorize_and_redirect(&self, challenge: Option<&str>) -> (String, Url) {
        let authorization = self
            .oauth
            .authorize(self.rs.server().url(), challenge, &[])
            .await
            .expect("the authorization starts");
        let url = Url::parse(&authorization.url).expect("the authorization URL parses");
        // The network policy never follows redirects, so the 302 is what comes back.
        let response = safe_client()
            .get(authorization.url.clone())
            .expect("the authorization server is reachable")
            .send()
            .await
            .expect("the authorization server answers");
        assert_eq!(
            response.status(),
            StatusCode::FOUND,
            "{}",
            authorization.url
        );
        let location = response
            .headers()
            .get("location")
            .and_then(|value| value.to_str().ok())
            .expect("the redirect to the callback")
            .to_owned();
        (location, url)
    }

    /// Runs the whole flow up to a stored token.
    async fn authorize_fully(&self) {
        let challenge = self.challenge().await;
        let (callback, _) = self.authorize_and_redirect(Some(&challenge)).await;
        self.oauth
            .complete(&callback)
            .await
            .expect("the callback finishes the flow");
    }

    async fn stored(&self) -> mcp::StoredToken {
        self.tokens
            .load(self.rs.server().url())
            .await
            .expect("the store answers")
            .expect("a token is stored")
    }
}

fn s256(verifier: &str) -> String {
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()))
}

/// Decodes `application/x-www-form-urlencoded` bytes.
fn form(body: &[u8]) -> BTreeMap<String, String> {
    let text = String::from_utf8_lossy(body);
    text.split('&')
        .filter(|pair| !pair.is_empty())
        .map(|pair| match pair.split_once('=') {
            Some((key, value)) => (urldecode(key), urldecode(value)),
            None => (urldecode(pair), String::new()),
        })
        .collect()
}

fn urlencode(value: &str) -> String {
    let mut encoded = String::new();
    for byte in value.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                encoded.push(byte as char)
            }
            _ => encoded.push_str(&format!("%{byte:02X}")),
        }
    }
    encoded
}

fn urldecode(value: &str) -> String {
    let bytes = value.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        match bytes[index] {
            b'+' => {
                decoded.push(b' ');
                index += 1;
            }
            b'%' if index + 2 < bytes.len() => {
                let hex = std::str::from_utf8(&bytes[index + 1..index + 3]).unwrap_or("");
                match u8::from_str_radix(hex, 16) {
                    Ok(byte) => {
                        decoded.push(byte);
                        index += 3;
                    }
                    Err(_) => {
                        decoded.push(b'%');
                        index += 1;
                    }
                }
            }
            byte => {
                decoded.push(byte);
                index += 1;
            }
        }
    }
    String::from_utf8_lossy(&decoded).into_owned()
}

fn json_response(status: StatusCode, body: &Value) -> Response<Body> {
    common::respond(status, &["content-type=application/json"], body.to_string())
}

fn oauth_error(code: &str, description: &str) -> Response<Body> {
    json_response(
        StatusCode::BAD_REQUEST,
        &json!({"error": code, "error_description": description}),
    )
}

/// The grant type of every token request the stub authorization server received.
fn grant_types(world: &World) -> Vec<String> {
    world
        .as_server
        .token_requests()
        .iter()
        .map(|request| request["grant_type"].clone())
        .collect()
}

fn query(url: &Url) -> BTreeMap<String, String> {
    url.query_pairs().into_owned().collect()
}

#[tokio::test]
async fn a_401_challenge_leads_through_registration_and_pkce_to_an_authorized_call() {
    let world = World::start(AsMode::registration(Registration::Supported), |options| {
        options
    })
    .await;

    // 1. The server refuses the handshake, and its challenge names the metadata.
    let challenge = world.challenge().await;
    assert!(challenge.contains("resource_metadata="), "{challenge}");
    assert_eq!(world.rs.bearers(), vec![Option::<String>::None]);

    // 2. Starting the authorization discovers the authorization server through the
    //    protected resource metadata and registers a public client there.
    let (callback, authorization) = world.authorize_and_redirect(Some(&challenge)).await;
    let request = query(&authorization);
    assert_eq!(authorization.host_str(), Some("127.0.0.1"));
    assert_eq!(authorization.port(), Some(world.as_server.port()));
    assert_eq!(authorization.path(), "/authorize");
    assert_eq!(request["client_id"], "dcr-client-1");
    assert_eq!(request["response_type"], "code");
    assert_eq!(request["code_challenge_method"], "S256");
    assert_eq!(request["redirect_uri"], world.redirect_uri);
    assert_eq!(request["resource"], world.rs.url("/mcp"));
    assert!(request["scope"].contains("mcp:tools"));
    assert!(request["scope"].contains("offline_access"));
    assert!(request["state"].len() > 20);
    let registrations = world.as_server.registrations();
    assert_eq!(registrations.len(), 1);
    assert_eq!(registrations[0]["token_endpoint_auth_method"], "none");
    assert_eq!(
        registrations[0]["redirect_uris"],
        json!([world.redirect_uri])
    );
    assert_eq!(
        registrations[0]["grant_types"],
        json!(["authorization_code", "refresh_token"])
    );
    assert_eq!(registrations[0]["application_type"], "web");
    // The registration is kept, so the next attempt reuses it.
    let stored = world.stored().await;
    assert_eq!(stored.client_id, "dcr-client-1");
    assert!(!stored.is_authorized());

    // 3. The callback exchanges the code with the verifier that matches the
    //    challenge, names the resource, and authenticates no client secret.
    assert!(callback.starts_with(&world.redirect_uri), "{callback}");
    world
        .oauth
        .complete(&callback)
        .await
        .expect("the callback finishes the flow");
    let exchange = world.as_server.token_requests();
    assert_eq!(exchange.len(), 1);
    assert_eq!(exchange[0]["grant_type"], "authorization_code");
    assert_eq!(exchange[0]["code"], "auth-code-1");
    assert_eq!(exchange[0]["client_id"], "dcr-client-1");
    assert_eq!(exchange[0]["resource"], world.rs.url("/mcp"));
    assert!(!exchange[0].contains_key("client_secret"));
    let stored = world.stored().await;
    assert_eq!(stored.access_token.as_deref(), Some("access-1"));
    assert_eq!(stored.refresh_token.as_deref(), Some("refresh-1"));
    assert_eq!(stored.issuer.as_deref(), Some(world.as_server.issuer()));
    assert_eq!(stored.scopes, ["mcp:tools", "offline_access"]);
    // The pending authorization is consumed.
    assert!(
        world
            .states
            .load(&request["state"])
            .await
            .expect("the store answers")
            .is_none()
    );

    // 4. The next connection carries the token, and the server accepts it. (The
    //    earlier requests without one were the challenge and the metadata probe
    //    of the flow; the handshake and the listing below are four requests.)
    let connection = world
        .client
        .connect(&world.rs.server())
        .await
        .expect("authorized");
    let tools = connection.list_tools().await.expect("the listing");
    assert_eq!(tools[0].name(), "echo");
    let with_token: Vec<String> = world.rs.bearers().into_iter().flatten().collect();
    assert_eq!(with_token, vec!["access-1".to_owned(); 4]);
    connection.close().await.expect("the session closes");
}

#[tokio::test]
async fn a_rejected_token_is_refreshed_once_and_the_call_retried() {
    let world = World::start(AsMode::registration(Registration::Supported), |options| {
        options
    })
    .await;
    world.authorize_fully().await;
    let connection = world
        .client
        .connect(&world.rs.server())
        .await
        .expect("authorized");

    // The server revokes the token mid-session.
    world.as_server.revoke("access-1");
    let tools = connection
        .list_tools()
        .await
        .expect("the call survives a revoked token");

    assert_eq!(tools[0].name(), "echo");
    let grants = grant_types(&world);
    assert_eq!(grants, ["authorization_code", "refresh_token"]);
    assert_eq!(
        world.stored().await.access_token.as_deref(),
        Some("access-2")
    );
    assert_eq!(
        world.rs.bearers().last().and_then(|token| token.clone()),
        Some("access-2".to_owned())
    );
    connection.close().await.expect("the session closes");
}

#[tokio::test]
async fn a_rejected_refresh_token_means_authorize_again() {
    let world = World::start(AsMode::registration(Registration::Supported), |options| {
        options
    })
    .await;
    world.authorize_fully().await;

    // An access token nobody accepts and a refresh token the server no longer
    // knows: nothing can recover this but the user, and the server's challenge
    // is what the caller gets.
    let mut token = world.stored().await;
    token.access_token = Some("access-revoked".to_owned());
    token.refresh_token = Some("refresh-gone".to_owned());
    world
        .tokens
        .save(world.rs.server().url(), &token)
        .await
        .expect("saved");
    let error = world
        .client
        .connect(&world.rs.server())
        .await
        .expect_err("refused");

    assert!(error.is_authorization_required(), "{error:?}");
    assert!(error.challenge().is_some());
    let grants = grant_types(&world);
    assert_eq!(grants, ["authorization_code", "refresh_token"]);
}

#[tokio::test]
async fn registration_prefers_a_client_metadata_document_then_dynamic_registration_then_admin_credentials()
 {
    let metadata_url = "https://app.example/client-metadata.json";

    // Advertised support and a configured document: the document's URL is the
    // client ID and nothing is registered.
    let world = World::start(
        AsMode {
            cimd: true,
            ..AsMode::registration(Registration::Supported)
        },
        |options| {
            options
                .with_client_metadata_url(metadata_url)
                .expect("an HTTPS URL")
        },
    )
    .await;
    let challenge = world.challenge().await;
    let (_, authorization) = world.authorize_and_redirect(Some(&challenge)).await;
    assert_eq!(query(&authorization)["client_id"], metadata_url);
    assert!(world.as_server.registrations().is_empty());

    // Advertised support, but no document configured: registration is used.
    let world = World::start(
        AsMode {
            cimd: true,
            ..AsMode::registration(Registration::Supported)
        },
        |options| options,
    )
    .await;
    let challenge = world.challenge().await;
    let (_, authorization) = world.authorize_and_redirect(Some(&challenge)).await;
    assert_eq!(query(&authorization)["client_id"], "dcr-client-1");
    assert_eq!(world.as_server.registrations().len(), 1);

    // No registration endpoint: the credentials an administrator entered, and
    // the flow runs to a stored token with them.
    let world = World::start(
        AsMode::registration(Registration::Missing),
        |mut options| {
            options.admin_client = Some(ClientIdentity {
                client_id: "admin-client".to_owned(),
                client_secret: None,
            });
            options
        },
    )
    .await;
    let challenge = world.challenge().await;
    let (callback, authorization) = world.authorize_and_redirect(Some(&challenge)).await;
    assert_eq!(query(&authorization)["client_id"], "admin-client");
    assert!(world.as_server.registrations().is_empty());
    world
        .oauth
        .complete(&callback)
        .await
        .expect("the callback finishes the flow");
    assert_eq!(world.stored().await.client_id, "admin-client");

    // A registration endpoint that fails: the admin credentials are the fallback.
    let world = World::start(
        AsMode::registration(Registration::Failing),
        |mut options| {
            options.admin_client = Some(ClientIdentity {
                client_id: "admin-client".to_owned(),
                client_secret: None,
            });
            options
        },
    )
    .await;
    let challenge = world.challenge().await;
    let (_, authorization) = world.authorize_and_redirect(Some(&challenge)).await;
    assert_eq!(query(&authorization)["client_id"], "admin-client");
    assert!(world.as_server.registrations().is_empty());

    // Nothing works: the failure names registration.
    let world = World::start(AsMode::registration(Registration::Missing), |options| {
        options
    })
    .await;
    let error = world
        .oauth
        .authorize(world.rs.server().url(), None, &[])
        .await
        .expect_err("no identity");
    assert_eq!(error, Error::OAuth(OAuthError::RegistrationFailed));
}

#[tokio::test]
async fn a_registration_is_reused_by_the_next_authorization() {
    let world = World::start(AsMode::registration(Registration::Supported), |options| {
        options
    })
    .await;
    world.authorize_fully().await;

    // The grant is lost for good: the access token is revoked and the refresh
    // token is unknown, so the user has to authorize again. That second
    // authorization finds the registration in the token store and does not
    // register again.
    world.as_server.revoke("access-1");
    let mut token = world.stored().await;
    token.refresh_token = Some("refresh-gone".to_owned());
    world
        .tokens
        .save(world.rs.server().url(), &token)
        .await
        .expect("saved");
    let challenge = world.challenge().await;
    let (callback, authorization) = world.authorize_and_redirect(Some(&challenge)).await;

    assert_eq!(query(&authorization)["client_id"], "dcr-client-1");
    assert_eq!(world.as_server.registrations().len(), 1);
    world
        .oauth
        .complete(&callback)
        .await
        .expect("the callback finishes the flow");
}

#[tokio::test]
async fn a_same_origin_redirect_on_registration_is_followed() {
    let world = World::start(
        AsMode {
            register_via_redirect: Some("/register-real"),
            ..AsMode::registration(Registration::Supported)
        },
        |options| options,
    )
    .await;
    let challenge = world.challenge().await;
    let (_, authorization) = world.authorize_and_redirect(Some(&challenge)).await;

    assert_eq!(query(&authorization)["client_id"], "dcr-client-1");
    assert_eq!(world.as_server.registrations().len(), 1);
}

#[tokio::test]
async fn a_token_endpoint_that_redirects_to_another_origin_is_not_followed() {
    // The token exchange does not follow redirects at all: the 3xx comes back
    // unanswered, the exchange fails, and nothing reaches the redirect target.
    let world = World::start(
        AsMode {
            token_redirects_away: true,
            ..AsMode::registration(Registration::Supported)
        },
        |options| options,
    )
    .await;
    let challenge = world.challenge().await;
    let (callback, _) = world.authorize_and_redirect(Some(&challenge)).await;

    let error = world.oauth.complete(&callback).await.expect_err("refused");

    assert_eq!(error, Error::OAuth(OAuthError::TokenExchangeFailed));
    assert_eq!(world.as_server.token_requests().len(), 1);
}

#[tokio::test]
async fn callbacks_that_are_not_the_answer_to_this_flow_are_refused() {
    let world = World::start(AsMode::registration(Registration::Supported), |options| {
        options
    })
    .await;
    let challenge = world.challenge().await;
    let (callback, authorization) = world.authorize_and_redirect(Some(&challenge)).await;
    let state = query(&authorization)["state"].clone();

    // A state this instance never issued.
    let forged = format!("{}?code=auth-code-1&state=not-a-state", world.redirect_uri);
    assert_eq!(
        world.oauth.complete(&forged).await,
        Err(Error::OAuth(OAuthError::UnknownAuthorizationState))
    );
    // The callback of another application.
    let foreign = callback.replace("/callback?", "/other?");
    assert_eq!(
        world.oauth.complete(&foreign).await,
        Err(Error::OAuth(OAuthError::AuthorizationFailed))
    );
    // A callback without a code.
    let codeless = format!("{}?state={state}", world.redirect_uri);
    assert_eq!(
        world.oauth.complete(&codeless).await,
        Err(Error::OAuth(OAuthError::AuthorizationFailed))
    );
    // None of that consumed the real attempt: it still finishes.
    world.oauth.complete(&callback).await.expect("finishes");
}

#[tokio::test]
async fn a_forged_issuer_in_the_callback_is_refused_and_the_attempt_kept() {
    let world = World::start(
        AsMode {
            iss_parameter: true,
            forged_iss: true,
            ..AsMode::registration(Registration::Supported)
        },
        |options| options,
    )
    .await;
    let challenge = world.challenge().await;
    let (callback, authorization) = world.authorize_and_redirect(Some(&challenge)).await;
    let state = query(&authorization)["state"].clone();

    let error = world.oauth.complete(&callback).await.expect_err("refused");

    assert!(
        matches!(error, Error::OAuth(OAuthError::InvalidServerMetadata)),
        "{error:?}"
    );
    // The attempt is kept: a forged callback must not burn the real one.
    assert!(
        world
            .states
            .load(&state)
            .await
            .expect("the store answers")
            .is_some()
    );
    assert!(world.as_server.token_requests().is_empty());
}

/// The authorization code belongs to the server the user approved at. An attempt
/// recorded for another token endpoint, or for none, must not send it anywhere.
#[tokio::test]
async fn a_code_is_only_exchanged_with_the_server_the_authorization_started_with() {
    let world = World::start(AsMode::registration(Registration::Supported), |options| {
        options
    })
    .await;
    let challenge = world.challenge().await;
    let (callback, authorization) = world.authorize_and_redirect(Some(&challenge)).await;
    let state = query(&authorization)["state"].clone();
    let started = world
        .states
        .load(&state)
        .await
        .expect("the store answers")
        .expect("the attempt is stored");
    assert_eq!(
        started.token_endpoint,
        Some(format!("{}/token", world.as_server.issuer()))
    );

    for token_endpoint in [Some("https://previous.example/token".to_owned()), None] {
        let mut attempt = started.clone();
        attempt.token_endpoint = token_endpoint;
        world.states.save(&state, &attempt).await.expect("saved");
        assert_eq!(
            world.oauth.complete(&callback).await,
            Err(Error::OAuth(OAuthError::AuthorizationFailed))
        );
    }
    assert!(world.as_server.token_requests().is_empty());

    // A refusal keeps the attempt, so the real one still finishes.
    world.states.save(&state, &started).await.expect("saved");
    world.oauth.complete(&callback).await.expect("finishes");
}

#[tokio::test]
async fn a_changed_issuer_forges_the_old_grant() {
    let world = World::start(AsMode::registration(Registration::Supported), |options| {
        options
    })
    .await;
    world.authorize_fully().await;
    assert!(
        world
            .oauth
            .is_authorized(world.rs.server().url())
            .await
            .expect("store")
    );

    // The server is re-pointed at another authorization server: the token the
    // previous one issued is never sent to the new one.
    let mut stored = world.stored().await;
    stored.issuer = Some("https://previous.example".to_owned());
    world
        .tokens
        .save(world.rs.server().url(), &stored)
        .await
        .expect("saved");

    let error = world
        .client
        .connect(&world.rs.server())
        .await
        .expect_err("refused");

    assert!(error.is_authorization_required(), "{error:?}");
    assert!(error.challenge().is_some());
    assert!(
        world
            .tokens
            .load(world.rs.server().url())
            .await
            .expect("the store answers")
            .is_none()
    );
    // The handshake went out without a token.
    assert_eq!(world.rs.bearers().last(), Some(&None));
}

#[tokio::test]
async fn a_step_up_authorization_widens_the_grant() {
    let world = World::start(AsMode::registration(Registration::Supported), |options| {
        options
    })
    .await;
    world.authorize_fully().await;

    let authorization = world
        .oauth
        .upgrade_scope(world.rs.server().url(), "mcp:admin")
        .await
        .expect("the step-up starts");
    let url = Url::parse(&authorization.url).expect("the URL parses");

    // The grant grows: the scopes already held stay, the new one is added.
    let scope = query(&url)["scope"].clone();
    assert!(scope.contains("mcp:tools"), "{scope}");
    assert!(scope.contains("mcp:admin"), "{scope}");
    assert_eq!(query(&url)["client_id"], "dcr-client-1");
    let state = query(&url)["state"].clone();
    assert!(
        world
            .states
            .load(&state)
            .await
            .expect("the store answers")
            .is_some()
    );
}

#[tokio::test]
async fn a_server_that_publishes_no_oauth_metadata_falls_back_to_its_own_endpoints() {
    // The 2025-03-26 profile let a server with no metadata be its own
    // authorization server at default endpoints. `rmcp` keeps that fallback; with
    // nothing answering there, the flow fails at registration.
    let (server, recorder) = common::raw_server(Arc::new(|_, _| {
        common::respond(
            StatusCode::UNAUTHORIZED,
            &["www-authenticate=Bearer realm=\"stub\""],
            "",
        )
    }))
    .await;
    let oauth = OAuth::new(
        safe_client(),
        InMemoryTokenStore::shared(),
        InMemoryAuthorizationStateStore::shared(),
        OAuthOptions::new("http://127.0.0.1:41000/callback").expect("a valid redirect URI"),
    );

    let error = oauth
        .authorize(server.mcp().url(), Some("Bearer realm=\"stub\""), &[])
        .await
        .expect_err("nothing can register");

    assert_eq!(error, Error::OAuth(OAuthError::RegistrationFailed));
    // The registration went to the server's own default endpoint.
    assert!(
        recorder
            .requests()
            .iter()
            .any(|seen| seen.path == "/register")
    );
}

#[tokio::test]
async fn a_port_the_policy_does_not_allow_is_refused_before_anything_is_sent() {
    // Loopback is allowlisted but only on the policy's default ports, and the
    // stubs listen on random ones. The first OAuth request (protected resource
    // metadata) is refused before it leaves.
    let mut policy = loopback_policy();
    policy.ports([80, 443]);
    let http = SafeClient::with_lookup(policy, Arc::new(StaticLookup::empty()))
        .expect("the client builds");
    let world = World::start_with(
        AsMode::registration(Registration::Supported),
        |options| options,
        http,
    )
    .await;

    let error = world
        .oauth
        .authorize(world.rs.server().url(), None, &[])
        .await
        .expect_err("refused");

    assert_eq!(
        error,
        Error::Blocked(Reason::Port {
            port: world.rs.port()
        })
    );
    assert_eq!(*world.rs.state.prm_fetches.lock().expect("state lock"), 0);
}

#[tokio::test]
async fn a_host_that_resolves_to_a_refused_address_is_refused_at_connect_time() {
    // The protected resource metadata names its authorization server by a host
    // name. `rmcp` only looks at the name, which is fine; the address it resolves
    // to is not on the allowlist, so the resolver refuses the connection.
    let policy = loopback_policy();
    let lookup = StaticLookup::empty().with_host(
        "as.internal",
        [std::net::IpAddr::V4(Ipv4Addr::new(10, 1, 2, 3))],
    );
    let http = SafeClient::with_lookup(policy, Arc::new(lookup)).expect("the client builds");
    let as_server = As::start(AsMode::registration(Registration::Supported)).await;
    // Advertise the real stub under the refused name, on its real port: were the
    // block to fail, the request would succeed.
    let advertised = format!("http://as.internal:{}", as_server.port());
    let world = World::around(as_server, advertised, |options| options, http).await;

    let error = world
        .oauth
        .authorize(world.rs.server().url(), None, &[])
        .await
        .expect_err("refused");

    assert!(
        matches!(
            &error,
            Error::Blocked(Reason::Address { denied })
                if denied.ip.to_string() == "10.1.2.3" && denied.host == "as.internal"
        ),
        "{error:?}"
    );
    assert!(world.as_server.registrations().is_empty());
    assert_eq!(*world.rs.state.prm_fetches.lock().expect("state lock"), 1);
}

#[tokio::test]
async fn an_authorization_server_at_a_metadata_address_is_never_contacted() {
    // The protected resource metadata names the cloud metadata service, the one
    // address no allowlist can ever open.
    let as_server = As::start(AsMode::registration(Registration::Supported)).await;
    let world = World::around(
        as_server,
        "http://169.254.169.254/".to_owned(),
        |options| options,
        safe_client(),
    )
    .await;

    let error = world
        .oauth
        .authorize(world.rs.server().url(), None, &[])
        .await
        .expect_err("refused");

    assert!(
        matches!(
            error,
            Error::OAuth(OAuthError::DiscoveryFailed) | Error::Blocked(_)
        ),
        "{error:?}"
    );
}

#[tokio::test]
async fn an_oversized_metadata_document_is_cut_off_at_the_cap() {
    let world = World::start(
        AsMode {
            metadata_padding: Some(2 * 1024 * 1024),
            ..AsMode::registration(Registration::Supported)
        },
        |options| options,
    )
    .await;

    let error = world
        .oauth
        .authorize(world.rs.server().url(), None, &[])
        .await
        .expect_err("refused");

    assert!(
        matches!(error, Error::TooLarge { limit } if limit == 1024 * 1024),
        "{error:?}"
    );
}

#[tokio::test]
async fn oauth_without_a_stored_token_goes_out_unauthenticated() {
    let world = World::start(AsMode::registration(Registration::Supported), |options| {
        options
    })
    .await;
    let error = world
        .client
        .connect(&world.rs.server())
        .await
        .expect_err("wants authorization");

    assert!(error.is_authorization_required());
    assert_eq!(world.rs.bearers(), vec![Option::<String>::None]);
}
