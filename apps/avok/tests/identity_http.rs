//! Exercise first-run and browser account flows through the public endpoints.

use laravel::testing::{TestResponse, prelude::*};
use serde_json::json;

#[path = "support/identity.rs"]
mod identity;
#[path = "support/openapi.rs"]
mod openapi;

use openapi::assert_response as conforms;

fn csrf(response: &TestResponse) -> String {
    response.cookie("XSRF-TOKEN").expect("browser XSRF cookie")
}

#[laravel::test]
async fn setup_commits_owner_and_workspace_and_rotates_cookie(app: Application) {
    // All state changes, including anonymous initial setup, require the header.
    let payload = json!({
        "name": "Ada", "email": "ada@example.test",
        "password": "test-password", "password_confirmation": "test-password",
        "workspace_name": "Design Team"
    });
    let cookies = app.get("/api/v1/auth/csrf").await;
    conforms(&cookies, "get", "/auth/csrf", 204);
    app.post("/api/v1/setup")
        .with_cookies_from(&cookies)
        .header("sec-fetch-site", "same-origin")
        .json(&payload)
        .await
        .assert_status(419)
        .assert_json_path("code", "csrf_mismatch");
    let setup = app
        .post("/api/v1/setup")
        .with_cookies_from(&cookies)
        .header("x-xsrf-token", csrf(&cookies))
        .json(&payload)
        .await;
    conforms(&setup, "post", "/setup", 201)
        .assert_json_path("workspace.slug", "design-team")
        .assert_json_path("me.memberships.0.role", "owner");
    assert_ne!(csrf(&setup), csrf(&cookies));

    let workspace_id = setup.json()["workspace"]["id"].as_str().unwrap().to_owned();
    let created_event = laravel::db::query!(
        "SELECT type FROM workspace_events
        WHERE workspace_id = {workspace_id}::text::uuid"
    )
    .scalar::<String>()
    .await
    .unwrap();
    assert_eq!(created_event.as_deref(), Some("workspace.created"));
    app.get(format!("/api/v1/workspaces/{workspace_id}"))
        .with_cookies_from(&setup)
        .await
        .assert_ok()
        .assert_json_path("preset", "personal");
    app.get("/api/v1/setup")
        .await
        .assert_ok()
        .assert_exact_json(json!({"required": false}));
    app.get("/api/v1/workspaces")
        .with_cookies_from(&setup)
        .await
        .assert_ok()
        .assert_json_path("data.0.id", workspace_id);
}

fn database_sessions() -> Application {
    app::testing::configure()
        .with_config(|config, _| {
            config.session.driver = laravel::config::session::Driver::Database;
        })
        .refresh_database()
        .create()
}

#[laravel::test(app = database_sessions)]
async fn login_accepts_php_bcrypt_and_logout_invalidates_that_session(app: Application) {
    // Recorded PHP-compatible bcrypt $2y$ format, using the test fixture's password.
    let hash = "$2y$04$dMtttkFdOa.4he9XlfQEaOOePW9/6pOjiP7dpTHqTmEnFP3rpELh2";
    laravel::db::query!(
        "INSERT INTO users (id, name, type, email, password, created_at)
         VALUES ('php-human', 'PHP User', 'human', 'php@example.test', {hash}, CURRENT_TIMESTAMP)"
    )
    .insert()
    .await
    .unwrap();
    let cookies = app.get("/api/v1/auth/csrf").await;
    let login = app
        .post("/api/v1/auth/login")
        .with_cookies_from(&cookies)
        .header("x-xsrf-token", csrf(&cookies))
        .json(json!({"email": "php@example.test", "password": "test-password", "remember": true}))
        .await;
    conforms(&login, "post", "/auth/login", 200).assert_json_path("user.id", "php-human");
    assert_ne!(csrf(&cookies), csrf(&login));
    assert!(login.cookie("remember_web").is_some());
    let stored = laravel::db::query!(
        "SELECT count(*)::bigint FROM web_sessions WHERE user_id = 'php-human'"
    )
    .scalar::<i64>()
    .await
    .unwrap();
    assert_eq!(stored, Some(1));
    app.get("/api/v1/me")
        .with_cookies_from(&login)
        .await
        .assert_ok()
        .assert_json_path("user.id", "php-human");
    let logout = app
        .post("/api/v1/auth/logout")
        .with_cookies_from(&login)
        .header("x-xsrf-token", csrf(&login))
        .await;
    conforms(&logout, "post", "/auth/logout", 204);
    assert_ne!(csrf(&login), csrf(&logout));
    app.get("/api/v1/me")
        .with_cookies_from(&login)
        .await
        .assert_status(401);
}

/// A request that still carries the cookie from before a sign-out gets a new
/// session. Its old session ID never returns to the store.
#[laravel::test(app = database_sessions)]
async fn signed_out_session_id_is_never_stored_again(app: Application) {
    let hash = "$2y$04$dMtttkFdOa.4he9XlfQEaOOePW9/6pOjiP7dpTHqTmEnFP3rpELh2";
    laravel::db::query!(
        "INSERT INTO users (id, name, type, email, password, created_at)
         VALUES ('human', 'Ada', 'human', 'ada@example.test', {hash}, CURRENT_TIMESTAMP)"
    )
    .insert()
    .await
    .unwrap();
    let cookies = app.get("/api/v1/auth/csrf").await;
    // Without "remember", the session cookie is the only sign-in this test sends.
    let login = app
        .post("/api/v1/auth/login")
        .with_cookies_from(&cookies)
        .header("x-xsrf-token", csrf(&cookies))
        .json(json!({"email": "ada@example.test", "password": "test-password"}))
        .await;
    login.assert_ok();
    let old_id = laravel::db::query!("SELECT id FROM web_sessions WHERE user_id = 'human'")
        .scalar::<String>()
        .await
        .unwrap()
        .expect("the signed-in session");
    // The test client keeps no cookies. Every request below names the login
    // response, and this one proves that its cookie carries the old ID.
    app.get("/api/v1/me")
        .with_cookies_from(&login)
        .await
        .assert_ok()
        .assert_json_path("user.id", "human");
    assert_eq!(stored_sessions(&old_id).await, 1);

    app.post("/api/v1/auth/logout")
        .with_cookies_from(&login)
        .header("x-xsrf-token", csrf(&login))
        .await
        .assert_status(204);
    assert_eq!(stored_sessions(&old_id).await, 0);

    app.get("/api/v1/client-config")
        .with_cookies_from(&login)
        .await
        .assert_ok();
    assert_eq!(stored_sessions(&old_id).await, 0);
    app.get("/api/v1/me")
        .with_cookies_from(&login)
        .await
        .assert_status(401);
}

/// Count the stored sessions with exactly this ID.
async fn stored_sessions(id: &str) -> i64 {
    laravel::db::query!("SELECT count(*)::bigint FROM web_sessions WHERE id = {id}")
        .scalar::<i64>()
        .await
        .unwrap()
        .expect("a count")
}

fn with_mail() -> Application {
    let env = app::testing::environment(vec![
        ("APP_ENV".into(), "testing".into()),
        ("APP_URL".into(), "http://localhost".into()),
        (
            "APP_KEY".into(),
            laravel::crypt::Encrypter::generate_key(laravel::crypt::Cipher::Aes256Cbc),
        ),
        ("QUEUE_CONNECTION".into(), "sync".into()),
        ("SESSION_DRIVER".into(), "memory".into()),
        ("CACHE_STORE".into(), "memory".into()),
        ("BCRYPT_ROUNDS".into(), "4".into()),
        ("AVOK_MAIL_MAILER".into(), "resend".into()),
        ("SPA_BASE_PATH".into(), "/next".into()),
    ]);
    app::app::configure(env)
        .unwrap()
        .refresh_database()
        .create()
}

#[laravel::test(app = with_mail)]
async fn registration_verification_profile_and_delete(app: Application) {
    // The test mailer captures the exact signed link without network delivery.
    let mail = laravel::mail::fake();
    let boot = app.get("/api/v1/client-config").await;
    conforms(&boot, "get", "/client-config", 200).assert_json_path("realtime.driver", "stream");
    let setup = app.get("/api/v1/setup").await;
    conforms(&setup, "get", "/setup", 200).assert_exact_json(json!({"required": true}));
    let cookies = app.get("/api/v1/auth/csrf").await;
    let register = app
        .post("/api/v1/auth/register")
        .with_cookies_from(&cookies)
        .header("x-xsrf-token", csrf(&cookies))
        .json(json!({
            "name": "Ada", "email": "new@example.test",
            "password": "test-password", "password_confirmation": "test-password"
        }))
        .await;
    conforms(&register, "post", "/auth/register", 201).assert_json_path("memberships", json!([]));
    let email = mail.sent::<laravel::mail::Message>().pop().unwrap();
    let link = url::Url::parse(email.text().unwrap()).unwrap();
    let signed = format!("{}?{}", link.path(), link.query().unwrap());
    app.get(&signed)
        .with_cookies_from(&register)
        .await
        .assert_redirect_to("/next/?verified=1");

    let me = app.get("/api/v1/me").with_cookies_from(&register).await;
    conforms(&me, "get", "/me", 200);
    assert!(me.json()["user"]["email_verified_at"].is_string());

    let profile = app
        .patch("/api/v1/me")
        .with_cookies_from(&register)
        .header("x-xsrf-token", csrf(&register))
        .json(json!({"email": "updated@example.test"}))
        .await;
    conforms(&profile, "patch", "/me", 200)
        .assert_json_path("email_verified_at", serde_json::Value::Null);
    app.get(&signed)
        .with_cookies_from(&register)
        .await
        .assert_status(403);
    let verification = app
        .post("/api/v1/auth/email/verification-notification")
        .with_cookies_from(&register)
        .header("x-xsrf-token", csrf(&register))
        .await;
    conforms(
        &verification,
        "post",
        "/auth/email/verification-notification",
        202,
    );
    mail.assert_sent_times::<laravel::mail::Message>(3);

    let confirm = app
        .post("/api/v1/auth/password/confirm")
        .with_cookies_from(&register)
        .header("x-xsrf-token", csrf(&register))
        .json(json!({"password": "test-password"}))
        .await;
    conforms(&confirm, "post", "/auth/password/confirm", 204);
    let password = app.put("/api/v1/me/password").with_cookies_from(&register)
        .header("x-xsrf-token", csrf(&register))
        .json(json!({"current_password": "test-password", "password": "new-password", "password_confirmation": "new-password"})).await;
    conforms(&password, "put", "/me/password", 204);
    let deletion = app
        .delete("/api/v1/me")
        .with_cookies_from(&password)
        .header("x-xsrf-token", csrf(&password))
        .json(json!({"password": "new-password"}))
        .await;
    conforms(&deletion, "delete", "/me", 204);
    let me = app.get("/api/v1/me").with_cookies_from(&password).await;
    conforms(&me, "get", "/me", 401);
}

#[laravel::test(app = with_mail)]
async fn forgot_password_does_not_enumerate_and_reset_consumes_token(app: Application) {
    let hash = laravel::hash::make("old-password").await.unwrap();
    let hash = hash.as_str();
    laravel::db::query!(
        "INSERT INTO users (id, name, type, email, password)
        VALUES ('recover-human', 'Reset human', 'human', 'recover@example.test', {hash})"
    )
    .insert()
    .await
    .unwrap();
    let mail = laravel::mail::fake();
    let cookies = app.get("/api/v1/auth/csrf").await;
    for email in [
        "recover@example.test",
        "missing@example.test",
        "recover@example.test",
    ] {
        let response = app
            .post("/api/v1/auth/password/forgot")
            .with_cookies_from(&cookies)
            .header("x-xsrf-token", csrf(&cookies))
            .json(json!({"email": email}))
            .await;
        conforms(&response, "post", "/auth/password/forgot", 202);
    }
    mail.assert_sent_times::<laravel::mail::Message>(1);
    let email = mail.sent::<laravel::mail::Message>().pop().unwrap();
    let link = url::Url::parse(email.text().unwrap()).unwrap();
    let token = link.path().strip_prefix("/next/reset-password/").unwrap();
    let body = json!({"email": "recover@example.test", "token": token,
        "password": "reset-password", "password_confirmation": "reset-password"});
    for status in [204, 422] {
        let response = app
            .post("/api/v1/auth/password/reset")
            .with_cookies_from(&cookies)
            .header("x-xsrf-token", csrf(&cookies))
            .json(&body)
            .await;
        conforms(&response, "post", "/auth/password/reset", status);
    }
}

#[laravel::test]
async fn workspace_creation_and_keyset_pagination_conceal_other_tenants(app: Application) {
    // An authenticated account uses the named tenant, irrespective of active SPA state.
    let first = uuid::Uuid::now_v7();
    let foreign = uuid::Uuid::new_v4();
    identity::actor_in_workspace("verified-human", first, "member")
        .await
        .unwrap();
    identity::actor_in_workspace("other-human", foreign, "viewer")
        .await
        .unwrap();
    laravel::db::query!(
        "UPDATE users SET email_verified_at = CURRENT_TIMESTAMP
        WHERE id = 'verified-human'"
    )
    .update()
    .await
    .unwrap();
    let session = app
        .get("/api/v1/auth/csrf")
        .with_session(app::testing::acting_as("verified-human"))
        .await;
    let created = app
        .post("/api/v1/workspaces")
        .with_cookies_from(&session)
        .header("x-xsrf-token", csrf(&session))
        .json(json!({"name": "New Team", "color": "cyan"}))
        .await;
    conforms(&created, "post", "/workspaces", 201).assert_json_path("slug", "new-team");
    let id = created.json()["id"].as_str().unwrap().to_owned();
    // Laravel workspace IDs sort by creation time. The SPA uses the first
    // membership for the landing page even after a user creates a second workspace.
    assert_eq!(uuid::Uuid::parse_str(&id).unwrap().get_version_num(), 7);
    let me = app.get("/api/v1/me").with_cookies_from(&session).await;
    conforms(&me, "get", "/me", 200)
        .assert_json_path("memberships.0.workspace.id", first.to_string())
        .assert_json_path("memberships.1.workspace.id", id.as_str());
    let details = app
        .get(format!("/api/v1/workspaces/{id}"))
        .with_cookies_from(&session)
        .await;
    conforms(&details, "get", "/workspaces/{workspace}", 200)
        .assert_json_path("owner_id", "verified-human");
    let denied = app
        .get(format!("/api/v1/workspaces/{foreign}"))
        .with_cookies_from(&session)
        .await;
    conforms(&denied, "get", "/workspaces/{workspace}", 404).assert_json_path("code", "not_found");

    let first = app
        .get("/api/v1/workspaces?limit=1")
        .with_cookies_from(&session)
        .await;
    conforms(&first, "get", "/workspaces", 200).assert_json_path("meta.has_more", true);
    let cursor = first.json()["meta"]["next_cursor"]
        .as_str()
        .unwrap()
        .to_owned();
    let second = app
        .get(format!("/api/v1/workspaces?limit=1&cursor={cursor}"))
        .with_cookies_from(&session)
        .await;
    conforms(&second, "get", "/workspaces", 200).assert_json_path("meta.has_more", false);
    let prev = second.json()["meta"]["prev_cursor"]
        .as_str()
        .unwrap()
        .to_owned();
    let back = app
        .get(format!("/api/v1/workspaces?limit=1&cursor={prev}"))
        .with_cookies_from(&session)
        .await;
    conforms(&back, "get", "/workspaces", 200).assert_exact_json(first.json());
}

#[laravel::test]
async fn invitation_registers_one_guest_in_only_its_workspace(app: Application) {
    let workspace = uuid::Uuid::new_v4();
    identity::actor_in_workspace("inviter", workspace, "admin")
        .await
        .unwrap();
    let id = uuid::Uuid::new_v4();
    laravel::db::query!("INSERT INTO workspace_invitations
        (id, workspace_id, email, inviter_id, token, created_at)
        VALUES ({id}, {workspace}, 'invitee@example.test', 'inviter', 'invite-test', CURRENT_TIMESTAMP)")
        .insert().await.unwrap();
    let invitation = app.get("/api/v1/invitations/invite-test").await;
    conforms(&invitation, "get", "/invitations/{token}", 200)
        .assert_json_path("workspace.id", workspace.to_string());
    let path = "/api/v1/invitations/invite-test/accept";
    let response = app.post(path).with_cookies_from(&invitation)
        .header("x-xsrf-token", csrf(&invitation))
        .json(json!({"name": "Invited", "password": "invite-password", "password_confirmation": "invite-password"})).await;
    conforms(&response, "post", "/invitations/{token}/accept", 200)
        .assert_json_path("me.memberships.0.role", "member");
    assert!(response.json()["me"]["user"]["email_verified_at"].is_string());
    let repeated = app
        .post(path)
        .with_cookies_from(&response)
        .header("x-xsrf-token", csrf(&response))
        .await;
    conforms(&repeated, "post", "/invitations/{token}/accept", 404);
}

#[laravel::test]
async fn api_separates_signed_in_spa_traffic_from_the_guest_ip_budget(app: Application) {
    // Browser fan-out shares one authenticated budget across v1 routes. It
    // must not consume the more restrictive quota used for anonymous traffic.
    let workspace = uuid::Uuid::new_v4();
    identity::actor_in_workspace("browser-owner", workspace, "admin")
        .await
        .unwrap();
    let path = "/api/v1/client-config";
    let guest = app.get(path).await;
    guest.assert_ok();
    assert_eq!(guest.header("x-ratelimit-limit"), Some("60"));

    let signed_in = app
        .get("/api/v1/me")
        .with_session(app::testing::acting_as("browser-owner"))
        .await;
    signed_in.assert_ok();
    assert_eq!(signed_in.header("x-ratelimit-limit"), Some("600"));
    assert_eq!(signed_in.header("x-ratelimit-remaining"), Some("599"));

    let guest_again = app.get(path).await;
    guest_again.assert_ok();
    assert_eq!(guest_again.header("x-ratelimit-remaining"), Some("58"));
}

#[laravel::test]
async fn bad_login_is_throttled_and_completed_setup_stays_closed(app: Application) {
    // Invalid credentials use the same code for a missing account, and the
    // sixth attempt across one identity and client gets a retry interval.
    let cookies = app.get("/api/v1/auth/csrf").await;
    for status in [422, 422, 422, 422, 422, 429] {
        let response = app
            .post("/api/v1/auth/login")
            .with_cookies_from(&cookies)
            .header("x-xsrf-token", csrf(&cookies))
            .json(json!({"email": "locked@example.test", "password": "wrong"}))
            .await;
        let code = if status == 429 {
            "rate_limited"
        } else {
            "invalid_credentials"
        };
        conforms(&response, "post", "/auth/login", status).assert_json_path("code", code);
    }

    identity::actor_in_workspace("already-present", uuid::Uuid::new_v4(), "admin")
        .await
        .unwrap();
    for (path, code) in [
        ("/setup", "setup_complete"),
        ("/auth/register", "registration_closed"),
    ] {
        let response = app
            .post(format!("/api/v1{path}"))
            .with_cookies_from(&cookies)
            .header("x-xsrf-token", csrf(&cookies))
            .json(json!({}))
            .await;
        conforms(&response, "post", path, 403).assert_json_path("code", code);
    }
}

#[laravel::test]
async fn invitation_never_switches_a_signed_in_account_or_replaces_membership_role(
    app: Application,
) {
    let workspace = uuid::Uuid::new_v4();
    identity::actor_in_workspace("already-member", workspace, "admin")
        .await
        .unwrap();
    let another = uuid::Uuid::new_v4();
    identity::actor_in_workspace("different-member", another, "viewer")
        .await
        .unwrap();
    let id = uuid::Uuid::new_v4();
    let expired = uuid::Uuid::new_v4();
    laravel::db::query!(
        "UPDATE users SET email = CASE id WHEN 'already-member' THEN 'already@example.test'
        ELSE 'different@example.test' END WHERE id IN ('already-member', 'different-member')"
    )
    .update()
    .await
    .unwrap();
    laravel::db::query!("INSERT INTO workspace_invitations
        (id, workspace_id, email, inviter_id, token, created_at) VALUES
        ({id}, {workspace}, 'already@example.test', 'already-member', 'member-invite', CURRENT_TIMESTAMP),
        ({expired}, {workspace}, 'already@example.test', 'already-member', 'expired-invite', CURRENT_TIMESTAMP - INTERVAL '8 days')")
        .insert().await.unwrap();

    let expired = app.get("/api/v1/invitations/expired-invite").await;
    conforms(&expired, "get", "/invitations/{token}", 404);
    let path = "/api/v1/invitations/member-invite/accept";
    let guest = app.get("/api/v1/auth/csrf").await;
    let response = app.post(path).with_cookies_from(&guest)
        .header("x-xsrf-token", csrf(&guest))
        .json(json!({"name": "Duplicate", "password": "valid-password", "password_confirmation": "valid-password"})).await;
    conforms(&response, "post", "/invitations/{token}/accept", 409);

    let wrong = app
        .get("/api/v1/auth/csrf")
        .with_session(app::testing::acting_as("different-member"))
        .await;
    let response = app
        .post(path)
        .with_cookies_from(&wrong)
        .header("x-xsrf-token", csrf(&wrong))
        .await;
    conforms(&response, "post", "/invitations/{token}/accept", 403);
    let member = app
        .get("/api/v1/auth/csrf")
        .with_session(app::testing::acting_as("already-member"))
        .await;
    let response = app
        .post(path)
        .with_cookies_from(&member)
        .header("x-xsrf-token", csrf(&member))
        .await;
    conforms(&response, "post", "/invitations/{token}/accept", 200)
        .assert_json_path("me.memberships.0.role", "admin");
}

/// Without mail, the server's operator can finish one account's setup. Every
/// workspace of that account records it, and nobody else is verified.
#[laravel::test]
async fn an_operator_verifies_one_named_account(app: Application) {
    let (first, second) = (uuid::Uuid::new_v4(), uuid::Uuid::new_v4());
    for workspace in [first, second] {
        identity::actor_in_workspace("unmailed-owner", workspace, "admin")
            .await
            .unwrap();
    }
    identity::actor_in_workspace("unmailed-colleague", first, "member")
        .await
        .unwrap();
    laravel::db::query!("UPDATE users SET email = id || '@example.test'")
        .update()
        .await
        .unwrap();
    let verified = async || {
        laravel::db::query!(
            "SELECT coalesce(string_agg(id, ','), '') FROM users WHERE email_verified_at IS NOT NULL"
        )
        .scalar::<String>()
        .await
        .unwrap()
        .unwrap()
    };

    app.command("accounts:verify-email nobody@example.test")
        .await
        .assert_failed();
    assert_eq!(verified().await, "");
    // The second run changes nothing and records nothing.
    for _ in 0..2 {
        app.command("accounts:verify-email Unmailed-Owner@example.test")
            .await
            .assert_successful();
        assert_eq!(verified().await, "unmailed-owner");
        let recorded = laravel::db::query!(
            "SELECT count(DISTINCT workspace_id) * 10 + count(*) FROM authorization_ledger_entries
             WHERE action = 'account.verify_email' AND actor_type = 'system'
                AND resource_id = 'unmailed-owner'"
        )
        .scalar::<i64>()
        .await
        .unwrap();
        assert_eq!(recorded, Some(22));
    }
}
