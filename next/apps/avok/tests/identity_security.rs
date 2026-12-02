//! Scope and credential persistence checks for the identity services.

use app::http::auth::{
    AuthorizationLedger, AuthorizedWorkspace, Principal,
    tokens::{IssuedToken, Tokens},
};
use app::models::{workspace_scope::WorkspaceScope, workspaces};
use laravel::{http::Json, testing::prelude::*};
use opencompany_authz::{
    Effect,
    ledger::{EntryKind, LedgerEntry, stored_entry_hash},
};
use serde_json::{Value, json};
use uuid::Uuid;

#[path = "support/identity.rs"]
mod identity;

#[laravel::test]
async fn scoped_participants_resolve_members_and_resident_agents_only(_app: Application) {
    // Humans own memberships and agents own a workspace column. Both lookups
    // must eliminate foreign participants even with a known ID.
    let workspace = Uuid::new_v4();
    let foreign = Uuid::new_v4();
    identity::actor_in_workspace("real-member", workspace, "admin")
        .await
        .unwrap();
    identity::actor_in_workspace("foreign-human", foreign, "admin")
        .await
        .unwrap();
    laravel::db::query!(
        "INSERT INTO users (id, name, type, workspace_id) VALUES
        ('resident-agent', 'Resident', 'agent', {workspace}),
        ('foreign-agent', 'Foreign', 'agent', {foreign})"
    )
    .insert()
    .await
    .unwrap();

    let scope = WorkspaceScope::new(workspace);
    for id in ["foreign-agent", "foreign-human"] {
        assert!(workspaces::participant(&scope, id).await.unwrap().is_none());
    }
    let ids = workspaces::list_participants(&scope)
        .await
        .unwrap()
        .into_iter()
        .map(|person| person.id)
        .collect::<std::collections::BTreeSet<_>>();
    assert_eq!(ids, ["real-member".into(), "resident-agent".into()].into());
}

#[laravel::test]
async fn ledger_keeps_independent_workspace_sequences_and_hashes(_app: Application) {
    let a = Uuid::new_v4();
    let b = Uuid::new_v4();
    identity::actor_in_workspace("ledger-actor", a, "viewer")
        .await
        .unwrap();
    identity::actor_in_workspace("ledger-actor", b, "viewer")
        .await
        .unwrap();

    let mut entry = LedgerEntry {
        workspace_id: a.to_string(),
        sequence: 0,
        kind: EntryKind::Decision,
        action: "workspace.write".into(),
        effect: Effect::Deny,
        reason_code: "role_read_only".into(),
        reason: None,
        actor_type: "human".into(),
        actor_id: Some("ledger-actor".into()),
        on_behalf_of_id: None,
        resource_type: None,
        resource_id: None,
        policy_version: opencompany_authz::VERSION.into(),
        policy_hash: opencompany_authz::policy_hash().unwrap(),
        correlation_id: None,
        run_id: None,
        details: json!({"authorization": "test-internal-value", "count": 1}),
        trace: None,
        occurred_at: "2026-12-02T00:00:00Z".into(),
    };
    let scope = WorkspaceScope::new(a);
    let first = AuthorizationLedger::record(&scope, entry.clone())
        .await
        .unwrap();
    let second = AuthorizationLedger::record(&scope, entry.clone())
        .await
        .unwrap();
    assert!(
        AuthorizationLedger::record(&WorkspaceScope::new(b), entry.clone())
            .await
            .is_err()
    );
    entry.workspace_id = b.to_string();
    AuthorizationLedger::record(&WorkspaceScope::new(b), entry.clone())
        .await
        .unwrap();

    let rows = laravel::db::query!(
        "SELECT workspace_id, sequence, prev_hash, entry_hash, details::text AS details
        FROM authorization_ledger_entries ORDER BY workspace_id, sequence"
    )
    .select()
    .await
    .unwrap();
    assert_eq!(rows.len(), 3);
    for row in rows {
        let workspace: Uuid = row.try_get("workspace_id").unwrap();
        let sequence: i64 = row.try_get("sequence").unwrap();
        let prev: Option<String> = row.try_get("prev_hash").unwrap();
        let hash: String = row.try_get("entry_hash").unwrap();
        entry.workspace_id = workspace.to_string();
        entry.sequence = u64::try_from(sequence).unwrap();
        entry.details = serde_json::from_str(&row.try_get::<String>("details").unwrap()).unwrap();
        assert_eq!(entry.details["authorization"], "[redacted]");
        assert_eq!(stored_entry_hash(&entry, prev.as_deref()).unwrap(), hash);
        if sequence == 1 {
            assert_eq!(prev, None);
        }
        if sequence == 2 {
            assert_eq!(workspace, a);
            assert_eq!(prev, Some(first.clone()));
            assert_eq!(hash, second);
        }
    }
}

#[derive(Default)]
struct OpeningCredential {
    saved: std::sync::Mutex<Option<Principal>>,
}

fn token_routes() -> Application {
    app::testing::configure()
        .with_services(|services| {
            services.instance(OpeningCredential::default());
        })
        .with_routing(|routing, _| {
            routing.api(|router| {
                router
                    .middleware((
                        laravel::cookie::EncryptCookies::default(),
                        laravel::session::StartSession,
                    ))
                    .group(|router| {
                        router.get("/v1/token-fixture/{workspace}/issue", issue);
                        router.get("/v1/token-fixture/{workspace}/host", host_probe);
                        router.post("/v1/token-fixture/{workspace}/host/rotate", rotate);
                        router.get("/v1/token-fixture/{workspace}/approve/{code}", approve);
                        router.get("/v1/token-fixture/{workspace}/deny/{code}", deny_device);
                        router.get("/v1/token-fixture/opening", remember_opening);
                        router.get("/v1/token-fixture/revalidate", revalidate_opening);
                        router.post("/v1/token-fixture/{workspace}/write", write);
                        router.get("/v1/token-fixture/{workspace}/revoke/{id}", revoke);
                    });
            });
        })
        .refresh_database()
        .create()
}

async fn issue(
    workspace: AuthorizedWorkspace,
    principal: Principal,
) -> laravel::Result<Json<Value>> {
    let IssuedToken { metadata, secret } = Tokens::issue_personal(
        &principal,
        &workspace,
        "fixture",
        &["workspace.read".into()],
        3600,
    )
    .await?;
    let list = Tokens::list_personal(&principal, &workspace).await?;
    if list.len() != 1 || list[0].id != metadata.id {
        return Err(laravel::Error::msg(
            "No token was found in the actor's workspace.",
        ));
    }
    Ok(Json(json!({"id": metadata.id, "secret": secret})))
}

async fn write(_workspace: AuthorizedWorkspace) {}

async fn revoke(
    workspace: AuthorizedWorkspace,
    principal: Principal,
    laravel::routing::Params(params): laravel::routing::Params<
        std::collections::BTreeMap<String, String>,
    >,
) -> laravel::Result<()> {
    let id = params
        .get("id")
        .and_then(|id| Uuid::parse_str(id).ok())
        .ok_or_else(|| laravel::abort(404))?;
    if !Tokens::revoke_personal(&principal, &workspace, id).await? {
        return Err(laravel::abort(404));
    }
    Ok(())
}

#[laravel::test(app = token_routes)]
async fn personal_token_cannot_widen_roles_or_workspaces_and_can_be_revoked(app: Application) {
    let first = Uuid::new_v4();
    let second = Uuid::new_v4();
    let user = "token-human";
    identity::actor_in_workspace(user, first, "member")
        .await
        .unwrap();
    identity::actor_in_workspace(user, second, "admin")
        .await
        .unwrap();

    let issue = app
        .get(format!("/api/v1/token-fixture/{first}/issue"))
        .with_session(app::testing::acting_as(user))
        .await;
    issue.assert_ok();
    let issued = issue.json();
    let secret = issued["secret"].as_str().unwrap();
    let id = issued["id"].as_str().unwrap();
    let bearer = format!("Bearer {secret}");
    let row =
        laravel::db::query!("SELECT secret_hash FROM identity_tokens WHERE id = {id}::text::uuid")
            .select_one()
            .await
            .unwrap()
            .unwrap();
    let hash: String = row.try_get("secret_hash").unwrap();
    assert!(!hash.contains(secret));
    assert_eq!(hash.len(), 64);

    let show = |workspace: Uuid| format!("/api/v1/workspaces/{workspace}");
    app.get(show(first))
        .header("authorization", &bearer)
        .await
        .assert_ok();
    app.get(show(second))
        .header("authorization", &bearer)
        .await
        .assert_status(404);
    app.post(format!("/api/v1/token-fixture/{first}/write"))
        .header("authorization", &bearer)
        .await
        .assert_status(403);
    app.get(format!("/api/v1/token-fixture/{second}/revoke/{id}"))
        .with_session(app::testing::acting_as(user))
        .await
        .assert_status(404);
    app.get(format!("/api/v1/token-fixture/{first}/revoke/{id}"))
        .with_session(app::testing::acting_as(user))
        .await
        .assert_ok();
    app.get(show(first))
        .header("authorization", &bearer)
        .await
        .assert_status(401);
}

async fn remember_opening(
    credential: laravel::container::Inject<OpeningCredential>,
    principal: Principal,
) -> laravel::Result<()> {
    *credential.saved.lock().unwrap() = Some(principal);
    Ok(())
}

async fn revalidate_opening(
    credential: laravel::container::Inject<OpeningCredential>,
) -> laravel::Result<()> {
    let principal = credential
        .saved
        .lock()
        .unwrap()
        .clone()
        .ok_or_else(|| laravel::abort(401))?;
    let refreshed = principal.refresh_credential().await?;
    assert_eq!(
        principal.credential_binding(),
        refreshed.credential_binding()
    );
    Ok(())
}

#[laravel::test(app = token_routes)]
async fn stream_refresh_requires_the_exact_opening_session_after_logout(app: Application) {
    let workspace = Uuid::new_v4();
    identity::actor_in_workspace("stream-human", workspace, "viewer")
        .await
        .unwrap();
    let session = app
        .get("/api/v1/auth/csrf")
        .with_session(app::testing::acting_as("stream-human"))
        .await;
    app.get("/api/v1/token-fixture/opening")
        .with_cookies_from(&session)
        .await
        .assert_ok();
    app.get("/api/v1/token-fixture/revalidate")
        .await
        .assert_ok();
    let token = session.cookie("XSRF-TOKEN").unwrap();
    app.post("/api/v1/auth/logout")
        .with_cookies_from(&session)
        .header("x-xsrf-token", token)
        .await
        .assert_status(204);
    let alternative = app
        .get("/api/v1/auth/csrf")
        .with_session(app::testing::acting_as("stream-human"))
        .await;
    app.get("/api/v1/token-fixture/revalidate")
        .with_cookies_from(&alternative)
        .await
        .assert_status(401);
}

async fn host_probe(
    laravel::routing::Params(workspace): laravel::routing::Params<Uuid>,
    principal: Principal,
) -> laravel::Result<String> {
    principal.require_workspace(workspace)?;
    principal.require_scope("computer")?;
    Ok(principal.id().to_owned())
}

async fn rotate(
    laravel::routing::Params(workspace): laravel::routing::Params<Uuid>,
    principal: Principal,
) -> laravel::Result<Json<Value>> {
    principal.require_workspace(workspace)?;
    let issued = Tokens::rotate_host(&principal, "rotated", 3600).await?;
    Ok(Json(json!({"secret": issued.secret})))
}

#[laravel::test(app = token_routes)]
async fn host_rotation_and_revocation_invalidate_only_that_host(app: Application) {
    use app::http::auth::tokens::ApprovedHost;

    let workspace = Uuid::new_v4();
    let foreign = Uuid::new_v4();
    let host = Uuid::new_v4();
    identity::actor_in_workspace("host-approver", workspace, "admin")
        .await
        .unwrap();
    let approval = ApprovedHost::from_approval(workspace, host, vec!["computer".into()]).unwrap();
    let credential = Tokens::issue_host(&approval, "fixture", 3600)
        .await
        .unwrap();
    let old = format!("Bearer {}", credential.secret);
    let probe = format!("/api/v1/token-fixture/{workspace}/host");
    app.get(format!("/api/v1/token-fixture/{foreign}/host"))
        .header("authorization", &old)
        .await
        .assert_status(404);
    app.get(&probe)
        .header("authorization", &old)
        .await
        .assert_ok()
        .assert_see(&host.to_string());
    let rotation = app
        .post(format!("{probe}/rotate"))
        .header("authorization", &old)
        .await;
    rotation.assert_ok();
    let rotated = format!("Bearer {}", rotation.json()["secret"].as_str().unwrap());
    app.get(&probe)
        .header("authorization", &old)
        .await
        .assert_status(401);
    app.get(&probe)
        .header("authorization", &rotated)
        .await
        .assert_ok();
    assert_eq!(Tokens::revoke_host(&approval).await.unwrap(), 1);
    app.get(&probe)
        .header("authorization", &rotated)
        .await
        .assert_status(401);
}

async fn approve(
    laravel::routing::Params((workspace, code)): laravel::routing::Params<(Uuid, String)>,
    principal: Principal,
) -> laravel::Result<()> {
    if !app::http::auth::device::DeviceAuthorization::approve(&principal, workspace, &code).await? {
        return Err(laravel::abort(404));
    }
    Ok(())
}

async fn deny_device(
    laravel::routing::Params((workspace, code)): laravel::routing::Params<(Uuid, String)>,
    principal: Principal,
) -> laravel::Result<()> {
    if !app::http::auth::device::DeviceAuthorization::deny(&principal, workspace, &code).await? {
        return Err(laravel::abort(404));
    }
    Ok(())
}

#[laravel::test(app = token_routes)]
async fn device_grant_has_a_poll_budget_and_exchanges_once(app: Application) {
    use app::http::auth::device::{DeviceAuthorization, DevicePoll};

    let workspace = Uuid::new_v4();
    let foreign = Uuid::new_v4();
    identity::actor_in_workspace("cli-approver", workspace, "viewer")
        .await
        .unwrap();
    identity::actor_in_workspace("cli-approver", foreign, "viewer")
        .await
        .unwrap();
    let grant = DeviceAuthorization::begin(workspace, &["workspace.read".into()])
        .await
        .unwrap();
    assert!(matches!(
        DeviceAuthorization::poll(&grant.device_code).await.unwrap(),
        DevicePoll::SlowDown
    ));
    let approve = |tenant| format!("/api/v1/token-fixture/{tenant}/approve/{}", grant.user_code);
    app.get(approve(foreign))
        .with_session(app::testing::acting_as("cli-approver"))
        .await
        .assert_status(404);
    app.get(approve(workspace))
        .with_session(app::testing::acting_as("cli-approver"))
        .await
        .assert_ok();
    laravel::db::query!(
        "UPDATE identity_device_grants SET next_poll_at = now() - INTERVAL '1 second'"
    )
    .update()
    .await
    .unwrap();
    let DevicePoll::Issued(issued) = DeviceAuthorization::poll(&grant.device_code).await.unwrap()
    else {
        panic!("approved device grant did not issue token")
    };
    app.get(format!("/api/v1/workspaces/{workspace}"))
        .header("authorization", format!("Bearer {}", issued.secret))
        .await
        .assert_ok();
    assert!(matches!(
        DeviceAuthorization::poll(&grant.device_code).await.unwrap(),
        DevicePoll::Expired
    ));
    let rejected = DeviceAuthorization::begin(workspace, &["workspace.read".into()])
        .await
        .unwrap();
    let path = format!(
        "/api/v1/token-fixture/{workspace}/deny/{}",
        rejected.user_code
    );
    app.get(path)
        .with_session(app::testing::acting_as("cli-approver"))
        .await
        .assert_ok();
    assert!(matches!(
        DeviceAuthorization::poll(&rejected.device_code)
            .await
            .unwrap(),
        DevicePoll::Denied
    ));
}
