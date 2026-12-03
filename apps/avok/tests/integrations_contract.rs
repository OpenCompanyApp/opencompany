//! Exercise the Avok integration routes against the same bundle as PHP.

use laravel::{
    config::Env,
    crypt::Encrypter,
    str::Uuid,
    testing::{TestRequest, TestResponse, prelude::*},
};
use serde_json::{Value, json};

#[path = "support/identity.rs"]
mod identity;
#[path = "support/openapi.rs"]
mod openapi;
use openapi::assert_response as conforms;

const GATEWAY: &str = "/workspaces/{workspace}/ai-gateway";
const MCP: &str = "/workspaces/{workspace}/mcp-servers";
const CODEX: &str = "/workspaces/{workspace}/installation/codex";

struct Owner {
    id: String,
    prefix: String,
    session: TestResponse,
}

impl Owner {
    async fn create(app: &Application) -> Self {
        let cookies = app.get("/api/v1/auth/csrf").await;
        let owner = app
            .post("/api/v1/setup")
            .with_cookies_from(&cookies)
            .header("x-xsrf-token", cookies.cookie("XSRF-TOKEN").unwrap())
            .json(json!({
                "name": "Integration Owner", "email": "integrations@example.test",
                "workspace_name": "Integrations", "password": "test-password",
                "password_confirmation": "test-password"
            }))
            .await;
        owner.assert_status(201);
        let id = owner.json()["workspace"]["id"].as_str().unwrap().to_owned();
        Self {
            prefix: format!("/api/v1/workspaces/{id}"),
            id,
            session: owner,
        }
    }

    fn path(&self, tail: &str) -> String {
        format!("{}{tail}", self.prefix)
    }

    fn auth(&self, request: TestRequest) -> TestRequest {
        request
            .with_cookies_from(&self.session)
            .header("x-xsrf-token", self.session.cookie("XSRF-TOKEN").unwrap())
    }
}

#[laravel::test]
async fn catalogs_and_aliases_follow_the_same_encrypted_workspace_records(app: Application) {
    // Includes PHP's named-account sequence and checks all three provider
    // catalogs share the same tenancy, validation and redaction behavior.
    let owner = Owner::create(&app).await;
    for (kind, provider) in [
        ("ai", "openai"),
        ("web", "web.tavily"),
        ("chat", "telegram"),
    ] {
        let tail = format!("/{kind}-providers");
        let list = format!("/workspaces/{{workspace}}{tail}");
        let single = format!("{list}/{{provider}}");
        let accounts = format!("{single}/accounts");
        let alias = format!("{accounts}/{{alias}}");
        let url = owner.path(&format!("{tail}/{provider}"));
        let named = format!("{url}?account=sample");
        let list_resp = owner.auth(app.get(owner.path(&tail))).await;
        conforms(&list_resp, "get", &list, 200);
        let show = owner.auth(app.get(&url)).await;
        conforms(&show, "get", &single, 200);
        if kind == "web" {
            // The SPA uses the settings title from the shared integration catalog.
            assert_eq!(show.json()["name"], "Tavily Web");
        }

        let new_account = format!("{url}/accounts");
        let created = owner
            .auth(app.post(&new_account))
            .header("idempotency-key", "new-account")
            .json(json!({"alias":"sample"}))
            .await;
        conforms(&created, "post", &accounts, 201).assert_json_path("is_default", true);
        let replayed = owner
            .auth(app.post(&new_account))
            .header("idempotency-key", "new-account")
            .json(json!({"alias":"sample"}))
            .await;
        assert_eq!(created.json(), replayed.json());
        let index = owner.auth(app.get(&new_account)).await;
        conforms(&index, "get", &accounts, 200);

        let body = json!({"config": {"api_key": "test-provider-key"}, "enabled": true});
        let patched = owner.auth(app.patch(&named)).json(body).await;
        conforms(&patched, "patch", &single, 200).assert_json_path("credentials.api_key", true);
        assert!(patched.json()["config"].get("api_key").is_none());
        let named_read = owner.auth(app.get(&named)).await;
        conforms(&named_read, "get", &single, 200);
        assert!(!named_read.text().contains("test-provider-key"));

        let switched = owner
            .auth(app.put(format!("{new_account}/sample/default")))
            .await;
        conforms(&switched, "put", &format!("{alias}/default"), 204);
        let invalid = owner
            .auth(app.patch(&url))
            .json(json!({"config":{"unlisted":"bad"}}))
            .await;
        conforms(&invalid, "patch", &single, 422);
        let removed = owner
            .auth(app.delete(format!("{new_account}/sample")))
            .await;
        conforms(&removed, "delete", &alias, 204);
    }
    let settings = owner.path("/web-providers/web.tavily");
    let probe = owner
        .auth(app.post(format!("{settings}/check-connection")))
        .json(json!({"config":{"api_key":"test-key"}}))
        .await;
    conforms(
        &probe,
        "post",
        "/workspaces/{workspace}/web-providers/{provider}/check-connection",
        204,
    );

    let chat = owner
        .auth(app.post(owner.path("/chat-providers/telegram/check-connection")))
        .await;
    conforms(
        &chat,
        "post",
        "/workspaces/{workspace}/chat-providers/{provider}/check-connection",
        422,
    );
    let ai = owner
        .auth(app.post(owner.path("/ai-providers/openai/check-connection")))
        .json(json!({"config":{"url":"http://169.254.169.254"}}))
        .await;
    conforms(
        &ai,
        "post",
        "/workspaces/{workspace}/ai-providers/{provider}/check-connection",
        422,
    );
    // Use a policy-blocked saved endpoint so refresh fails before any network call.
    owner
        .auth(app.patch(owner.path("/ai-providers/openai")))
        .json(json!({"enabled":true,"config":{"url":"http://169.254.169.254"}}))
        .await
        .assert_status(200);
    let discovery = owner
        .auth(app.post(owner.path("/ai-providers/openai/refresh-models")))
        .header("idempotency-key", "blocked-model-refresh")
        .await;
    conforms(
        &discovery,
        "post",
        "/workspaces/{workspace}/ai-providers/{provider}/refresh-models",
        422,
    )
    .assert_json_path(
        "errors.provider.0",
        "Could not discover models for this provider.",
    );
}

#[laravel::test]
async fn mcp_mutations_preserve_credentials_and_hide_private_url_parts(app: Application) {
    // An unreachable server can be fixed later without revealing its credentials.
    let owner = Owner::create(&app).await;
    let base = owner.path("/mcp-servers");
    let draft = json!({"name":"Fixture server","url":"https://mcp.invalid/mcp?token=private-url-proof",
        "timeout":5,"auth_type":"bearer","auth_config":{"token":"example-secret-1234"}});
    let create = || {
        owner
            .auth(app.post(&base))
            .header("idempotency-key", "mcp-fixture")
            .json(draft.clone())
    };
    let created = create().await;
    conforms(&created, "post", MCP, 201)
        .assert_json_path("url", Value::Null)
        .assert_json_path("auth_last_four", "1234");
    assert_eq!(created.json(), create().await.json());
    assert!(!created.text().contains("private-url-proof"));
    let id = created.json()["id"].as_str().unwrap().to_owned();
    let row = format!("{base}/{id}");
    let target = format!("{MCP}/{{server}}");
    let read = owner.auth(app.get(&row)).await;
    conforms(&read, "get", &target, 200);
    let patch = owner
        .auth(app.patch(&row))
        .json(json!({"name":"Renamed","description":"Updated"}))
        .await;
    conforms(&patch, "patch", &target, 200).assert_json_path("auth_last_four", "1234");
    let list = owner.auth(app.get(&base)).await;
    conforms(&list, "get", MCP, 200);
    let check = owner
        .auth(app.post(format!("{row}/check-connection")))
        .await;
    conforms(&check, "post", &format!("{target}/check-connection"), 422);
    let check = owner
        .auth(app.post(format!("{base}/check-connection")))
        .json(json!({"url":"http://169.254.169.254"}))
        .await;
    conforms(&check, "post", &format!("{MCP}/check-connection"), 422);
    let rediscover = owner
        .auth(app.post(format!("{row}/discover-tools")))
        .header("idempotency-key", "mcp-discovery")
        .await;
    conforms(
        &rediscover,
        "post",
        &format!("{target}/discover-tools"),
        422,
    );
    let deleted = owner.auth(app.delete(&row)).await;
    conforms(&deleted, "delete", &target, 204);
}

#[laravel::test(app = operator_app)]
async fn mcp_checks_and_refreshes_tools_through_the_shared_client(app: Application) {
    use axum::{
        Json, Router,
        http::{HeaderMap, StatusCode},
        response::IntoResponse,
        routing::post,
    };
    use std::sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    };

    // Exercise the same initialization fallback as an existing MCP installation.
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/mcp", listener.local_addr().unwrap());
    let updated = Arc::new(AtomicBool::new(false));
    let fixture_state = Arc::clone(&updated);
    let stub = Router::new().route(
        "/mcp",
        post(move |headers: HeaderMap, Json(body): Json<Value>| {
            let fixture_state = Arc::clone(&fixture_state);
            async move {
                if headers
                    .get("authorization")
                    .and_then(|value| value.to_str().ok())
                    != Some("Bearer fixture-secret")
                {
                    return IntoResponse::into_response(StatusCode::UNAUTHORIZED);
                }
                let result = match body["method"].as_str() {
                    Some("server/discover") => {
                        return IntoResponse::into_response(Json(
                            json!({"jsonrpc":"2.0", "id":body["id"],
                        "error":{"code":-32601,"message":"Method not found"}}),
                        ));
                    }
                    Some("initialize") => {
                        json!({"protocolVersion":"2025-03-26", "capabilities":{"tools":{}},
                "serverInfo":{"name":"fixture","version":"1.0"}})
                    }
                    Some("notifications/initialized") => {
                        return IntoResponse::into_response(StatusCode::ACCEPTED);
                    }
                    Some("tools/list") => {
                        let description = if fixture_state.load(Ordering::Relaxed) {
                            "Updated tool"
                        } else {
                            "Fixture tool"
                        };
                        json!({"tools":[{"name":"fixture_tool","description": description,
                        "annotations":{"readOnlyHint":true},"inputSchema":{"type":"object"}}]})
                    }
                    _ => return IntoResponse::into_response(StatusCode::BAD_REQUEST),
                };
                IntoResponse::into_response(Json(
                    json!({"jsonrpc":"2.0", "id":body["id"], "result":result}),
                ))
            }
        }),
    );
    let fixture = tokio::spawn(async move { axum::serve(listener, stub).await.unwrap() });

    let owner = Owner::create(&app).await;
    let base = owner.path("/mcp-servers");
    let draft = json!({"name":"Live fixture","url":url,"timeout":5,
        "auth_type":"bearer","auth_config":{"token":"fixture-secret"}});
    let created = owner
        .auth(app.post(&base))
        .header("idempotency-key", "live-mcp-create")
        .json(draft)
        .await;
    conforms(&created, "post", MCP, 201)
        .assert_json_path("enabled", true)
        .assert_json_path("tools.0.name", "fixture_tool")
        .assert_json_path("tools.0.approved", false);
    let row = format!("{base}/{}", created.json()["id"].as_str().unwrap());
    let approval = json!({"tools":{"fixture_tool":created.json()["tools"][0]["definition_hash"]}});
    let approved = owner
        .auth(app.put(format!("{row}/tool-approvals")))
        .json(approval.clone())
        .await;
    conforms(
        &approved,
        "put",
        &format!("{MCP}/{{server}}/tool-approvals"),
        200,
    )
    .assert_json_path("tools.0.approved", true);
    let checked = owner
        .auth(app.post(format!("{row}/check-connection")))
        .await;
    conforms(
        &checked,
        "post",
        &format!("{MCP}/{{server}}/check-connection"),
        204,
    );
    updated.store(true, Ordering::Relaxed);
    let refreshed = owner
        .auth(app.post(format!("{row}/discover-tools")))
        .header("idempotency-key", "live-mcp-discovery")
        .await;
    conforms(
        &refreshed,
        "post",
        &format!("{MCP}/{{server}}/discover-tools"),
        200,
    )
    .assert_json_path("tools.0.name", "fixture_tool")
    .assert_json_path("tools.0.approved", false);
    let stale = owner
        .auth(app.put(format!("{row}/tool-approvals")))
        .json(approval)
        .await;
    conforms(
        &stale,
        "put",
        &format!("{MCP}/{{server}}/tool-approvals"),
        409,
    );
    fixture.abort();
}

#[laravel::test(app = operator_app)]
async fn mcp_oauth_callback_consumes_a_vault_grant_from_the_original_session(app: Application) {
    use axum::{
        Json, Router,
        http::{HeaderMap, StatusCode},
        response::IntoResponse,
        routing::{get, post},
    };
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };

    // Both resource and authorization endpoints use the loopback test policy.
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let issuer = format!("http://{}", listener.local_addr().unwrap());
    let metadata_route = format!("{issuer}/.well-known/oauth-protected-resource");
    let url = format!("{issuer}/mcp");
    let exchanges = Arc::new(AtomicUsize::new(0));
    let token_requests = Arc::clone(&exchanges);
    let metadata = json!({"issuer":issuer,"authorization_endpoint":format!("{issuer}/authorize"),
        "token_endpoint":format!("{issuer}/token"),"response_types_supported":["code"],
        "code_challenge_methods_supported":["S256"],"token_endpoint_auth_methods_supported":["none"],
        "authorization_response_iss_parameter_supported":true});
    let resource = json!({"resource":url,"authorization_servers":[issuer],
        "scopes_supported":["mcp:tools"],"bearer_methods_supported":["header"]});
    let stub = Router::new()
        .route("/.well-known/oauth-authorization-server", get(move || async move { Json(metadata) }))
        .route("/.well-known/oauth-protected-resource", get(move || async move { Json(resource) }))
        .route("/token", post(move |body: String| async move {
            let parameters = url::form_urlencoded::parse(body.as_bytes()).collect::<std::collections::BTreeMap<_,_>>();
            assert_eq!(parameters.get("code").map(AsRef::as_ref), Some("fixture-code"));
            assert!(parameters.contains_key("code_verifier"));
            token_requests.fetch_add(1, Ordering::Relaxed);
            Json(json!({"token_type":"Bearer","access_token":"fixture-access-value","expires_in":600,
                "scope":"mcp:tools","refresh_token":"fixture-refresh-value"}))
        }))
        .route("/mcp", post(move |headers: HeaderMap, Json(body): Json<Value>| async move {
            if headers.get("authorization").and_then(|value| value.to_str().ok()) != Some("Bearer fixture-access-value") {
                return IntoResponse::into_response((StatusCode::UNAUTHORIZED,
                    [("www-authenticate", format!("Bearer resource_metadata=\"{metadata_route}\", scope=\"mcp:tools\""))]));
            }
            let id = &body["id"];
            match body["method"].as_str() {
                Some("server/discover") => IntoResponse::into_response(Json(json!({"jsonrpc":"2.0","id":id,
                    "error":{"code":-32601,"message":"Method not found"}}))),
                Some("initialize") => IntoResponse::into_response(Json(json!({"jsonrpc":"2.0","id":id,"result":{
                    "protocolVersion":"2025-03-26","capabilities":{"tools":{}},"serverInfo":{"name":"fixture","version":"1"}}}))),
                Some("notifications/initialized") => IntoResponse::into_response(StatusCode::ACCEPTED),
                _ => IntoResponse::into_response(StatusCode::BAD_REQUEST),
            }
        }));
    let fixture = tokio::spawn(async move { axum::serve(listener, stub).await.unwrap() });
    let owner = Owner::create(&app).await;
    let created = owner
        .auth(app.post(owner.path("/mcp-servers")))
        .header("idempotency-key", "oauth-mcp-create")
        .json(
            json!({"name":"OAuth fixture","url":url,"auth_type":"oauth","timeout":5,
            "auth_config":{"client_id":"fixture-client"}}),
        )
        .await;
    conforms(&created, "post", MCP, 201).assert_json_path("auth_configured", false);
    let row = owner.path(&format!(
        "/mcp-servers/{}",
        created.json()["id"].as_str().unwrap()
    ));
    let start = || owner.auth(app.post(format!("{row}/oauth/authorizations")));
    let authorization = start().await;
    conforms(
        &authorization,
        "post",
        &format!("{MCP}/{{server}}/oauth/authorizations"),
        201,
    );
    let callback = |response: &TestResponse| {
        let body = response.json();
        let url = url::Url::parse(body["authorization_url"].as_str().unwrap()).unwrap();
        let state = url
            .query_pairs()
            .find(|(name, _)| name == "state")
            .unwrap()
            .1;
        assert!(url.query_pairs().any(|(name, _)| name == "code_challenge"));
        let query = url::form_urlencoded::Serializer::new(String::new())
            .append_pair("state", &state)
            .append_pair("code", "fixture-code")
            .append_pair("iss", &issuer)
            .finish();
        format!("/api/v1/mcp/oauth/callback?{query}")
    };
    let first = callback(&authorization);
    let cookies = app.get("/api/v1/auth/csrf").await;
    let other_session = app
        .post("/api/v1/auth/login")
        .with_cookies_from(&cookies)
        .header("x-xsrf-token", cookies.cookie("XSRF-TOKEN").unwrap())
        .json(json!({"email":"integrations@example.test","password":"test-password"}))
        .await;
    other_session.assert_status(200);
    let stolen = app.get(&first).with_cookies_from(&other_session).await;
    conforms(&stolen, "get", "/mcp/oauth/callback", 404);
    assert_eq!(exchanges.load(Ordering::Relaxed), 0);
    let completed = owner.auth(app.get(&first)).await;
    conforms(&completed, "get", "/mcp/oauth/callback", 204);
    conforms(
        &owner.auth(app.get(&first)).await,
        "get",
        "/mcp/oauth/callback",
        404,
    );
    owner
        .auth(app.get(&row))
        .await
        .assert_json_path("auth_configured", true);
    owner
        .auth(app.post(format!("{row}/check-connection")))
        .await
        .assert_status(204);
    assert_eq!(exchanges.load(Ordering::Relaxed), 1);
    let ciphertext =
        laravel::db::query!("SELECT ciphertext FROM vault_secrets WHERE name = 'mcp_oauth_token'")
            .scalar::<String>()
            .await
            .unwrap()
            .unwrap();
    assert!(!ciphertext.contains("fixture-access-value"));
    assert!(
        Encrypter::from_config(&laravel::config().app)
            .unwrap()
            .decrypt_string(&ciphertext)
            .is_err()
    );

    let expired = callback(&start().await);
    laravel::db::query!("UPDATE mcp_oauth_attempts SET expires_at = now() - interval '1 minute'")
        .update()
        .await
        .unwrap();
    conforms(
        &owner.auth(app.get(&expired)).await,
        "get",
        "/mcp/oauth/callback",
        404,
    );
    assert_eq!(exchanges.load(Ordering::Relaxed), 1);
    fixture.abort();
}

fn operator_app() -> Application {
    integration_app(120, 20)
}

fn rate_limited_app() -> Application {
    integration_app(1, 1)
}

fn integration_app(per_key: u32, auth_failures: u32) -> Application {
    let mut env: Env = app::testing::environment();
    env.set(vec![
        ("APP_ENV".into(), "testing".into()),
        ("APP_URL".into(), "http://localhost".into()),
        ("SESSION_DRIVER".into(), "memory".into()),
        ("CACHE_STORE".into(), "memory".into()),
        ("QUEUE_CONNECTION".into(), "sync".into()),
        ("BCRYPT_ROUNDS".into(), "4".into()),
        (
            "PLATFORM_OPERATOR_EMAILS".into(),
            "integrations@example.test".into(),
        ),
        ("AI_ALLOWED_PRIVATE_HOSTS".into(), "127.0.0.1".into()),
        ("MCP_ALLOWED_PRIVATE_HOSTS".into(), "127.0.0.1".into()),
        (
            "VAULT_KEY".into(),
            Encrypter::generate_key(laravel::crypt::Cipher::Aes256Cbc),
        ),
        (
            "RATE_LIMIT_AI_GATEWAY_PER_MINUTE".into(),
            per_key.to_string(),
        ),
        (
            "RATE_LIMIT_AI_GATEWAY_AUTH_FAILURES_PER_MINUTE".into(),
            auth_failures.to_string(),
        ),
        (
            "APP_KEY".into(),
            Encrypter::generate_key(laravel::crypt::Cipher::Aes256Cbc),
        ),
    ]);
    app::app::configure(env)
        .unwrap()
        .refresh_database()
        .create()
}

#[laravel::test(app = operator_app)]
async fn codex_uses_an_installation_operator_and_opaque_attempts(app: Application) {
    let owner = Owner::create(&app).await;
    let base = owner.path("/installation/codex");
    let connection = owner.auth(app.get(format!("{base}/connection"))).await;
    conforms(&connection, "get", &format!("{CODEX}/connection"), 200)
        .assert_json_path("authenticated", false);
    let check = owner
        .auth(app.post(format!("{base}/check-connection")))
        .await;
    conforms(&check, "post", &format!("{CODEX}/check-connection"), 422);
    // A missing key is rejected before contacting the installation's OAuth issuer.
    let start = owner
        .auth(app.post(format!("{base}/device-attempts")))
        .await;
    conforms(&start, "post", &format!("{CODEX}/device-attempts"), 422).assert_json_path(
        "errors.idempotency_key.0",
        "A valid Idempotency-Key header is required.",
    );
    let missing = Uuid::new_v4();
    let poll = owner
        .auth(app.post(format!("{base}/device-attempts/{missing}/poll")))
        .await;
    conforms(
        &poll,
        "post",
        &format!("{CODEX}/device-attempts/{{attempt}}/poll"),
        404,
    );
    let logout = owner.auth(app.delete(format!("{base}/connection"))).await;
    conforms(&logout, "delete", &format!("{CODEX}/connection"), 204);
}

#[laravel::test]
async fn gateway_keys_replay_audit_scope_and_revoke(app: Application) {
    let owner = Owner::create(&app).await;
    let urls = owner.path("/ai-gateway");
    let settings = format!("{urls}/settings");
    let keys = format!("{urls}/keys");
    let read = owner.auth(app.get(&settings)).await;
    conforms(&read, "get", &format!("{GATEWAY}/settings"), 200);
    let put = owner
        .auth(app.put(&settings))
        .json(json!({"enabled":true,"enabled_models":["openai:scope-fixture","openai:outside"]}))
        .await;
    conforms(&put, "put", &format!("{GATEWAY}/settings"), 200);

    let body = json!({"name":"Scoped fixture","scopes":{"actions":["models.list"],"models":["openai:scope-fixture"]}});
    let issue = || {
        owner
            .auth(app.post(&keys))
            .header("idempotency-key", "test-gateway-key")
            .json(body.clone())
    };
    let issued = issue().await;
    conforms(&issued, "post", &format!("{GATEWAY}/keys"), 201);
    assert_eq!(issued.json(), issue().await.json());
    let bearer = format!("Bearer {}", issued.json()["key"].as_str().unwrap());
    let key_id = issued.json()["id"].as_str().unwrap().to_owned();

    let workspace_id = Uuid::parse_str(&owner.id).unwrap();
    let receipt: String = laravel::db::query!(
        "SELECT body::text AS body FROM api_request_replays WHERE workspace_id = {workspace_id}"
    )
    .select_one()
    .await
    .unwrap()
    .unwrap()
    .try_get("body")
    .unwrap();
    let encrypted: String = serde_json::from_str(&receipt).unwrap();
    assert!(!encrypted.contains(issued.json()["key"].as_str().unwrap()));

    let list_keys = owner.auth(app.get(&keys)).await;
    conforms(&list_keys, "get", &format!("{GATEWAY}/keys"), 200);
    assert!(
        !list_keys
            .text()
            .contains(issued.json()["key"].as_str().unwrap())
    );
    let models = app
        .get("/api/ai-gateway/v1/models")
        .header("authorization", &bearer)
        .await;
    models
        .assert_status(200)
        .assert_json_path("data.0.id", "openai:scope-fixture");
    assert_eq!(models.json()["data"].as_array().unwrap().len(), 1);
    let denied = app
        .post("/api/ai-gateway/v1/chat/completions")
        .header("authorization", &bearer)
        .json(json!({"model":"openai:scope-fixture","messages":[{"role":"user","content":"Hi"}]}))
        .await;
    denied
        .assert_status(403)
        .assert_json_path("error.code", "api_key_scope_action");

    let revoked = owner.auth(app.delete(format!("{keys}/{key_id}"))).await;
    conforms(&revoked, "delete", &format!("{GATEWAY}/keys/{{key}}"), 204);
    let denied = app
        .get("/api/ai-gateway/v1/models")
        .header("authorization", &bearer)
        .await;
    denied
        .assert_status(401)
        .assert_json_path("error.code", "invalid_api_key");
    let history = owner
        .auth(app.get(format!("{keys}?include_revoked=true")))
        .await;
    conforms(&history, "get", &format!("{GATEWAY}/keys"), 200);
    assert!(history.json()["data"][0]["revoked_at"].is_string());

    let workspace = Uuid::parse_str(&owner.id).unwrap();
    let events = laravel::db::query!("SELECT type FROM workspace_events WHERE workspace_id = {workspace} AND source = 'ai-gateway' ORDER BY position")
        .select().await.unwrap();
    let names = events
        .iter()
        .map(|event| event.try_get::<String>("type").unwrap())
        .collect::<Vec<_>>();
    assert_eq!(names, ["ai_gateway.key.create", "ai_gateway.key.revoke"]);
}

#[laravel::test]
async fn workspace_role_alone_cannot_administer_installation_codex(app: Application) {
    let owner = Owner::create(&app).await;
    let response = owner
        .auth(app.get(owner.path("/installation/codex/connection")))
        .await;
    conforms(&response, "get", &format!("{CODEX}/connection"), 403)
        .assert_json_path("code", "platform_operator_required");
}

#[laravel::test]
async fn known_foreign_workspaces_are_concealed_before_integration_validation(app: Application) {
    let owner = Owner::create(&app).await;
    let foreign = Uuid::new_v4();
    identity::actor_in_workspace("foreign-admin", foreign, "admin")
        .await
        .unwrap();
    let response = owner
        .auth(app.post(format!("/api/v1/workspaces/{foreign}/mcp-servers")))
        .json(json!({"name":"Never written"}))
        .await;
    conforms(&response, "post", MCP, 404);
}

#[laravel::test]
async fn memory_catalogs_and_local_model_status_follow_the_bundle(app: Application) {
    let owner = Owner::create(&app).await;
    for tail in [
        "/memory/settings",
        "/memory/summary-model-providers",
        "/embedding-models",
        "/reranking-models",
        "/ollama/status",
    ] {
        let response = owner.auth(app.get(owner.path(tail))).await;
        conforms(
            &response,
            "get",
            &format!("/workspaces/{{workspace}}{tail}"),
            200,
        );
    }
    let body =
        json!({"memory_compaction_enabled": false, "model_context_windows": {"example": 512}});
    let response = owner
        .auth(app.patch(owner.path("/memory/settings")))
        .json(body)
        .await;
    conforms(
        &response,
        "patch",
        "/workspaces/{workspace}/memory/settings",
        200,
    )
    .assert_json_path("memory_compaction_enabled", false);

    let workspace_id = Uuid::parse_str(&owner.id).unwrap();
    let foreign = Uuid::new_v4();
    identity::actor_in_workspace("foreign-memory-owner", foreign, "admin")
        .await
        .unwrap();
    laravel::db::query!(
        "INSERT INTO embedding_cache (id, workspace_id, provider, model, embedding)
         VALUES ('local-vector', {workspace_id}, 'old', 'old', '[1,2]'::vector),
                ('foreign-vector', {foreign}, 'old', 'old', '[1,2]'::vector)"
    )
    .insert()
    .await
    .unwrap();
    let response = owner
        .auth(app.patch(owner.path("/memory/settings")))
        .json(json!({"memory_embedding_model":"other:model"}))
        .await;
    conforms(
        &response,
        "patch",
        "/workspaces/{workspace}/memory/settings",
        200,
    )
    .assert_json_path("memory_embedding_model", "other:model");
    let vectors = laravel::db::query!("SELECT id FROM embedding_cache ORDER BY id")
        .select()
        .await
        .unwrap()
        .iter()
        .map(|row| row.try_get::<String>("id").unwrap())
        .collect::<Vec<_>>();
    assert_eq!(vectors, ["foreign-vector"]);

    let response = owner
        .auth(app.post(owner.path("/ollama/pull-model")))
        .json(json!({"model":""}))
        .await;
    conforms(
        &response,
        "post",
        "/workspaces/{workspace}/ollama/pull-model",
        422,
    );
}

#[laravel::test]
async fn telegram_log_summaries_exclude_provider_payloads(app: Application) {
    let owner = Owner::create(&app).await;
    owner
        .auth(app.patch(owner.path("/chat-providers/telegram")))
        .json(json!({"enabled":true}))
        .await
        .assert_status(200);
    let workspace = Uuid::parse_str(&owner.id).unwrap();
    let setting: String = laravel::db::query!("SELECT id FROM integration_settings WHERE workspace_id = {workspace} AND integration_id = 'telegram'")
        .select_one().await.unwrap().unwrap().try_get("id").unwrap();
    let receipt_id = Uuid::new_v4();
    let delivery_id = Uuid::parse_str("00000000-0000-4000-8000-000000000001").unwrap();
    let older_id = Uuid::parse_str("00000000-0000-4000-8000-000000000002").unwrap();
    let tied_id = Uuid::parse_str("00000000-0000-4000-8000-000000000003").unwrap();
    let undated_id = Uuid::new_v4();
    laravel::db::query!("INSERT INTO telegram_update_receipts
        (id, workspace_id, integration_setting_id, update_id, payload_hash, payload, received_at, status)
        VALUES ({receipt_id}, {workspace}, {setting}, '1', 'test-hash', '[\"private-inbound\"]'::json, now(), 'failed')")
        .insert().await.unwrap();
    let payload = json!({"method": "sendMessage", "text": "private-outbound"}).to_string();
    // The newest delivery has the lowest ID. Two older deliveries share a
    // timestamp, so page two also checks the ID tiebreaker and excludes NULLs.
    laravel::db::query!(
        "INSERT INTO telegram_deliveries
        (id, workspace_id, integration_setting_id, chat_id, request_payload, created_at, status)
        VALUES ({delivery_id}, {workspace}, {setting}, '42', {payload}::json, now(), 'failed'),
               ({older_id}, {workspace}, {setting}, '42', {payload}::json, now() - interval '1 minute', 'sent'),
               ({tied_id}, {workspace}, {setting}, '42', {payload}::json, now() - interval '1 minute', 'sent'),
               ({undated_id}, {workspace}, {setting}, '42', {payload}::json, NULL, 'sent')"
    )
    .insert()
    .await
    .unwrap();

    let diagnostics = owner
        .auth(app.get(owner.path("/telegram/diagnostics")))
        .await;
    conforms(
        &diagnostics,
        "get",
        "/workspaces/{workspace}/telegram/diagnostics",
        200,
    )
    .assert_json_path("failed_receipts_24h", 1)
    .assert_json_path("failed_deliveries_24h", 1);
    let receipts = owner.auth(app.get(owner.path("/telegram/receipts"))).await;
    conforms(
        &receipts,
        "get",
        "/workspaces/{workspace}/telegram/receipts",
        200,
    );
    assert!(!receipts.text().contains("private-inbound"));
    let deliveries = owner
        .auth(app.get(owner.path("/telegram/deliveries?limit=2")))
        .await;
    conforms(
        &deliveries,
        "get",
        "/workspaces/{workspace}/telegram/deliveries",
        200,
    )
    .assert_json_path("data.0.method", "sendMessage")
    .assert_json_path("data.0.id", delivery_id.to_string())
    .assert_json_path("data.1.id", tied_id.to_string());
    assert!(!deliveries.text().contains("private-outbound"));
    let first_page = deliveries.json();
    let cursor = first_page["meta"]["next_cursor"].as_str().unwrap();
    let query = url::form_urlencoded::Serializer::new(String::new())
        .append_pair("limit", "2")
        .append_pair("cursor", cursor)
        .finish();
    let next_page = owner
        .auth(app.get(owner.path(&format!("/telegram/deliveries?{query}"))))
        .await;
    conforms(
        &next_page,
        "get",
        "/workspaces/{workspace}/telegram/deliveries",
        200,
    )
    .assert_json_path("data.0.id", older_id.to_string())
    .assert_json_path("meta.next_cursor", Value::Null);
    assert_eq!(next_page.json()["data"].as_array().unwrap().len(), 1);
    assert!(!next_page.text().contains("private-outbound"));
    let health = owner
        .auth(app.post(owner.path("/telegram/check-health")))
        .await;
    conforms(
        &health,
        "post",
        "/workspaces/{workspace}/telegram/check-health",
        404,
    );
}

#[laravel::test(app = operator_app)]
async fn gateway_streams_catalog_resolved_calls_and_records_usage(app: Application) {
    // Serve deterministic transport responses on an operator-allowlisted
    // loopback endpoint. No vendor credentials or calls are used.
    use axum::{
        Json, Router,
        http::HeaderMap,
        routing::{get, post},
    };

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let upstream = listener.local_addr().unwrap();
    let fake = Router::new()
        .route("/v1/models", get(|| async { Json(json!({"data":[{"id":"fixture-model"}]})) }))
        .route("/v1/chat/completions", post(|headers: HeaderMap, Json(body): Json<Value>| async move {
            assert_eq!(headers["authorization"], "Bearer synthetic-provider-credential");
            assert_eq!(body["model"], "fixture-model");
            if body["stream"] == true {
                axum::response::IntoResponse::into_response(([(axum::http::header::CONTENT_TYPE, "text/event-stream")], concat!(
                    "data: {\"choices\":[{\"index\":0,\"delta\":{\"content\":\"Hello\"},\"finish_reason\":null}]}\n\n",
                    "data: {\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"stop\"}]}\n\n",
                    "data: {\"choices\":[],\"usage\":{\"prompt_tokens\":1,\"completion_tokens\":1,\"total_tokens\":2}}\n\n",
                    "data: [DONE]\n\n",
                )))
            } else {
                axum::response::IntoResponse::into_response(Json(json!({
                    "choices": [{"index": 0, "message": {"role": "assistant", "content": "Hello"}, "finish_reason": "stop"}],
                    "usage": {"prompt_tokens": 1, "completion_tokens": 1, "total_tokens": 2}
                })))
            }
        }))
        .route("/v1/embeddings", post(|| async { Json(json!({"data":[{"index":0,"embedding":[0.5,-0.5]}],
            "usage":{"prompt_tokens":1,"total_tokens":1}})) }));
    let fake = tokio::spawn(async move { axum::serve(listener, fake).await.unwrap() });

    let owner = Owner::create(&app).await;
    let provider = owner.path("/ai-providers/openai");
    owner
        .auth(app.patch(&provider))
        .json(json!({
            "enabled":true, "config":{"url":format!("http://{upstream}/v1"),
            "api_key":"synthetic-provider-credential", "default_model":"fixture-model"}
        }))
        .await
        .assert_status(200);
    let discovered = owner
        .auth(app.post(format!("{provider}/refresh-models")))
        .header("idempotency-key", "models")
        .await;
    conforms(
        &discovered,
        "post",
        "/workspaces/{workspace}/ai-providers/{provider}/refresh-models",
        200,
    )
    .assert_json_path("models.fixture-model", "fixture-model");
    let probe = owner
        .auth(app.post(format!("{provider}/check-connection")))
        .await;
    conforms(
        &probe,
        "post",
        "/workspaces/{workspace}/ai-providers/{provider}/check-connection",
        204,
    );

    owner
        .auth(app.put(owner.path("/ai-gateway/settings")))
        .json(json!({"enabled":true,"enabled_models":["openai:fixture-model"]}))
        .await
        .assert_status(200);
    let issued = owner
        .auth(app.post(owner.path("/ai-gateway/keys")))
        .header("idempotency-key", "stream-test")
        .json(json!({"name":"Streaming client"}))
        .await;
    let auth = format!("Bearer {}", issued.json()["key"].as_str().unwrap());
    let chat =
        |stream| {
            app.post("/api/ai-gateway/v1/chat/completions").header("authorization", &auth)
        .json(json!({"model":"openai:fixture-model","messages":[{"role":"user","content":"Hi"}],
            "stream":stream,"stream_options":{"include_usage":true}}))
        };
    chat(false)
        .await
        .assert_status(200)
        .assert_json_path("choices.0.message.content", "Hello");
    let streamed = chat(true).await;
    streamed.assert_status(200);
    assert_eq!(streamed.header("content-type"), Some("text/event-stream"));
    let body = streamed.text();
    assert!(body.contains("\"content\":\"Hello\""));
    assert!(body.contains("\"total_tokens\":2"));
    assert!(body.ends_with("data: [DONE]\n\n"));

    let embedded = app
        .post("/api/ai-gateway/v1/embeddings")
        .header("authorization", &auth)
        .json(json!({"model":"openai:fixture-model","input":"Hi"}))
        .await;
    embedded
        .assert_status(200)
        .assert_json_path("data.0.embedding", json!([0.5, -0.5]));
    fake.abort();
}

#[laravel::test(app = rate_limited_app)]
async fn gateway_tracks_key_usage_and_failed_authentication_separately(app: Application) {
    // The second call for one key is limited while a separate key still works.
    // Once the IP spends its failure budget, even a valid key is refused.
    let owner = Owner::create(&app).await;
    let url = owner.path("/ai-gateway/keys");
    let issue = |name| {
        owner
            .auth(app.post(&url))
            .header("idempotency-key", name)
            .json(json!({"name": name}))
    };
    let first = issue("first").await;
    let second = issue("second").await;
    let third = issue("third").await;
    let first = format!("Bearer {}", first.json()["key"].as_str().unwrap());
    let second = format!("Bearer {}", second.json()["key"].as_str().unwrap());
    let third = format!("Bearer {}", third.json()["key"].as_str().unwrap());

    let path = "/api/ai-gateway/v1/models";
    let models = |key| app.get(path).header("authorization", key);
    models(first.as_str()).await.assert_status(200);
    let limited = models(first.as_str()).await;
    limited.assert_status(429);
    assert!(limited.header("retry-after").is_some());
    models(second.as_str()).await.assert_status(200);
    app.get(path).await.assert_status(401);
    let blocked = models(third.as_str()).await;
    blocked
        .assert_status(429)
        .assert_json_path("error.code", "rate_limit_exceeded");
    assert!(blocked.header("retry-after").is_some());
}
