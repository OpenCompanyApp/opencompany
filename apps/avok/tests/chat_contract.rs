//! Messenger contract tests port the PHP channel and direct-message visibility
//! scenarios and validate successful responses against the shared SPA spec.

use laravel::{
    foundation::Application,
    http::client::Attachment,
    testing::{MakesHttpRequests, TestRequest, TestResponse},
};
use serde_json::json;
use uuid::Uuid;

#[path = "support/identity.rs"]
mod identity;
#[path = "support/openapi.rs"]
mod openapi;
mod support;

use identity::actor_in_workspace;
fn assert_response(path: &str, method: &str, status: u16, actual: &TestResponse) {
    openapi::assert_response(actual, method, path, status);
}

const CHANNELS: &str = "/workspaces/{workspace}/channels";
const CHANNEL: &str = "/workspaces/{workspace}/channels/{channel}";
const READ: &str = "/workspaces/{workspace}/channels/{channel}/read";
const TYPING: &str = "/workspaces/{workspace}/channels/{channel}/typing";
const DIRECT: &str = "/workspaces/{workspace}/direct-messages/{participant}";
const MEMBERS: &str = "/workspaces/{workspace}/channels/{channel}/members/{participant}";
const MESSAGES: &str = "/workspaces/{workspace}/channels/{channel}/messages";
const MESSAGE: &str = "/workspaces/{workspace}/channels/{channel}/messages/{message}";
const COMPACT: &str = "/workspaces/{workspace}/channels/{channel}/compact";
const ATTACHMENTS: &str = "/workspaces/{workspace}/channels/{channel}/attachments";
const REACTION: &str =
    "/workspaces/{workspace}/channels/{channel}/messages/{message}/reactions/{reaction}";

fn acting(request: TestRequest, id: &str) -> TestRequest {
    request
        .with_session(app::testing::acting_as(id))
        .with_session(json!({"_token": "chat-test-xsrf"}))
        .header("x-xsrf-token", "chat-test-xsrf")
}

fn id(response: &TestResponse) -> String {
    response.json()["id"]
        .as_str()
        .expect("resource ID")
        .to_owned()
}

#[laravel::test]
async fn channel_visibility_and_member_management_use_the_engine(app: Application) {
    let workspace = Uuid::new_v4();
    let other = Uuid::new_v4();
    for (actor, role) in [
        ("alice", "member"),
        ("ben", "member"),
        ("admin", "admin"),
        ("viewer", "viewer"),
    ] {
        actor_in_workspace(actor, workspace, role).await.unwrap();
    }
    actor_in_workspace("foreign", other, "member")
        .await
        .unwrap();
    let base = format!("/api/v1/workspaces/{workspace}");
    let channels = format!("{base}/channels");

    let directory = acting(
        app.get(format!("{base}/chat-participants?type=human&limit=2")),
        "alice",
    )
    .await;
    assert_response(
        "/workspaces/{workspace}/chat-participants",
        "get",
        200,
        &directory,
    );
    assert_eq!(directory.json()["data"].as_array().unwrap().len(), 2);

    let created = acting(app.post(&channels), "alice")
        .json(json!({"name": "Private", "type": "private", "member_ids": ["ben"], "creator_id": "admin"})).await;
    assert_response(CHANNELS, "post", 201, &created);
    let channel = format!("{channels}/{}", id(&created));

    // Workspace admins do not inherit visibility of a private conversation.
    for actor in ["admin", "viewer", "foreign"] {
        let response = acting(app.get(&channel), actor).await;
        assert_response(CHANNEL, "get", 404, &response);
        let status = if actor == "viewer" { 403 } else { 404 };
        acting(app.post(format!("{channel}/messages")), actor)
            .json(json!({"content": "denied"}))
            .await
            .assert_status(status);
    }
    let shown = acting(app.get(&channel), "ben").await;
    assert_response(CHANNEL, "get", 200, &shown);
    let listed = acting(app.get(&channels), "admin").await;
    assert_response(CHANNELS, "get", 200, &listed);
    assert_eq!(listed.json()["data"], json!([]));
    acting(app.put(format!("{channel}/members/admin")), "ben")
        .await
        .assert_status(403);
    acting(app.put(format!("{channel}/members/foreign")), "alice")
        .await
        .assert_status(404);

    let joined = acting(app.put(format!("{channel}/members/admin")), "alice").await;
    assert_response(MEMBERS, "put", 200, &joined);
    let removed = acting(app.delete(format!("{channel}/members/admin")), "alice").await;
    assert_response(MEMBERS, "delete", 204, &removed);
    acting(app.get(&channel), "admin").await.assert_status(404);

    let public = acting(app.post(&channels), "alice")
        .json(json!({"name":"Public"}))
        .await;
    let public_path = format!("{channels}/{}", id(&public));
    acting(app.get(&public_path), "viewer")
        .await
        .assert_status(200);
    acting(app.post(format!("{public_path}/messages")), "viewer")
        .json(json!({"content": "denied"}))
        .await
        .assert_status(403);
    let self_membership = format!("{public_path}/members/ben");
    acting(app.put(&self_membership), "ben")
        .await
        .assert_status(200);
    acting(app.delete(self_membership), "ben")
        .await
        .assert_status(204);

    // A bridge channel has a distinct membership-or-admin rule.
    let external = Uuid::new_v4().to_string();
    laravel::db::query!(
        "INSERT INTO public.channels (id, name, type, workspace_id, external_provider)
         VALUES ({external}, 'Bridge', 'external', {workspace}, 'telegram')"
    )
    .insert()
    .await
    .unwrap();
    let bridge = format!("{channels}/{external}");
    acting(app.get(&bridge), "alice").await.assert_status(404);
    acting(app.get(&bridge), "admin").await.assert_status(200);
}

#[laravel::test]
async fn direct_open_is_canonical_and_conceals_foreign_targets(app: Application) {
    let workspace = Uuid::new_v4();
    let other = Uuid::new_v4();
    for (actor, role) in [("ada", "member"), ("ben", "member"), ("admin", "admin")] {
        actor_in_workspace(actor, workspace, role).await.unwrap();
    }
    actor_in_workspace("other", other, "member").await.unwrap();
    let base = format!("/api/v1/workspaces/{workspace}");
    let first = acting(app.put(format!("{base}/direct-messages/ben")), "ada").await;
    assert_response(DIRECT, "put", 200, &first);
    let second = acting(app.put(format!("{base}/direct-messages/ada")), "ben").await;
    assert_response(DIRECT, "put", 200, &second);
    assert_eq!(id(&first), id(&second));
    acting(app.put(format!("{base}/direct-messages/ada")), "ada")
        .await
        .assert_status(422);
    acting(app.put(format!("{base}/direct-messages/other")), "ada")
        .await
        .assert_status(404);
    let channel = format!("{base}/channels/{}", id(&first));
    acting(app.get(&channel), "admin").await.assert_status(404);

    // An existing DM is still readable after the caller becomes a viewer.
    laravel::db::query!(
        "UPDATE workspace_members SET role = 'viewer' WHERE workspace_id = {workspace} AND user_id = 'ben'"
    )
    .update()
    .await
    .unwrap();
    let response = acting(app.put(format!("{channel}/read")), "ben").await;
    assert_response(READ, "put", 204, &response);
}

#[laravel::test]
async fn a_channel_with_a_foreign_member_is_not_created(app: Application) {
    let workspace = Uuid::new_v4();
    actor_in_workspace("ada", workspace, "member")
        .await
        .unwrap();
    actor_in_workspace("foreign", Uuid::new_v4(), "member")
        .await
        .unwrap();
    let channels = format!("/api/v1/workspaces/{workspace}/channels");
    let refused = acting(app.post(&channels), "ada")
        .json(json!({"name":"Mixed", "type":"private", "member_ids":["foreign"]}))
        .await;
    assert_response(CHANNELS, "post", 404, &refused);
    let stored =
        laravel::db::query!("SELECT count(*) FROM channels WHERE workspace_id = {workspace}")
            .scalar::<i64>()
            .await
            .unwrap();
    assert_eq!(stored, Some(0));
}

#[laravel::test]
async fn human_posts_queue_dm_replies_and_visible_mentions(app: Application) {
    use app::domains::runtime::worker::ProcessAgentRun;

    let workspace = Uuid::new_v4();
    actor_in_workspace("ada", workspace, "member")
        .await
        .unwrap();
    laravel::db::query!(
        "INSERT INTO users (id, name, type, status, workspace_id)
         VALUES ('runtime-chat-agent', 'Runtime Agent', 'agent', 'idle', {workspace})"
    )
    .statement()
    .await
    .unwrap();
    let queue = laravel::queue::fake().only::<ProcessAgentRun>();
    let base = format!("/api/v1/workspaces/{workspace}");
    let direct = acting(
        app.put(format!("{base}/direct-messages/runtime-chat-agent")),
        "ada",
    )
    .await;
    assert_response(DIRECT, "put", 200, &direct);
    let dm_path = format!("{base}/channels/{}", id(&direct));
    let message = acting(app.post(format!("{dm_path}/messages")), "ada")
        .json(json!({"content": "Please check this."}))
        .await;
    assert_response(MESSAGES, "post", 201, &message);
    queue.assert_pushed_times::<ProcessAgentRun>(1);
    let trigger = id(&message);
    let runs = laravel::db::query!(
        "SELECT count(*)::bigint FROM agent_runs
         WHERE workspace_id = {workspace} AND trigger_message_id = {trigger}
           AND agent_id = 'runtime-chat-agent' AND on_behalf_of_user_id = 'ada'"
    )
    .scalar::<i64>()
    .await
    .unwrap();
    assert_eq!(runs, Some(1));

    let named = acting(app.post(format!("{base}/channels")), "ada")
        .json(
            json!({"name": "Agent space", "type": "private", "member_ids": ["runtime-chat-agent"]}),
        )
        .await;
    assert_response(CHANNELS, "post", 201, &named);
    let named_path = format!("{base}/channels/{}/messages", id(&named));
    acting(app.post(&named_path), "ada")
        .json(json!({"content": "Conversation without a mention"}))
        .await
        .assert_status(201);
    queue.assert_pushed_times::<ProcessAgentRun>(1);
    let mentioned = acting(app.post(&named_path), "ada")
        .json(json!({"content": "@Runtime Agent please check this."}))
        .await;
    assert_response(MESSAGES, "post", 201, &mentioned);
    queue.assert_pushed_times::<ProcessAgentRun>(2);
}

/// Two people in one channel share the agent but not each other's access.
#[laravel::test]
async fn each_mention_runs_for_its_own_author(app: Application) {
    use app::{
        domains::{docs::Documents, runtime::worker::ProcessAgentRun},
        models::workspace_scope::WorkspaceScope,
    };

    let workspace = Uuid::new_v4();
    for actor in ["ada", "ben"] {
        actor_in_workspace(actor, workspace, "member")
            .await
            .unwrap();
    }
    laravel::db::query!(
        "INSERT INTO users (id, name, type, status, workspace_id)
         VALUES ('shared-agent', 'Shared Agent', 'agent', 'idle', {workspace})"
    )
    .statement()
    .await
    .unwrap();
    laravel::db::query!(
        "INSERT INTO documents (id, workspace_id, title, content, author_id)
         VALUES ('salaries', {workspace}, 'Salaries', 'Private figures', 'ada')"
    )
    .statement()
    .await
    .unwrap();
    laravel::db::query!(
        "INSERT INTO document_permissions (id, document_id, user_id, role)
         VALUES ('salaries-agent', 'salaries', 'shared-agent', 'viewer')"
    )
    .statement()
    .await
    .unwrap();

    let _queue = laravel::queue::fake().only::<ProcessAgentRun>();
    let base = format!("/api/v1/workspaces/{workspace}/channels");
    let channel = acting(app.post(&base), "ada")
        .json(json!({"name":"Team", "type":"private", "member_ids":["ben", "shared-agent"]}))
        .await;
    let messages = format!("{base}/{}/messages", id(&channel));
    let scope = WorkspaceScope::new(workspace);
    for (author, readable) in [("ada", true), ("ben", false)] {
        let post = acting(app.post(&messages), author)
            .json(json!({"content":"@Shared Agent read the salaries document."}))
            .await;
        assert_response(MESSAGES, "post", 201, &post);
        let trigger = id(&post);
        let runs = laravel::db::query!(
            "SELECT on_behalf_of_user_id FROM agent_runs
             WHERE workspace_id = {workspace} AND trigger_message_id = {trigger}"
        )
        .select()
        .await
        .unwrap();
        assert_eq!(runs.len(), 1);
        let principal: String = runs[0].try_get("on_behalf_of_user_id").unwrap();
        assert_eq!(principal, author);
        let documents = Documents::for_agent(&scope, "shared-agent", Some(&principal))
            .await
            .unwrap();
        assert_eq!(documents.read("salaries").await.is_ok(), readable);
    }
}

fn app_with_summary_provider() -> Application {
    use app::{domains::runtime::CompactionModel, models::workspace_scope::WorkspaceScope};
    use async_trait::async_trait;
    use std::sync::Arc;

    struct SummaryProvider;

    #[async_trait]
    impl CompactionModel for SummaryProvider {
        async fn summarize(
            &self,
            scope: &WorkspaceScope,
            agent: &str,
            prompt: String,
        ) -> laravel::Result<Option<String>> {
            assert_eq!(agent, "runtime-compact-agent");
            assert!(prompt.contains("Prior transcript"));
            let workspace = scope.id();
            let saved = laravel::db::query!(
                "SELECT count(*) FROM documents WHERE workspace_id = {workspace}
                   AND author_id = {agent} AND content LIKE '%Keep records scoped%'"
            )
            .scalar::<i64>()
            .await?;
            assert_eq!(
                saved,
                Some(1),
                "flush commits before the summary is requested"
            );
            Ok(Some(
                "The channel agreed to keep the runtime scoped.".into(),
            ))
        }

        async fn flush_memory(
            &self,
            _: &WorkspaceScope,
            _: &str,
            transcript: String,
        ) -> laravel::Result<Vec<opencompany_ai::ToolCall>> {
            assert!(transcript.contains("Prior transcript"));
            Ok(vec![opencompany_ai::ToolCall {
                id: "fixture-call".into(),
                name: "save_memory".into(),
                arguments: json!({"target":"log", "content":"Keep records scoped"}),
                signature: None,
            }])
        }
    }

    app::testing::configure()
        .with_services(|services| {
            services.instance_as::<dyn CompactionModel>(Arc::new(SummaryProvider));
        })
        .refresh_database()
        .create()
}

#[laravel::test(app = app_with_summary_provider)]
async fn manual_compaction_is_scoped_and_persists_its_checkpoint(app: Application) {
    let workspace = Uuid::new_v4();
    actor_in_workspace("ada", workspace, "member")
        .await
        .unwrap();
    actor_in_workspace("cora", workspace, "admin")
        .await
        .unwrap();
    laravel::db::query!(
        "INSERT INTO users (id, name, type, status, workspace_id)
         VALUES ('runtime-compact-agent', 'Runtime Agent', 'agent', 'idle', {workspace})"
    )
    .statement()
    .await
    .unwrap();
    laravel::db::query!(
        "INSERT INTO public.documents
           (id, workspace_id, title, content, author_id, parent_id, is_folder, is_system)
         VALUES ('fixture-agents', {workspace}, 'agents', '', 'ada', NULL, true, true),
                ('fixture-agent-root', {workspace}, 'runtime-agent', '', 'runtime-compact-agent',
                 'fixture-agents', true, true)"
    )
    .statement()
    .await
    .unwrap();
    laravel::db::query!(
        "UPDATE public.users SET docs_folder_id = 'fixture-agent-root'
         WHERE id = 'runtime-compact-agent' AND workspace_id = {workspace}"
    )
    .statement()
    .await
    .unwrap();
    let base = format!("/api/v1/workspaces/{workspace}");
    let direct = acting(
        app.put(format!("{base}/direct-messages/runtime-compact-agent")),
        "ada",
    )
    .await;
    assert_response(DIRECT, "put", 200, &direct);
    let channel = id(&direct);
    let path = format!("{base}/channels/{channel}/compact");
    let compacted = acting(app.post(&path), "ada").await;
    assert_response(COMPACT, "post", 200, &compacted);
    assert_eq!(compacted.json(), json!({"results":[]}));
    let hidden = acting(app.post(&path), "cora").await;
    assert_response(COMPACT, "post", 404, &hidden);

    // Cross the model budget threshold while retaining recent turns. The
    // response and a second invocation must agree with the stored checkpoint.
    laravel::db::query!(
        "INSERT INTO messages
            (id, workspace_id, channel_id, author_id, content, created_at, timestamp)
         SELECT 'runtime-compact-' || idx, {workspace}, {channel}, 'ada',
                repeat('Prior transcript. ', 3000),
                now() + idx * interval '1 second', now() + idx * interval '1 second'
         FROM generate_series(1, 6) AS idx"
    )
    .statement()
    .await
    .unwrap();
    let compacted = acting(app.post(&path), "ada").await;
    assert_response(COMPACT, "post", 200, &compacted);
    assert_eq!(compacted.json()["results"][0]["compaction_count"], 1);
    let summaries = laravel::db::query!(
        "SELECT count(*)::bigint FROM conversation_summaries
         WHERE workspace_id = {workspace} AND channel_id = {channel}
           AND agent_id = 'runtime-compact-agent' AND last_message_id IS NOT NULL AND flush_count = 0"
    )
    .scalar::<i64>()
    .await
    .unwrap();
    assert_eq!(summaries, Some(1));
    let repeated = acting(app.post(&path), "ada").await;
    assert_response(COMPACT, "post", 200, &repeated);
    assert_eq!(repeated.json(), json!({"results":[]}));

    let alone = acting(app.post(format!("{base}/channels")), "ada")
        .json(json!({"name": "Humans only"}))
        .await;
    assert_response(CHANNELS, "post", 201, &alone);
    let missing = acting(
        app.post(format!("{base}/channels/{}/compact", id(&alone))),
        "ada",
    )
    .await;
    assert_response(COMPACT, "post", 422, &missing);
}

#[laravel::test]
async fn post_threads_reactions_pins_and_trash_match_the_contract(app: Application) {
    let workspace = Uuid::new_v4();
    actor_in_workspace("ada", workspace, "member")
        .await
        .unwrap();
    actor_in_workspace("ben", workspace, "member")
        .await
        .unwrap();
    actor_in_workspace("cora", workspace, "member")
        .await
        .unwrap();
    let base = format!("/api/v1/workspaces/{workspace}/channels");
    let channel = acting(app.post(&base), "ada")
        .json(json!({"name":"Chat", "type":"private", "member_ids":["ben"]}))
        .await;
    let channel = format!("{base}/{}", id(&channel));
    let messages = format!("{channel}/messages");
    let post = acting(app.post(&messages), "ada")
        .json(json!({"content":"Hello @Ben and @Cora", "author_id":"ben"}))
        .await;
    assert_response(MESSAGES, "post", 201, &post);
    assert_eq!(post.json()["author"]["id"], "ada");
    assert!(post.json()["author"].get("avatar_url").is_some());
    let sent = post.json();
    let created_at = sent["created_at"].as_str().unwrap();
    assert!(created_at.ends_with('Z'));
    assert!(created_at.parse::<laravel::time::Timestamp>().is_ok());
    let root = id(&post);
    let message = format!("{messages}/{root}");

    // Forged, valid message IDs must not expose any operation in this channel.
    for request in [
        app.get(&message),
        app.delete(&message),
        app.put(format!("{channel}/read")),
        app.put(format!("{message}/pin")),
        app.post(format!("{message}/reactions"))
            .json(json!({"emoji":"👀"})),
        app.get(format!("{messages}?reply_to_id={root}")),
    ] {
        acting(request, "cora").await.assert_status(404);
    }

    let reply = acting(app.post(&messages), "ben")
        .json(json!({"content":"Hello", "reply_to_id":root}))
        .await;
    assert_response(MESSAGES, "post", 201, &reply);
    let history = acting(app.get(format!("{messages}?reply_to_id={root}")), "ada").await;
    assert_response(MESSAGES, "get", 200, &history);
    assert_eq!(history.json()["data"][0]["id"], id(&reply));
    let first = acting(app.get(format!("{messages}?limit=1")), "ada").await;
    assert_response(MESSAGES, "get", 200, &first);
    let cursor = first.json()["meta"]["next_cursor"]
        .as_str()
        .unwrap()
        .to_owned();
    let next = acting(
        app.get(format!("{messages}?limit=1&cursor={cursor}")),
        "ada",
    )
    .await;
    assert_response(MESSAGES, "get", 200, &next);
    assert_eq!(next.json()["data"][0]["id"], root);
    let bad = acting(app.get(format!("{messages}?cursor=garbage")), "ada").await;
    assert_response(MESSAGES, "get", 422, &bad);

    // An older writer that supplies only the legacy timestamp still appears in
    // chronological history with a UTC created_at value.
    let channel_id = channel.rsplit('/').next().unwrap();
    laravel::db::query!(
        "INSERT INTO messages (id, channel_id, author_id, content, timestamp)
         VALUES ('legacy-message', {channel_id}, 'ada', 'Imported history', '2000-01-02 03:04:05')"
    )
    .statement()
    .await
    .unwrap();
    let legacy = acting(app.get(format!("{messages}?before={root}")), "ada").await;
    assert_response(MESSAGES, "get", 200, &legacy);
    assert_eq!(legacy.json()["data"][0]["id"], "legacy-message");
    assert_eq!(
        legacy.json()["data"][0]["created_at"],
        "2000-01-02T03:04:05Z"
    );

    let show = acting(app.get(&message), "ben").await;
    assert_response(MESSAGE, "get", 200, &show);
    let read = acting(app.put(format!("{channel}/read")), "ben").await;
    assert_response(READ, "put", 204, &read);

    let reaction = acting(app.post(format!("{message}/reactions")), "ben")
        .json(json!({"emoji":"👍"}))
        .await;
    assert_response(
        "/workspaces/{workspace}/channels/{channel}/messages/{message}/reactions",
        "post",
        201,
        &reaction,
    );
    let retry = acting(app.post(format!("{message}/reactions")), "ben")
        .json(json!({"emoji":"👍"}))
        .await;
    assert_eq!(id(&retry), id(&reaction));
    let reaction_path = format!("{message}/reactions/{}", id(&reaction));
    let removed = acting(app.delete(reaction_path), "ben").await;
    assert_response(
        "/workspaces/{workspace}/channels/{channel}/messages/{message}/reactions/{reaction}",
        "delete",
        204,
        &removed,
    );

    let pin = format!("{message}/pin");
    let pinned = acting(app.put(&pin), "ada").await;
    assert_response(
        "/workspaces/{workspace}/channels/{channel}/messages/{message}/pin",
        "put",
        200,
        &pinned,
    );
    assert!(pinned.json()["pinned_at"].is_string());
    let unpinned = acting(app.delete(&pin), "ada").await;
    assert_response(
        "/workspaces/{workspace}/channels/{channel}/messages/{message}/pin",
        "delete",
        204,
        &unpinned,
    );
    acting(app.delete(&message), "ben").await.assert_status(403);
    let deleted = acting(app.delete(&message), "ada").await;
    assert_response(MESSAGE, "delete", 204, &deleted);
    acting(app.get(&message), "ada").await.assert_status(404);
    let count = laravel::db::query!(
        "SELECT count(*)::bigint FROM public.workspace_events
         WHERE workspace_id = {workspace} AND subject = {root}
           AND type IN ('message.posted', 'message.updated', 'message.deleted')
           AND audience ->> 'type' = 'channel'"
    )
    .scalar::<i64>()
    .await
    .unwrap();
    // The root post, add/remove reaction, pin/unpin and trash each append once.
    assert_eq!(count, Some(6));
    let payload = laravel::db::query!(
        "SELECT payload::text FROM public.workspace_events
         WHERE workspace_id = {workspace} AND subject = {root} AND type = 'message.posted'"
    )
    .scalar::<String>()
    .await
    .unwrap()
    .unwrap();
    // A name match alone cannot notify someone outside the private channel.
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&payload).unwrap()["mention_ids"],
        json!(["ben"])
    );
}

#[laravel::test]
async fn staged_upload_and_signed_download_keep_the_channel_boundary(app: Application) {
    let _disk = laravel::storage::fake("local").unwrap();
    let workspace = Uuid::new_v4();
    actor_in_workspace("ada", workspace, "member")
        .await
        .unwrap();
    actor_in_workspace("ben", workspace, "member")
        .await
        .unwrap();
    let base = format!("/api/v1/workspaces/{workspace}/channels");
    let channel = acting(app.post(&base), "ada")
        .json(json!({"name":"Uploads", "type":"private", "member_ids":["ben"]}))
        .await;
    let channel = format!("{base}/{}", id(&channel));
    let uploads = format!("{channel}/attachments");
    let multipart = concat!(
        "--chat-test\r\n",
        "Content-Disposition: form-data; name=\"file\"; filename=\"notes.txt\"\r\n",
        "Content-Type: text/plain\r\n\r\n",
        "hello from files\r\n",
        "--chat-test--\r\n",
    );
    let uploaded = acting(app.post(&uploads), "ada")
        .header("content-type", "multipart/form-data; boundary=chat-test")
        .body(multipart)
        .await;
    assert_response(
        "/workspaces/{workspace}/channels/{channel}/attachments",
        "post",
        201,
        &uploaded,
    );
    assert_eq!(uploaded.json()["size_bytes"], 16);
    let attachment = id(&uploaded);
    let path = format!("{uploads}/{attachment}");
    acting(app.get(&path), "ben").await.assert_status(404);

    let messages = format!("{channel}/messages");
    acting(app.post(&messages), "ben")
        .json(json!({"content":"", "attachment_ids":[attachment]}))
        .await
        .assert_status(404);
    let posted = acting(app.post(messages), "ada")
        .json(json!({"content":null, "attachment_ids":[attachment]}))
        .await;
    assert_response(MESSAGES, "post", 201, &posted);
    assert_eq!(posted.json()["attachments"][0]["id"], attachment);

    let linked = acting(app.post(format!("{path}/download-url")), "ben").await;
    assert_eq!(linked.header("cache-control"), Some("private, no-store"));
    assert_response(
        "/workspaces/{workspace}/channels/{channel}/attachments/{attachment}/download-url",
        "post",
        200,
        &linked,
    );
    let url = linked.json()["url"].as_str().unwrap().to_owned();
    let signed = url::Url::parse(&url).unwrap();
    assert!(
        signed
            .query_pairs()
            .any(|(key, value)| key == "actor" && value == "ben")
    );
    let download = app.get(&url).await;
    assert_response(
        "/workspaces/{workspace}/channels/{channel}/attachments/{attachment}",
        "get",
        200,
        &download,
    );
    assert_eq!(download.text(), "hello from files");

    // Removing the issuer revokes access through a previously signed link.
    acting(app.delete(format!("{channel}/members/ben")), "ada")
        .await
        .assert_status(204);
    app.get(url).await.assert_status(404);
}

/// Count the rows an upload or a post leaves in one workspace.
async fn chat_rows(workspace: Uuid) -> (i64, i64) {
    let files = laravel::db::query!(
        "SELECT count(*) FROM workspace_files WHERE workspace_id = {workspace}"
    )
    .scalar::<i64>()
    .await
    .unwrap()
    .unwrap();
    let messages = laravel::db::query!(
        "SELECT count(*) FROM messages m JOIN channels c ON c.id = m.channel_id
         WHERE c.workspace_id = {workspace}"
    )
    .scalar::<i64>()
    .await
    .unwrap()
    .unwrap();
    (files, messages)
}

/// Production routes with an upload limit small enough to exceed in a test.
fn small_uploads() -> Application {
    app::testing::configure()
        .with_services(|services| {
            services.instance(app::config::files::FileSettings {
                max_upload_bytes: 16,
                workspace_quota_bytes: 1024,
                s3_endpoints: Vec::new(),
            });
        })
        .refresh_database()
        .create()
}

#[laravel::test(app = small_uploads)]
async fn refused_uploads_store_neither_rows_nor_bytes(app: Application) {
    let disk = laravel::storage::fake("local").unwrap();
    let workspace = Uuid::new_v4();
    let other = Uuid::new_v4();
    for (actor, workspace, role) in [
        ("ada", workspace, "member"),
        ("cora", workspace, "member"),
        ("viewer", workspace, "viewer"),
        ("foreign", other, "member"),
    ] {
        actor_in_workspace(actor, workspace, role).await.unwrap();
    }
    let base = format!("/api/v1/workspaces/{workspace}/channels");
    let private = acting(app.post(&base), "ada")
        .json(json!({"name":"Private", "type":"private"}))
        .await;
    let private = format!("{base}/{}/attachments", id(&private));
    let public = acting(app.post(&base), "ada")
        .json(json!({"name":"Public", "type":"public"}))
        .await;
    let public = id(&public);
    let elsewhere = format!("/api/v1/workspaces/{other}/channels/{public}/attachments");
    let public = format!("{base}/{public}/attachments");

    let small = || Attachment::from_data(b"hello".to_vec(), "notes.txt");
    let large = Attachment::from_data(vec![b'a'; 17], "large.txt");
    for (url, actor, file, status) in [
        (&private, "cora", small(), 404),
        (&public, "viewer", small(), 403),
        (&public, "foreign", small(), 404),
        // The channel ID is valid, but it belongs to the first workspace.
        (&elsewhere, "foreign", small(), 404),
        (&public, "ada", large, 422),
    ] {
        let refused = acting(app.post(url), actor).attach("file", file).await;
        assert_response(ATTACHMENTS, "post", status, &refused);
    }
    let missing = acting(app.post(&public), "ada")
        .attach("other", small())
        .await;
    assert_response(ATTACHMENTS, "post", 422, &missing);

    assert_eq!(chat_rows(workspace).await, (0, 0));
    assert_eq!(chat_rows(other).await, (0, 0));
    assert!(!disk.directory_exists(&workspace.to_string()).await.unwrap());
    assert!(!disk.directory_exists(&other.to_string()).await.unwrap());

    // The same channel accepts a file within the limit.
    let accepted = acting(app.post(&public), "ada")
        .attach("file", small())
        .await;
    assert_response(ATTACHMENTS, "post", 201, &accepted);
    assert!(disk.directory_exists(&workspace.to_string()).await.unwrap());
}

#[laravel::test]
async fn posts_claim_only_unused_files_from_their_own_channel(app: Application) {
    let _disk = laravel::storage::fake("local").unwrap();
    let workspace = Uuid::new_v4();
    actor_in_workspace("ada", workspace, "member")
        .await
        .unwrap();
    let base = format!("/api/v1/workspaces/{workspace}/channels");
    let mut channels = Vec::new();
    for name in ["First", "Second"] {
        let channel = acting(app.post(&base), "ada")
            .json(json!({"name":name, "type":"private"}))
            .await;
        channels.push(format!("{base}/{}", id(&channel)));
    }
    let uploaded = acting(app.post(format!("{}/attachments", channels[0])), "ada")
        .attach(
            "file",
            Attachment::from_data(b"hello".to_vec(), "notes.txt"),
        )
        .await;
    let draft = json!({"content":"See the notes", "attachment_ids":[id(&uploaded)]});
    let post = async |channel: &str, status| {
        let response = acting(app.post(format!("{channel}/messages")), "ada")
            .json(&draft)
            .await;
        assert_response(MESSAGES, "post", status, &response);
    };

    post(&channels[1], 404).await;
    assert_eq!(chat_rows(workspace).await, (1, 0));
    post(&channels[0], 201).await;
    // A linked file cannot move to a second message.
    post(&channels[0], 404).await;
    assert_eq!(chat_rows(workspace).await, (1, 1));
}

#[tokio::test]
async fn concurrent_posts_claim_an_attachment_once() {
    support::ScratchDatabase::run(|db| async move {
        let app = db.application();
        app.scope(async || {
            let _disk = laravel::storage::fake("local").unwrap();
            let workspace = Uuid::new_v4();
            actor_in_workspace("ada", workspace, "member")
                .await
                .unwrap();
            let base = format!("/api/v1/workspaces/{workspace}/channels");
            let channel = acting(app.post(&base), "ada")
                .json(json!({"name":"Uploads", "type":"private"}))
                .await;
            let channel = format!("{base}/{}", id(&channel));
            let uploaded = acting(app.post(format!("{channel}/attachments")), "ada")
                .attach(
                    "file",
                    Attachment::from_data(b"hello".to_vec(), "notes.txt"),
                )
                .await;
            let draft = json!({"content":"See the notes", "attachment_ids":[id(&uploaded)]});
            let post = || {
                acting(app.post(format!("{channel}/messages")), "ada")
                    .json(&draft)
                    .into_future()
            };
            let (first, second) = tokio::join!(post(), post());
            let mut statuses = [first.status(), second.status()].map(|status| status.as_u16());
            statuses.sort_unstable();
            assert_eq!(statuses, [201, 404]);
            // The losing post rolls back instead of losing its file silently.
            assert_eq!(chat_rows(workspace).await, (1, 1));
        })
        .await;
    })
    .await;
}

#[laravel::test]
async fn reactions_are_removed_by_their_author_or_a_moderator(app: Application) {
    let workspace = Uuid::new_v4();
    for actor in ["ada", "ben", "cora", "dan"] {
        actor_in_workspace(actor, workspace, "member")
            .await
            .unwrap();
    }
    let base = format!("/api/v1/workspaces/{workspace}/channels");
    let channel = acting(app.post(&base), "ada")
        .json(json!({"name":"Chat", "type":"private", "member_ids":["ben", "cora"]}))
        .await;
    let messages = format!("{base}/{}/messages", id(&channel));
    let mut posts = Vec::new();
    for content in ["First", "Second"] {
        let post = acting(app.post(&messages), "ada")
            .json(json!({"content":content}))
            .await;
        posts.push(format!("{messages}/{}", id(&post)));
    }
    let reaction = acting(app.post(format!("{}/reactions", posts[0])), "ben")
        .json(json!({"emoji":"👍"}))
        .await;
    let reaction = id(&reaction);

    for (message, actor, status) in [
        (&posts[0], "cora", 403),
        // Someone outside the channel cannot tell that the reaction exists.
        (&posts[0], "dan", 404),
        // The reaction ID is valid, but it belongs to the other message.
        (&posts[1], "ben", 404),
        // The channel admin may moderate another member's reaction.
        (&posts[0], "ada", 204),
        (&posts[0], "ben", 404),
    ] {
        let response = acting(app.delete(format!("{message}/reactions/{reaction}")), actor).await;
        assert_response(REACTION, "delete", status, &response);
    }
}

#[laravel::test]
async fn edit_and_search_keep_channel_visibility_and_author_ownership(app: Application) {
    use app::{
        domains::{
            chat::{self, ChatAccess},
            events::EventLog,
        },
        http::auth::AuthorizedWorkspace,
    };

    let workspace_id = Uuid::new_v4();
    actor_in_workspace("ada", workspace_id, "member")
        .await
        .unwrap();
    actor_in_workspace("ben", workspace_id, "admin")
        .await
        .unwrap();
    let base = format!("/api/v1/workspaces/{workspace_id}/channels");
    let channel = acting(app.post(&base), "ada")
        .json(json!({"name":"Private", "type":"private"}))
        .await;
    let channel = id(&channel);
    let post = acting(app.post(format!("{base}/{channel}/messages")), "ada")
        .json(json!({"content":"A case-sensitive search sample"}))
        .await;
    assert_response(MESSAGES, "post", 201, &post);
    let post = id(&post);

    let ada = AuthorizedWorkspace::read_for_human("ada", workspace_id)
        .await
        .unwrap();
    let ben = AuthorizedWorkspace::read_for_human("ben", workspace_id)
        .await
        .unwrap();
    let ada = ChatAccess::human(&ada, "ada");
    let ben = ChatAccess::human(&ben, "ben");
    let events = app.resolve::<EventLog>().await;
    assert!(
        chat::edit_message(&events, &ben, &channel, &post, "forbidden edit")
            .await
            .is_err()
    );
    let updated = chat::edit_message(&events, &ada, &channel, &post, "Signed 100% in full")
        .await
        .unwrap();
    assert!(updated.edited_at.is_some());
    let mine = chat::search_messages(&ada, "SIGNED 100%", 25, None)
        .await
        .unwrap();
    let other = chat::search_messages(&ben, "SIGNED 100%", 25, None)
        .await
        .unwrap();
    assert_eq!(mine.items()[0].id, post);
    assert!(other.items().is_empty());
}

#[laravel::test]
async fn runtime_agent_post_intersects_its_channel_access_with_the_human(app: Application) {
    use app::{
        domains::{
            chat::{ChatAccess, MessageActor, MessageDraft, get_message, post_message},
            events::EventLog,
        },
        models::workspace_scope::WorkspaceScope,
    };

    let workspace_id = Uuid::new_v4();
    actor_in_workspace("ada", workspace_id, "member")
        .await
        .unwrap();
    actor_in_workspace("admin", workspace_id, "admin")
        .await
        .unwrap();
    laravel::db::query!(
        "INSERT INTO public.users (id, name, type, workspace_id)
         VALUES ('agent', 'Agent', 'agent', {workspace_id})"
    )
    .insert()
    .await
    .unwrap();

    let base = format!("/api/v1/workspaces/{workspace_id}/channels");
    let channel = acting(app.post(base), "ada")
        .json(json!({"name":"Private", "type":"private", "member_ids":["agent"]}))
        .await;
    assert_response(CHANNELS, "post", 201, &channel);
    let channel = id(&channel);

    let foreign_workspace = Uuid::new_v4();
    actor_in_workspace("foreign", foreign_workspace, "member")
        .await
        .unwrap();
    let run_id = Uuid::new_v4();
    let foreign_run = Uuid::new_v4();
    for (workspace, run) in [(workspace_id, run_id), (foreign_workspace, foreign_run)] {
        let task = Uuid::new_v4();
        laravel::db::query!(
            "INSERT INTO public.tasks (id, title, source, requester_id, workspace_id)
             VALUES ({task}, 'Response', 'chat', 'ada', {workspace})"
        )
        .insert()
        .await
        .unwrap();
        laravel::db::query!(
            "INSERT INTO public.agent_runs
                (id, task_id, workspace_id, agent_id, channel_id, kind, on_behalf_of_user_id)
             VALUES ({run}, {task}, {workspace}, 'agent', {channel}, 'chat', 'ada')"
        )
        .insert()
        .await
        .unwrap();
    }

    let events = app.resolve::<EventLog>().await;
    let workspace = WorkspaceScope::new(workspace_id);
    let actor = |on_behalf_of, run_id| MessageActor::Agent {
        workspace: &workspace,
        agent_id: "agent",
        on_behalf_of: Some(on_behalf_of),
        run_id: Some(run_id),
    };
    let blocked = post_message(
        &events,
        actor("admin", run_id),
        &channel,
        MessageDraft::new("concealed", None, &[]).unwrap(),
    )
    .await;
    assert!(blocked.is_err());
    let unbound = post_message(
        &events,
        actor("ada", foreign_run),
        &channel,
        MessageDraft::new("wrong run", None, &[]).unwrap(),
    )
    .await;
    assert!(unbound.is_err());
    let sent = post_message(
        &events,
        actor("ada", run_id),
        &channel,
        MessageDraft::new("from the runtime", None, &[]).unwrap(),
    )
    .await
    .unwrap();
    assert_eq!(sent.author_id, "agent");
    let retried = post_message(
        &events,
        actor("ada", run_id),
        &channel,
        MessageDraft::new("from the runtime", None, &[]).unwrap(),
    )
    .await
    .unwrap();
    assert_eq!(sent.id, retried.id);

    // The production runtime's read adapter uses the same delegation gate.
    let reader = ChatAccess::for_agent(&workspace, "agent", Some("ada"))
        .await
        .unwrap();
    assert_eq!(
        get_message(&reader, &channel, &sent.id).await.unwrap().id,
        sent.id
    );
    let hidden = ChatAccess::for_agent(&workspace, "agent", Some("admin"))
        .await
        .unwrap();
    assert!(get_message(&hidden, &channel, &sent.id).await.is_err());
}

#[laravel::test]
async fn viewer_read_state_checks_channel_access_and_preserves_other_members(app: Application) {
    let workspace_id = Uuid::new_v4();
    let foreign = Uuid::new_v4();
    for (actor, role) in [("ada", "member"), ("ben", "viewer"), ("cora", "viewer")] {
        actor_in_workspace(actor, workspace_id, role).await.unwrap();
    }
    actor_in_workspace("ada", foreign, "member").await.unwrap();
    let base = format!("/api/v1/workspaces/{workspace_id}/channels");
    let channel = acting(app.post(&base), "ada")
        .json(json!({"name":"Private", "type":"private", "member_ids":["ben"]}))
        .await;
    assert_response(CHANNELS, "post", 201, &channel);
    let channel = id(&channel);
    let path = format!("{base}/{channel}");
    let read = format!("{path}/read");
    let typing = format!("{path}/typing");
    laravel::db::query!(
        "UPDATE channel_members SET unread_count = 7, last_read_at = NULL
         WHERE channel_id = {channel}"
    )
    .update()
    .await
    .unwrap();

    // Both operations still conceal private channels and foreign workspaces.
    for parent in [
        path.clone(),
        format!("/api/v1/workspaces/{foreign}/channels/{channel}"),
    ] {
        let denied = acting(app.put(format!("{parent}/typing")), "cora")
            .json(json!({"is_typing":true}))
            .await;
        assert_response(TYPING, "put", 404, &denied);
        denied.assert_json_path("code", "not_found");
        let denied = acting(app.put(format!("{parent}/read")), "cora").await;
        assert_response(READ, "put", 404, &denied);
        denied.assert_json_path("code", "not_found");
    }

    let marked = acting(app.put(&read), "ben").await;
    assert_response(READ, "put", 204, &marked);
    for (actor, unread, marked) in [("ada", 7, false), ("ben", 0, true)] {
        let row = laravel::db::query!(
            "SELECT unread_count, last_read_at IS NOT NULL AS marked FROM channel_members
             WHERE channel_id = {channel} AND user_id = {actor}"
        )
        .select_one()
        .await;
        let row = row.unwrap().unwrap();
        assert_eq!(row.try_get::<i32>("unread_count").unwrap(), unread);
        assert_eq!(row.try_get::<bool>("marked").unwrap(), marked);
    }
    for is_typing in [true, false] {
        let published = acting(app.put(&typing), "ben")
            .json(json!({"is_typing":is_typing, "user_id":"ada"}))
            .await;
        assert_response(TYPING, "put", 204, &published);
    }
    let denied = acting(app.post(format!("{path}/messages")), "ben")
        .json(json!({"content":"Viewer probe"}))
        .await;
    assert_response(MESSAGES, "post", 403, &denied);
    denied.assert_json_path("code", "role_read_only");

    // Typing and read state remain outside the durable workspace event log.
    let count = laravel::db::query!(
        "SELECT count(*)::bigint FROM public.workspace_events WHERE workspace_id = {workspace_id}"
    )
    .scalar::<i64>()
    .await
    .unwrap();
    assert_eq!(count, Some(0));
}

#[laravel::test]
async fn response_tasks_and_approval_cards_follow_the_channel_policy(app: Application) {
    let workspace_id = Uuid::new_v4();
    actor_in_workspace("ada", workspace_id, "member")
        .await
        .unwrap();
    actor_in_workspace("admin", workspace_id, "admin")
        .await
        .unwrap();
    let base = format!("/api/v1/workspaces/{workspace_id}/channels");
    let channel = acting(app.post(&base), "ada")
        .json(json!({"name":"Private group", "type":"private"}))
        .await;
    assert_response(CHANNELS, "post", 201, &channel);
    let channel = id(&channel);
    let task = Uuid::new_v4();
    laravel::db::query!(
        "INSERT INTO public.tasks
            (id, title, source, status, requester_id, channel_id, workspace_id, created_at, updated_at)
         VALUES ({task}, 'Response', 'chat', 'pending', 'ada', {channel}, {workspace_id},
                 CURRENT_TIMESTAMP, CURRENT_TIMESTAMP)"
    ).insert().await.unwrap();
    laravel::db::query!(
        "INSERT INTO public.approval_requests
            (id, type, title, description, requester_id, channel_id, workspace_id, created_at)
         VALUES ('approval', 'action', 'Review', 'Confirm this action', 'ada', {channel},
                 {workspace_id}, CURRENT_TIMESTAMP)"
    )
    .insert()
    .await
    .unwrap();

    let parent = format!("{base}/{channel}");
    let tasks = format!("{parent}/response-tasks");
    let approvals = format!("{parent}/approval-cards");
    const TASKS: &str = "/workspaces/{workspace}/channels/{channel}/response-tasks";
    const APPROVALS: &str = "/workspaces/{workspace}/channels/{channel}/approval-cards";
    const CANCEL: &str = "/workspaces/{workspace}/channels/{channel}/response-tasks/{task}/cancel";

    let listed = acting(app.get(&tasks), "ada").await;
    assert_response(TASKS, "get", 200, &listed);
    assert_eq!(listed.json()["data"][0]["id"], task.to_string());
    let cards = acting(app.get(&approvals), "ada").await;
    assert_response(APPROVALS, "get", 200, &cards);
    assert_eq!(cards.json()["data"][0]["id"], "approval");
    assert_eq!(cards.json()["data"][0]["can_resolve"], false);

    let status_path = format!("/api/v1/workspaces/{workspace_id}/chat-status");
    let status = acting(
        app.get(format!("{status_path}?channel_id={channel}")),
        "ada",
    )
    .await;
    assert_response("/workspaces/{workspace}/chat-status", "get", 200, &status);
    assert_eq!(
        status.json()["conversation"]["last_run"]["id"],
        task.to_string()
    );
    assert_eq!(status.json()["pending_approvals"], 1);
    let hidden = acting(
        app.get(format!("{status_path}?channel_id={channel}")),
        "admin",
    )
    .await;
    assert_response("/workspaces/{workspace}/chat-status", "get", 404, &hidden);
    let snapshot = acting(app.get(&status_path), "admin").await;
    assert_response("/workspaces/{workspace}/chat-status", "get", 200, &snapshot);
    assert_eq!(snapshot.json()["pending_approvals"], 0);
    assert_eq!(snapshot.json()["messages_total"], 0);

    acting(app.get(&tasks), "admin").await.assert_status(404);
    acting(app.get(&approvals), "admin")
        .await
        .assert_status(404);
    let cancel = format!("{tasks}/{task}/cancel");
    acting(app.post(&cancel), "admin").await.assert_status(404);
    for _ in 0..2 {
        let response = acting(app.post(&cancel), "ada").await;
        assert_response(CANCEL, "post", 204, &response);
    }
    let status = laravel::db::query!("SELECT status FROM public.tasks WHERE id = {task}")
        .scalar::<String>()
        .await
        .unwrap();
    assert_eq!(status.as_deref(), Some("cancelled"));

    // An authorized approver sees the same decision affordance in a readable
    // group channel as in Work. Mere workspace membership hid the card above.
    let joined = acting(app.put(format!("{parent}/members/admin")), "ada").await;
    assert_response(MEMBERS, "put", 200, &joined);
    let cards = acting(app.get(&approvals), "admin").await;
    assert_response(APPROVALS, "get", 200, &cards);
    assert_eq!(cards.json()["data"][0]["can_resolve"], true);
}
