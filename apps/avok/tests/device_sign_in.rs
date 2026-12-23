//! Device sign-in through its public routes: a device asks, a person answers.

use laravel::testing::{TestRequest, TestResponse, prelude::*};
use serde_json::{Value, json};
use uuid::Uuid;

#[path = "support/identity.rs"]
mod identity;
#[path = "support/openapi.rs"]
mod openapi;

use identity::actor_in_workspace;
use openapi::assert_response;

const START: &str = "/auth/device-sign-ins";
const TOKEN: &str = "/auth/device-sign-ins/token";
const LOOKUP: &str = "/auth/device-sign-ins/lookup";
const APPROVE: &str = "/workspaces/{workspace}/device-sign-ins/approve";
const DENY: &str = "/workspaces/{workspace}/device-sign-ins/deny";

fn acting(request: TestRequest, id: &str) -> TestRequest {
    request
        .with_session(app::testing::acting_as(id))
        .with_session(json!({"_token": "device-test-xsrf"}))
        .header("x-xsrf-token", "device-test-xsrf")
}

/// The app that wants to sign in. It never sends a cookie or an XSRF header.
struct Device {
    device_code: String,
    user_code: String,
}

impl Device {
    async fn start(app: &Application, scopes: &[&str]) -> Self {
        let started = app
            .post("/api/v1/auth/device-sign-ins")
            .json(json!({"device_name": "oc on pi-kitchen", "scopes": scopes}))
            .await;
        assert_response(&started, "post", START, 201);
        assert_eq!(started.header("cache-control"), Some("no-store"));
        let body = started.json();
        let text = |key: &str| body[key].as_str().unwrap().to_owned();
        let page = format!("{}/device", laravel::config().app.url.trim_end_matches('/'));
        assert_eq!(text("verification_uri"), page);
        assert_eq!(
            text("verification_uri_complete"),
            format!("{page}#{}", text("user_code"))
        );
        Self {
            device_code: text("device_code"),
            user_code: text("user_code"),
        }
    }

    /// Poll as soon as the interval allows.
    async fn poll(&self, app: &Application) -> TestResponse {
        laravel::db::query!(
            "UPDATE identity_device_grants SET next_poll_at = now() - INTERVAL '1 second'"
        )
        .update()
        .await
        .unwrap();
        self.poll_at_once(app).await
    }

    async fn poll_at_once(&self, app: &Application) -> TestResponse {
        app.post("/api/v1/auth/device-sign-ins/token")
            .json(json!({"device_code": self.device_code}))
            .await
    }

    async fn assert_waits_with(&self, app: &Application, code: &str) {
        assert_response(&self.poll(app).await, "post", TOKEN, 400).assert_json_path("code", code);
    }
}

async fn look_up(app: &Application, person: &str, code: &str) -> TestResponse {
    acting(app.post("/api/v1/auth/device-sign-ins/lookup"), person)
        .json(json!({"user_code": code}))
        .await
}

/// Send `approve` or `deny` for a code from this person's browser.
async fn answer(
    app: &Application,
    person: &str,
    workspace: Uuid,
    answer: &str,
    code: &str,
) -> TestResponse {
    acting(app.post(answer_path(workspace, answer)), person)
        .json(json!({"user_code": code}))
        .await
}

fn answer_path(workspace: Uuid, answer: &str) -> String {
    format!("/api/v1/workspaces/{workspace}/device-sign-ins/{answer}")
}

/// Everything the audit log and the event log hold, as text.
async fn recorded() -> String {
    laravel::db::query!(
        "SELECT concat(
            (SELECT string_agg(l::text, ' ') FROM authorization_ledger_entries l),
            (SELECT string_agg(e::text, ' ') FROM workspace_events e))"
    )
    .scalar::<String>()
    .await
    .unwrap()
    .unwrap()
}

#[laravel::test]
async fn a_person_approves_a_device_for_one_workspace_and_revokes_it(app: Application) {
    let workspace = Uuid::new_v4();
    let other = Uuid::new_v4();
    // A viewer may let a device read, although the answer is an unsafe request.
    actor_in_workspace("ada", workspace, "viewer")
        .await
        .unwrap();
    actor_in_workspace("ada", other, "member").await.unwrap();
    actor_in_workspace("eve", other, "admin").await.unwrap();

    let device = Device::start(&app, &["workspace.read", "me.read"]).await;
    assert_response(&device.poll_at_once(&app).await, "post", TOKEN, 400)
        .assert_json_path("code", "slow_down");
    device
        .assert_waits_with(&app, "authorization_pending")
        .await;

    let guest = app.get("/api/v1/auth/csrf").await;
    let anonymous = app
        .post("/api/v1/auth/device-sign-ins/lookup")
        .with_cookies_from(&guest)
        .header("x-xsrf-token", guest.cookie("XSRF-TOKEN").unwrap())
        .json(json!({"user_code": device.user_code}))
        .await;
    assert_response(&anonymous, "post", LOOKUP, 401);

    // People type codes in lower case and with their own separators.
    let typed = device.user_code.to_lowercase().replace('-', " ");
    let pending = look_up(&app, "ada", &typed).await;
    assert_response(&pending, "post", LOOKUP, 200)
        .assert_json_path("device_name", "oc on pi-kitchen")
        .assert_json_path("scopes", json!(["me.read", "workspace.read"]));

    // A person outside the workspace cannot bind the device to it.
    let foreign = answer(&app, "eve", workspace, "approve", &device.user_code).await;
    assert_response(&foreign, "post", APPROVE, 404);
    let approved = answer(&app, "ada", workspace, "approve", &typed).await;
    assert_response(&approved, "post", APPROVE, 204);
    let again = answer(&app, "ada", other, "approve", &device.user_code).await;
    assert_response(&again, "post", APPROVE, 404);

    let issued = device.poll(&app).await;
    assert_response(&issued, "post", TOKEN, 200)
        .assert_json_path("token_type", "Bearer")
        .assert_json_path("expires_in", 30 * 24 * 3600)
        .assert_json_path("workspace.id", workspace.to_string());
    assert_eq!(issued.header("cache-control"), Some("no-store"));
    device.assert_waits_with(&app, "expired_token").await;

    let secret = issued.json()["access_token"].as_str().unwrap().to_owned();
    let read = async |path: String, status: u16| {
        app.get(path)
            .header("authorization", format!("Bearer {secret}"))
            .await
            .assert_status(status);
    };
    read(format!("/api/v1/workspaces/{workspace}"), 200).await;
    read(format!("/api/v1/workspaces/{other}"), 404).await;
    read("/api/v1/me".into(), 200).await;

    // The token list names the device, and the audit log names the token.
    let tokens = format!("/api/v1/workspaces/{workspace}/personal-access-tokens");
    let list = acting(app.get(&tokens), "ada").await;
    list.assert_ok()
        .assert_json_path("data.0.name", "oc on pi-kitchen");
    let id = list.json()["data"][0]["id"].as_str().unwrap().to_owned();
    let entry = laravel::db::query!(
        "SELECT action, actor_id, resource_id, details::text AS details
        FROM authorization_ledger_entries WHERE workspace_id = {workspace}"
    )
    .select()
    .await
    .unwrap();
    assert_eq!(entry.len(), 1);
    let field = |name: &str| entry[0].try_get::<String>(name).unwrap();
    assert_eq!(field("action"), "device_sign_in.approve");
    assert_eq!(field("actor_id"), "ada");
    assert_eq!(field("resource_id"), id);
    let details: Value = serde_json::from_str(&field("details")).unwrap();
    assert_eq!(details["device_name"], "oc on pi-kitchen");
    let recorded = recorded().await;
    for private in [&device.device_code, &device.user_code, &secret] {
        assert!(!recorded.contains(private.as_str()));
        assert!(!list.text().contains(private.as_str()));
    }

    acting(app.delete(format!("{tokens}/{id}")), "ada")
        .await
        .assert_status(204);
    read(format!("/api/v1/workspaces/{workspace}"), 401).await;
}

#[laravel::test]
async fn a_denied_device_stops_and_the_denial_is_audited(app: Application) {
    let workspace = Uuid::new_v4();
    actor_in_workspace("ada", workspace, "viewer")
        .await
        .unwrap();
    // Denying works for access the person could not have approved.
    let device = Device::start(&app, &["workspace.write"]).await;
    let denied = answer(&app, "ada", workspace, "deny", &device.user_code).await;
    assert_response(&denied, "post", DENY, 204);
    device.assert_waits_with(&app, "access_denied").await;
    device.assert_waits_with(&app, "expired_token").await;
    let actions = laravel::db::query!(
        "SELECT action FROM authorization_ledger_entries WHERE workspace_id = {workspace}"
    )
    .scalar::<String>()
    .await
    .unwrap();
    assert_eq!(actions.as_deref(), Some("device_sign_in.deny"));
    assert!(!recorded().await.contains(&device.user_code));
}

/// Someone who guesses codes must not learn that one of them once existed.
#[laravel::test]
async fn unknown_used_and_expired_codes_get_one_answer(app: Application) {
    let workspace = Uuid::new_v4();
    for person in ["ada", "ben", "eve"] {
        actor_in_workspace(person, workspace, "member")
            .await
            .unwrap();
    }
    let used = Device::start(&app, &["workspace.read"]).await;
    answer(&app, "ada", workspace, "approve", &used.user_code)
        .await
        .assert_status(204);
    let expired = Device::start(&app, &["workspace.read"]).await;
    let hash = {
        use sha2::Digest;
        hex::encode(sha2::Sha256::digest(expired.user_code.replace('-', "")))
    };
    let changed = laravel::db::query!(
        "UPDATE identity_device_grants SET expires_at = now() WHERE user_code_hash = {hash}"
    )
    .update()
    .await
    .unwrap();
    assert_eq!(changed, 1);

    let missing = json!({"message": "Not found.", "code": "not_found"});
    for (person, code) in [
        ("ada", "BCDF-GHJK"),
        ("ben", used.user_code.as_str()),
        ("eve", expired.user_code.as_str()),
    ] {
        let found = look_up(&app, person, code).await;
        assert_response(&found, "post", LOOKUP, 404).assert_exact_json(missing.clone());
        for (name, template) in [("approve", APPROVE), ("deny", DENY)] {
            let refused = answer(&app, person, workspace, name, code).await;
            assert_response(&refused, "post", template, 404).assert_exact_json(missing.clone());
        }
    }

    expired.assert_waits_with(&app, "expired_token").await;
    let unknown = Device {
        device_code: "oc_dev_unknown".into(),
        user_code: String::new(),
    };
    unknown.assert_waits_with(&app, "expired_token").await;
}

#[laravel::test]
async fn only_a_signed_in_person_can_answer(app: Application) {
    let workspace = Uuid::new_v4();
    actor_in_workspace("ada", workspace, "admin").await.unwrap();
    laravel::db::query!(
        "INSERT INTO users (id, name, type, workspace_id) VALUES ('robot', 'Robot', 'agent', {workspace})"
    )
    .insert()
    .await
    .unwrap();
    let issued = acting(
        app.post(format!(
            "/api/v1/workspaces/{workspace}/personal-access-tokens"
        )),
        "ada",
    )
    .header("idempotency-key", "issue-cli")
    .json(json!({
        "name": "CLI", "scopes": ["workspace.read", "workspace.write"], "expires_in_seconds": 3600
    }))
    .await;
    issued.assert_status(201);
    let token = format!("Bearer {}", issued.json()["secret"].as_str().unwrap());

    let device = Device::start(&app, &["workspace.read"]).await;
    let body = json!({"user_code": device.user_code});
    for (name, template) in [("approve", APPROVE), ("deny", DENY)] {
        let path = answer_path(workspace, name);
        // A token of the same person, with and without their browser session.
        for request in [app.post(&path), acting(app.post(&path), "ada")] {
            let refused = request.header("authorization", &token).json(&body).await;
            assert_response(&refused, "post", template, 403);
        }
        let gateway = app
            .post(&path)
            .header("authorization", "Bearer ocai_live_0123456789")
            .json(&body)
            .await;
        assert_response(&gateway, "post", template, 401);
        let agent = acting(app.post(&path), "robot").json(&body).await;
        assert_response(&agent, "post", template, 401);
        let forged = app
            .post(&path)
            .with_session(app::testing::acting_as("ada"))
            .json(&body)
            .await;
        assert_response(&forged, "post", template, 419);
    }
    let by_token = app
        .post("/api/v1/auth/device-sign-ins/lookup")
        .header("authorization", &token)
        .json(&body)
        .await;
    assert_response(&by_token, "post", LOOKUP, 419);
    let mixed = acting(app.post("/api/v1/auth/device-sign-ins/lookup"), "ada")
        .header("authorization", &token)
        .json(&body)
        .await;
    assert_response(&mixed, "post", LOOKUP, 403);
    device
        .assert_waits_with(&app, "authorization_pending")
        .await;
}

#[laravel::test]
async fn a_device_never_exceeds_the_role_of_its_approver(app: Application) {
    let reading = Uuid::new_v4();
    let writing = Uuid::new_v4();
    actor_in_workspace("ada", reading, "viewer").await.unwrap();
    actor_in_workspace("ada", writing, "member").await.unwrap();
    let device = Device::start(&app, &["workspace.read", "workspace.write"]).await;
    let exceeded = answer(&app, "ada", reading, "approve", &device.user_code).await;
    assert_response(&exceeded, "post", APPROVE, 403);
    device
        .assert_waits_with(&app, "authorization_pending")
        .await;

    // The refusal left the code open for a workspace where the role is enough.
    answer(&app, "ada", writing, "approve", &device.user_code)
        .await
        .assert_status(204);
    laravel::db::query!(
        "UPDATE workspace_members SET role = 'viewer' WHERE workspace_id = {writing}"
    )
    .update()
    .await
    .unwrap();
    device.assert_waits_with(&app, "access_denied").await;
    device.assert_waits_with(&app, "expired_token").await;
    assert_eq!(token_count().await, 0);
}

async fn token_count() -> i64 {
    laravel::db::query!("SELECT count(*) FROM identity_tokens")
        .scalar::<i64>()
        .await
        .unwrap()
        .unwrap()
}

/// A new invitation must not complete a sign-in from the old membership.
#[laravel::test]
async fn removing_a_member_refuses_the_devices_they_approved(app: Application) {
    let workspace = Uuid::new_v4();
    actor_in_workspace("ada", workspace, "member")
        .await
        .unwrap();
    actor_in_workspace("ben", workspace, "admin").await.unwrap();
    let device = Device::start(&app, &["workspace.read"]).await;
    answer(&app, "ada", workspace, "approve", &device.user_code)
        .await
        .assert_status(204);
    let member = laravel::db::query!(
        "SELECT id FROM workspace_members WHERE workspace_id = {workspace} AND user_id = 'ada'"
    )
    .scalar::<Uuid>()
    .await
    .unwrap()
    .unwrap();
    acting(
        app.delete(format!("/api/v1/workspaces/{workspace}/members/{member}")),
        "ben",
    )
    .await
    .assert_status(204);
    actor_in_workspace("ada", workspace, "member")
        .await
        .unwrap();
    device.assert_waits_with(&app, "access_denied").await;
    assert_eq!(token_count().await, 0);
}

#[laravel::test]
async fn starting_and_guessing_are_limited(app: Application) {
    let workspace = Uuid::new_v4();
    actor_in_workspace("ada", workspace, "member")
        .await
        .unwrap();
    // Looking up and answering share one budget.
    for attempt in 0..10 {
        let guess = if attempt % 2 == 0 {
            look_up(&app, "ada", "BCDF-GHJK").await
        } else {
            answer(&app, "ada", workspace, "approve", "BCDF-GHJK").await
        };
        guess.assert_status(404);
    }
    let limited = look_up(&app, "ada", "BCDF-GHJK").await;
    assert_response(&limited, "post", LOOKUP, 429);
    let limited = answer(&app, "ada", workspace, "approve", "BCDF-GHJK").await;
    assert_response(&limited, "post", APPROVE, 429);

    for _ in 0..10 {
        Device::start(&app, &["workspace.read"]).await;
    }
    let start = || {
        app.post("/api/v1/auth/device-sign-ins")
            .json(json!({"device_name": "oc", "scopes": ["workspace.read"]}))
    };
    assert_response(&start().await, "post", START, 429);
    let elsewhere = start().with_ip([192, 0, 2, 2]).await;
    assert_response(&elsewhere, "post", START, 201);
}

#[laravel::test]
async fn a_device_must_name_itself_and_ask_for_known_access(app: Application) {
    for (name, scopes, field) in [
        ("", json!(["workspace.read"]), "device_name"),
        ("oc\u{202e}nosj", json!(["workspace.read"]), "device_name"),
        ("oc", json!([]), "scopes"),
        ("oc", json!(["workspace.read", "workspace.read"]), "scopes"),
        ("oc", json!(["computer"]), "scopes"),
    ] {
        let refused = app
            .post("/api/v1/auth/device-sign-ins")
            .json(json!({"device_name": name, "scopes": scopes}))
            .await;
        assert_response(&refused, "post", START, 422);
        assert!(refused.json()["errors"][field].is_array(), "{field}");
    }
}
