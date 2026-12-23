//! Account contract coverage for an event-backed inbox and workspace search.

use app::{
    domains::{
        account::{Notice, NoticeKind, publish},
        events::{Actor, ActorType, EventLog},
    },
    models::workspace_scope::WorkspaceScope,
};
use laravel::{
    foundation::Application,
    testing::{MakesHttpRequests, TestRequest},
};
use serde_json::json;
use uuid::Uuid;

#[path = "support/identity.rs"]
mod identity;
#[path = "support/openapi.rs"]
mod openapi;

use identity::actor_in_workspace;
use openapi::assert_response;

const INBOX: &str = "/workspaces/{workspace}/notifications";
const ITEM: &str = "/workspaces/{workspace}/notifications/{notification}";
const COUNT: &str = "/workspaces/{workspace}/notifications/unread-count";
const MARK: &str = "/workspaces/{workspace}/notifications/mark-all-read";
const SEARCH: &str = "/workspaces/{workspace}/search";

fn acting(request: TestRequest, id: &str) -> TestRequest {
    request
        .with_session(app::testing::acting_as(id))
        .with_session(json!({"_token": "account-test-xsrf"}))
        .header("x-xsrf-token", "account-test-xsrf")
}

async fn notify(scope: &WorkspaceScope, recipient: &str) -> laravel::Result<String> {
    publish(
        scope,
        &EventLog::default(),
        Notice {
            recipient,
            actor: Actor {
                kind: ActorType::System,
                id: None,
            },
            kind: NoticeKind::Mention,
            title: "Mention",
            message: "You were mentioned.",
            action_url: None,
        },
    )
    .await
}

#[laravel::test]
async fn inbox_keeps_events_and_read_state_private(app: Application) {
    let workspace = Uuid::new_v4();
    let foreign = Uuid::new_v4();
    for (actor, role) in [("ada", "viewer"), ("ben", "member")] {
        actor_in_workspace(actor, workspace, role).await.unwrap();
    }
    actor_in_workspace("ada", foreign, "member").await.unwrap();
    let scope = WorkspaceScope::new(workspace);
    let own = notify(&scope, "ada").await.unwrap();
    let old = "historic-notification";
    // Existing PHP rows with missing time are still readable. An imported
    // actor who is outside this workspace is concealed from the recipient.
    actor_in_workspace("former-member", foreign, "member")
        .await
        .unwrap();
    laravel::db::query!(
        "INSERT INTO public.notifications (id, workspace_id, user_id, type, title, message, actor_id)
         VALUES ({old}, {workspace}, 'ada', 'mention', 'Imported', 'Historic', 'former-member')"
    )
    .insert()
    .await
    .unwrap();
    let other = notify(&scope, "ben").await.unwrap();
    let elsewhere = notify(&WorkspaceScope::new(foreign), "ada").await.unwrap();

    let path = format!("/api/v1/workspaces/{workspace}/notifications");
    assert_response(&app.get(&path).await, "get", INBOX, 401);
    let query = format!("{path}?limit=1&unread_only=true");
    let first = acting(app.get(&query), "ada").await;
    assert_response(&first, "get", INBOX, 200);
    assert_eq!(first.json()["data"][0]["id"], own);
    let next = first.json()["meta"]["next_cursor"]
        .as_str()
        .unwrap()
        .to_owned();
    let last = acting(app.get(format!("{query}&cursor={next}")), "ada").await;
    assert_response(&last, "get", INBOX, 200);
    assert_eq!(last.json()["data"][0]["id"], old);
    assert_eq!(last.json()["data"][0]["actor"], json!(null));
    let previous = last.json()["meta"]["prev_cursor"]
        .as_str()
        .unwrap()
        .to_owned();
    let back = acting(app.get(format!("{query}&cursor={previous}")), "ada").await;
    assert_eq!(back.json(), first.json());

    let invalid = acting(app.get(format!("{path}?cursor=invalid")), "ada").await;
    assert_response(&invalid, "get", INBOX, 422);
    let count = format!("{path}/unread-count");
    let total = acting(app.get(&count), "ada").await;
    assert_response(&total, "get", COUNT, 200);
    assert_eq!(total.json()["count"], 2);

    for id in [other, elsewhere] {
        let concealed = acting(app.patch(format!("{path}/{id}")), "ada")
            .json(json!({"is_read": true}))
            .await;
        assert_response(&concealed, "patch", ITEM, 404).assert_json_path("code", "not_found");
    }
    let item = format!("{path}/{own}");
    let invalid = acting(app.patch(&item), "ada")
        .json(json!({"is_read": "1"}))
        .await;
    assert_response(&invalid, "patch", ITEM, 422);
    let changed = acting(app.patch(&item), "ada")
        .json(json!({"is_read": true}))
        .await;
    assert_response(&changed, "patch", ITEM, 200);
    assert_eq!(changed.json()["is_read"], true);
    // Mirror the browser's read, unread, then bulk-read sequence as a viewer.
    let restored = acting(app.patch(&item), "ada")
        .json(json!({"is_read": false}))
        .await;
    assert_response(&restored, "patch", ITEM, 200);
    assert_eq!(restored.json()["is_read"], false);

    let mark = format!("{path}/mark-all-read");
    let denied = acting(
        app.post(format!(
            "/api/v1/workspaces/{foreign}/notifications/mark-all-read"
        )),
        "ben",
    )
    .await;
    assert_response(&denied, "post", MARK, 404).assert_json_path("code", "not_found");
    assert_response(&acting(app.post(&mark), "ada").await, "post", MARK, 204);
    let token = acting(
        app.post(format!(
            "/api/v1/workspaces/{workspace}/personal-access-tokens"
        )),
        "ada",
    )
    .await;
    assert_response(
        &token,
        "post",
        "/workspaces/{workspace}/personal-access-tokens",
        403,
    )
    .assert_json_path("code", "role_read_only");
    assert_eq!(acting(app.get(&count), "ada").await.json()["count"], 0);
    assert_eq!(acting(app.get(&count), "ben").await.json()["count"], 1);
    assert_eq!(
        acting(
            app.get(format!(
                "/api/v1/workspaces/{foreign}/notifications/unread-count"
            )),
            "ada"
        )
        .await
        .json()["count"],
        1
    );

    // Every projected notification writes the recipient-addressed event used
    // by the SPA stream. Read-state updates are HTTP-only in the SPA contract.
    let matched = laravel::db::query!(
        "SELECT count(*) FROM public.workspace_events
         WHERE workspace_id = {workspace} AND type = 'notification.created' AND subject = {own}"
    )
    .scalar::<i64>()
    .await
    .unwrap();
    assert_eq!(matched, Some(1));
}

#[laravel::test]
async fn search_filters_literal_queries_and_visibility_before_pagination(app: Application) {
    let workspace = Uuid::new_v4();
    let foreign = Uuid::new_v4();
    actor_in_workspace("ada", workspace, "member")
        .await
        .unwrap();
    actor_in_workspace("ben", workspace, "member")
        .await
        .unwrap();
    actor_in_workspace("foreign", foreign, "member")
        .await
        .unwrap();
    for (id, title) in [
        ("doc-1", "Port % first"),
        ("doc-3", "Port % last"),
        ("doc-4", "Port unrelated"),
    ] {
        laravel::db::query!(
            "INSERT INTO public.documents (id, workspace_id, title, author_id, content)
             VALUES ({id}, {workspace}, {title}, 'ada', '')"
        )
        .insert()
        .await
        .unwrap();
    }
    laravel::db::query!(
        "INSERT INTO public.documents (id, workspace_id, title, author_id, content)
         VALUES ('doc-2', {workspace}, 'Port % hidden', 'ben', ''),
                ('doc-foreign', {foreign}, 'Port % foreign', 'foreign', '')"
    )
    .insert()
    .await
    .unwrap();
    laravel::db::query!(
        "INSERT INTO public.document_permissions (id, document_id, user_id, role)
         VALUES ('doc-2-share', 'doc-2', 'ben', 'viewer')"
    )
    .insert()
    .await
    .unwrap();
    laravel::db::query!(
        "INSERT INTO public.channels (id, workspace_id, name, type, creator_id)
         VALUES ('hidden-channel', {workspace}, 'Port % private', 'private', 'ben')"
    )
    .insert()
    .await
    .unwrap();
    let path = format!("/api/v1/workspaces/{workspace}/search");
    let query = format!("{path}?type=documents&limit=1&q=%25");
    assert_response(&app.get(&query).await, "get", SEARCH, 401);
    let invalid = acting(app.get(format!("{path}?type=unknown")), "ada").await;
    assert_response(&invalid, "get", SEARCH, 422);
    assert!(invalid.json()["errors"]["type"].is_array());
    assert!(invalid.json()["errors"]["q"].is_array());
    let first = acting(app.get(&query), "ada").await;
    assert_response(&first, "get", SEARCH, 200);
    assert_eq!(first.json()["data"][0]["id"], "doc-1");
    let next = first.json()["meta"]["next_cursor"]
        .as_str()
        .unwrap()
        .to_owned();
    let last = acting(app.get(format!("{query}&cursor={next}")), "ada").await;
    assert_eq!(last.json()["data"][0]["id"], "doc-3");
    assert_eq!(last.json()["meta"]["has_more"], false);
    let previous = last.json()["meta"]["prev_cursor"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!(
        acting(app.get(format!("{query}&cursor={previous}")), "ada")
            .await
            .json(),
        first.json(),
    );
    let hidden = acting(app.get(format!("{path}?q=port&type=channels")), "ada").await;
    assert_eq!(hidden.json()["data"], json!([]));
    let foreign = acting(
        app.get(format!(
            "/api/v1/workspaces/{foreign}/search?q=port&type=documents"
        )),
        "ada",
    )
    .await;
    assert_response(&foreign, "get", SEARCH, 404);
}

/// Search and activity read the current membership, not the one at post time.
#[laravel::test]
async fn leaving_a_channel_hides_its_content_from_search_and_activity(app: Application) {
    let workspace = Uuid::new_v4();
    for actor in ["ada", "ben"] {
        actor_in_workspace(actor, workspace, "member")
            .await
            .unwrap();
    }
    let base = format!("/api/v1/workspaces/{workspace}");
    let channel = acting(app.post(format!("{base}/channels")), "ada")
        .json(json!({"name": "Harbour plan", "type": "private", "member_ids": ["ben"]}))
        .await;
    channel.assert_status(201);
    let channel = channel.json()["id"].as_str().unwrap().to_owned();
    acting(
        app.post(format!("{base}/channels/{channel}/messages")),
        "ada",
    )
    .json(json!({"content": "The harbour opens in May."}))
    .await
    .assert_status(201);
    laravel::db::query!(
        "INSERT INTO public.tasks (id, workspace_id, title, priority, requester_id, channel_id)
         VALUES (gen_random_uuid(), {workspace}, 'Harbour permit', 'medium', 'ada', {channel})"
    )
    .insert()
    .await
    .unwrap();

    let counts = async || {
        let mut counts = Vec::new();
        for path in [
            "search?q=harbour&type=channels",
            "search?q=harbour&type=messages",
            "search?q=harbour&type=tasks",
            "activity?type=message",
        ] {
            let page = acting(app.get(format!("{base}/{path}")), "ben").await;
            page.assert_status(200);
            counts.push(page.json()["data"].as_array().unwrap().len());
        }
        counts
    };
    assert_eq!(counts().await, [1, 1, 1, 1]);
    acting(
        app.delete(format!("{base}/channels/{channel}/members/ben")),
        "ada",
    )
    .await
    .assert_status(204);
    assert_eq!(counts().await, [0, 0, 0, 0]);
}

const SESSIONS: &str = "/me/sessions";
const SESSION: &str = "/me/sessions/{session}";
const TOKENS: &str = "/workspaces/{workspace}/personal-access-tokens";
const TOKEN: &str = "/workspaces/{workspace}/personal-access-tokens/{token}";

/// An invitation sent after the removal starts a new membership. It must not
/// bring back what the old one could do.
#[laravel::test]
async fn removing_a_member_ends_their_tokens_in_that_workspace(app: Application) {
    let workspace = Uuid::new_v4();
    let other_workspace = Uuid::new_v4();
    for (actor, workspace, role) in [
        ("ada", workspace, "member"),
        ("ben", workspace, "admin"),
        ("ada", other_workspace, "member"),
    ] {
        actor_in_workspace(actor, workspace, role).await.unwrap();
    }
    let mut secrets = Vec::new();
    for workspace in [workspace, other_workspace] {
        let issued = acting(
            app.post(format!(
                "/api/v1/workspaces/{workspace}/personal-access-tokens"
            )),
            "ada",
        )
        .header("idempotency-key", "issue-cli")
        .json(json!({"name": "CLI", "scopes": ["workspace.read"], "expires_in_seconds": 3600}))
        .await;
        assert_response(&issued, "post", TOKENS, 201);
        secrets.push(issued.json()["secret"].as_str().unwrap().to_owned());
    }
    let inbox = async |workspace: Uuid, secret: &str, status: u16| {
        app.get(format!("/api/v1/workspaces/{workspace}/notifications"))
            .header("Authorization", format!("Bearer {secret}"))
            .await
            .assert_status(status);
    };
    inbox(workspace, &secrets[0], 200).await;

    let member = laravel::db::query!(
        "SELECT id FROM public.workspace_members WHERE workspace_id = {workspace} AND user_id = 'ada'"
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
    inbox(workspace, &secrets[0], 401).await;
    actor_in_workspace("ada", workspace, "member")
        .await
        .unwrap();
    inbox(workspace, &secrets[0], 401).await;
    inbox(other_workspace, &secrets[1], 200).await;
}

#[laravel::test]
async fn personal_access_tokens_reuse_identity_and_never_repeat_the_secret(app: Application) {
    let workspace = Uuid::new_v4();
    let other_workspace = Uuid::new_v4();
    actor_in_workspace("ada", workspace, "member")
        .await
        .unwrap();
    actor_in_workspace("ben", workspace, "member")
        .await
        .unwrap();
    actor_in_workspace("ada", other_workspace, "member")
        .await
        .unwrap();
    let path = format!("/api/v1/workspaces/{workspace}/personal-access-tokens");
    let payload = json!({"name": "CLI", "scopes": ["workspace.read"], "expires_in_seconds": 3600});
    let create = || {
        acting(app.post(&path), "ada")
            .header("idempotency-key", "issue-cli")
            .json(&payload)
    };

    let issued = create().await;
    assert_response(&issued, "post", TOKENS, 201);
    assert_eq!(issued.header("cache-control"), Some("no-store"));
    let body = issued.json();
    let secret = body["secret"].as_str().unwrap();
    let id = body["token"]["id"].as_str().unwrap();
    let replay = create().await;
    assert_response(&replay, "post", TOKENS, 409);
    assert!(!replay.text().contains(secret));
    let list = acting(app.get(&path), "ada").await;
    assert_response(&list, "get", TOKENS, 200);
    assert_eq!(list.json()["data"], json!([body["token"]]));
    assert!(!list.text().contains(secret));

    let target = format!("{path}/{id}");
    let other = acting(app.delete(&target), "ben").await;
    assert_response(&other, "delete", TOKEN, 404);
    let foreign = acting(
        app.delete(format!(
            "/api/v1/workspaces/{other_workspace}/personal-access-tokens/{id}"
        )),
        "ada",
    )
    .await;
    assert_response(&foreign, "delete", TOKEN, 404);
    let inbox = format!("/api/v1/workspaces/{workspace}/notifications");
    let bearer = || {
        app.get(&inbox)
            .header("Authorization", format!("Bearer {secret}"))
    };
    bearer().await.assert_ok();

    // Losing the write role may reduce rights, but still allows the owner to
    // revoke an existing token. The same bearer then ceases to authenticate.
    laravel::db::query!(
        "UPDATE public.workspace_members SET role = 'viewer' WHERE workspace_id = {workspace} AND user_id = 'ada'"
    ).update().await.unwrap();
    assert_response(
        &acting(app.delete(&target), "ada").await,
        "delete",
        TOKEN,
        204,
    );
    assert_response(&bearer().await, "get", INBOX, 401);
}

fn database_sessions() -> Application {
    app::testing::configure()
        .with_config(|config, _| {
            config.session.driver = laravel::config::session::Driver::Database;
        })
        .refresh_database()
        .create()
}

async fn login(app: &Application, email: &str, user_agent: &str) -> laravel::testing::TestResponse {
    let bootstrap = app.get("/api/v1/auth/csrf").await;
    let token = bootstrap.cookie("XSRF-TOKEN").unwrap();
    let response = app
        .post("/api/v1/auth/login")
        .with_cookies_from(&bootstrap)
        .header("x-xsrf-token", token)
        .header("user-agent", user_agent)
        .json(json!({"email": email, "password": "test-password", "remember": true}))
        .await;
    response.assert_ok();
    response
}

#[laravel::test(app = database_sessions)]
async fn sessions_list_and_revoke_only_the_callers_devices(app: Application) {
    // All three requests use the real session driver. Revocation must also
    // reject the persistent remember cookie from the revoked browser.
    let workspace = Uuid::new_v4();
    for (actor, email) in [("ada", "ada@example.test"), ("ben", "ben@example.test")] {
        actor_in_workspace(actor, workspace, "member")
            .await
            .unwrap();
        let hash = "$2y$04$dMtttkFdOa.4he9XlfQEaOOePW9/6pOjiP7dpTHqTmEnFP3rpELh2";
        laravel::db::query!(
            "UPDATE public.users SET email = {email}, password = {hash} WHERE id = {actor}"
        )
        .update()
        .await
        .unwrap();
    }

    let first = login(&app, "ada@example.test", "First Browser").await;
    let second = login(&app, "ada@example.test", "Second Browser").await;
    let other = login(&app, "ben@example.test", "Other Browser").await;
    let path = "/api/v1/me/sessions";
    let list = app.get(path).with_cookies_from(&first).await;
    assert_response(&list, "get", SESSIONS, 200);
    let rows = list.json();
    let rows = rows["data"].as_array().unwrap();
    assert_eq!(rows.len(), 2);
    let current = rows.iter().find(|row| row["current"] == true).unwrap();
    assert_eq!(current["user_agent"], "First Browser");
    let target = rows.iter().find(|row| row["current"] == false).unwrap();
    assert_eq!(target["user_agent"], "Second Browser");

    let id = target["id"].as_str().unwrap();
    let uri = format!("{path}/{id}");
    let csrf = |response: &laravel::testing::TestResponse| response.cookie("XSRF-TOKEN").unwrap();
    let concealed = app
        .delete(&uri)
        .with_cookies_from(&other)
        .header("x-xsrf-token", csrf(&other))
        .await;
    assert_response(&concealed, "delete", SESSION, 404);
    let revoked = app
        .delete(&uri)
        .with_cookies_from(&first)
        .header("x-xsrf-token", csrf(&first))
        .await;
    assert_response(&revoked, "delete", SESSION, 204);
    app.get("/api/v1/me")
        .with_cookies_from(&second)
        .await
        .assert_status(401);
    app.get("/api/v1/me")
        .with_cookies_from(&first)
        .await
        .assert_ok();

    let id = current["id"].as_str().unwrap();
    let logged_out = app
        .delete(format!("{path}/{id}"))
        .with_cookies_from(&first)
        .header("x-xsrf-token", csrf(&first))
        .await;
    assert_response(&logged_out, "delete", SESSION, 204);
    app.get("/api/v1/me")
        .with_cookies_from(&logged_out)
        .await
        .assert_status(401);
}

#[laravel::test]
async fn chat_mentions_project_recipient_only_notifications(app: Application) {
    let workspace = Uuid::new_v4();
    for actor in ["ada", "ben", "cam"] {
        actor_in_workspace(actor, workspace, "member")
            .await
            .unwrap();
    }
    let base = format!("/api/v1/workspaces/{workspace}");
    let created = acting(app.post(format!("{base}/channels")), "ada")
        .json(json!({"name": "Design", "type": "private", "member_ids": ["ben"]}))
        .await;
    created.assert_status(201);
    let channel = created.json()["id"].as_str().unwrap().to_owned();
    acting(
        app.post(format!("{base}/channels/{channel}/messages")),
        "ada",
    )
    .json(json!({"content": "Hello @ben and @cam. Private message text."}))
    .await
    .assert_status(201);

    // Ben is a recipient of the source event. Cam has workspace access but
    // can't read the channel, so a textual mention can't generate a notice.
    let url = format!("{base}/notifications");
    let ben = acting(app.get(&url), "ben").await;
    assert_response(&ben, "get", INBOX, 200);
    assert_eq!(ben.json()["data"][0]["type"], "mention");
    assert!(!ben.text().contains("Private message text"));
    assert_eq!(acting(app.get(&url), "cam").await.json()["data"], json!([]));
    let audience = laravel::db::query!(
        "SELECT audience::text FROM public.workspace_events
         WHERE workspace_id = {workspace} AND type = 'notification.created'"
    )
    .scalar::<String>()
    .await
    .unwrap()
    .unwrap();
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&audience).unwrap(),
        json!({"type": "recipient", "user_id": "ben"})
    );
}
