//! Exercise the directory and agent lifecycle through the shared OpenAPI contract.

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

const PEOPLE: &str = "/workspaces/{workspace}/people";
const PERSON: &str = "/workspaces/{workspace}/people/{person}";
const PRESENCE: &str = "/workspaces/{workspace}/people/me/presence";

fn acting(request: TestRequest, id: &str) -> TestRequest {
    request
        .with_session(app::testing::acting_as(id))
        .with_session(json!({"_token": "directory-xsrf"}))
        .header("x-xsrf-token", "directory-xsrf")
}

#[laravel::test]
async fn people_pages_and_heartbeats_are_membership_scoped(app: Application) {
    let workspace = Uuid::new_v4();
    let foreign = Uuid::new_v4();
    actor_in_workspace("ada", workspace, "member")
        .await
        .unwrap();
    actor_in_workspace("ben", workspace, "viewer")
        .await
        .unwrap();
    actor_in_workspace("secret", foreign, "member")
        .await
        .unwrap();
    let url = format!("/api/v1/workspaces/{workspace}/people");
    let page = acting(app.get(format!("{url}?limit=1")), "ben").await;
    assert_response(&page, "get", PEOPLE, 200);
    assert_eq!(page.json()["data"][0]["id"], "ada");
    let cursor = page.json()["meta"]["next_cursor"]
        .as_str()
        .unwrap()
        .to_owned();
    let next = acting(app.get(format!("{url}?limit=1&cursor={cursor}")), "ben").await;
    assert_response(&next, "get", PEOPLE, 200);
    assert_eq!(next.json()["data"][0]["id"], "ben");
    let prev = next.json()["meta"]["prev_cursor"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!(
        acting(app.get(format!("{url}?limit=1&cursor={prev}")), "ben")
            .await
            .json(),
        page.json()
    );
    assert_response(
        &acting(app.get(format!("{url}?cursor=junk")), "ben").await,
        "get",
        PEOPLE,
        422,
    );
    assert_response(
        &acting(app.get(format!("{url}/secret")), "ada").await,
        "get",
        PERSON,
        404,
    );
    assert_response(&app.get(&url).await, "get", PEOPLE, 401);

    let pulse = format!("{url}/me/presence");
    // A forged target is ignored. The heartbeat belongs to the viewer.
    assert_response(
        &acting(app.put(&pulse), "ben")
            .json(json!({"presence":"away", "person":"ada"}))
            .await,
        "put",
        PRESENCE,
        204,
    );
    let person = acting(app.get(format!("{url}/ben")), "ada").await;
    assert_response(&person, "get", PERSON, 200);
    assert_eq!(person.json()["presence"], "away");
    assert!(person.json()["last_seen_at"].is_string());
    let other = acting(app.get(format!("{url}/ada")), "ben").await;
    assert_response(&other, "get", PERSON, 200);
    assert_eq!(other.json()["presence"], "offline");

    let foreign_pulse = format!("/api/v1/workspaces/{foreign}/people/me/presence");
    let denied = acting(app.put(foreign_pulse), "ben")
        .json(json!({"presence":"online"}))
        .await;
    assert_response(&denied, "put", PRESENCE, 404).assert_json_path("code", "not_found");

    assert_response(
        &acting(app.put(&pulse), "ada")
            .json(json!({"presence":"unknown"}))
            .await,
        "put",
        PRESENCE,
        422,
    );
    for _ in 0..2 {
        assert_response(
            &acting(app.put(&pulse), "ada")
                .json(json!({"presence":"busy", "person":"ben"}))
                .await,
            "put",
            PRESENCE,
            204,
        );
    }
    let person = acting(app.get(format!("{url}/ada")), "ben").await;
    assert_response(&person, "get", PERSON, 200);
    assert_eq!(person.json()["presence"], "busy");
    assert!(person.json()["last_seen_at"].is_string());
    let other = acting(app.get(format!("{url}/ben")), "ada").await;
    assert_eq!(other.json()["presence"], "away");
}

const AGENTS: &str = "/workspaces/{workspace}/agents";
const AGENT: &str = "/workspaces/{workspace}/agents/{agent}";
const MODELS: &str = "/workspaces/{workspace}/agent-models";
const OVERVIEW: &str = "/workspaces/{workspace}/agents/{agent}/overview";
const FILES: &str = "/workspaces/{workspace}/agents/{agent}/identity-files";
const FILE: &str = "/workspaces/{workspace}/agents/{agent}/identity-files/{kind}";
const TOOLS: &str = "/workspaces/{workspace}/agents/{agent}/grants/tools";
const GRANTS: &str = "/workspaces/{workspace}/agents/{agent}/grants/{scope}";

#[laravel::test]
async fn agent_management_and_replay_use_current_policy_and_scoped_records(app: Application) {
    let workspace = Uuid::new_v4();
    let foreign = Uuid::new_v4();
    for (actor, role) in [
        ("admin", "admin"),
        ("manager", "member"),
        ("member", "member"),
        ("viewer", "viewer"),
    ] {
        actor_in_workspace(actor, workspace, role).await.unwrap();
    }
    actor_in_workspace("secret", foreign, "member")
        .await
        .unwrap();
    let overseas = Uuid::new_v4().to_string();
    let foreign_agent = Uuid::new_v4().to_string();
    laravel::db::query!(
        "INSERT INTO users (id, name, type, workspace_id) VALUES ({foreign_agent}, 'Foreign', 'agent', {foreign})"
    ).insert().await.unwrap();
    laravel::db::query!(
        "INSERT INTO channels (id, name, type, workspace_id) VALUES ({overseas}, 'Foreign', 'public', {foreign})"
    ).insert().await.unwrap();
    let base = format!("/api/v1/workspaces/{workspace}");
    let agents = format!("{base}/agents");
    let models = acting(app.get(format!("{base}/agent-models")), "manager").await;
    assert_response(&models, "get", MODELS, 200);
    let brain = models.json()["models"][0]["id"]
        .as_str()
        .expect("bundled no-auth model")
        .to_owned();
    let input = json!({"agent_type":"writer", "name":"New Agent", "brain":brain, "manager_id":"manager",
        "identity":{"identity":"- **Name**: Worker", "instructions":"Write clearly"}});
    let viewer_write = acting(app.post(&agents), "viewer")
        .header("idempotency-key", "viewer-provision")
        .json(input.clone())
        .await;
    assert_response(&viewer_write, "post", AGENTS, 403).assert_json_path("code", "role_read_only");
    assert_response(
        &acting(app.post(&agents), "admin").json(input.clone()).await,
        "post",
        AGENTS,
        422,
    );
    for brain in ["unknown:unknown", "ollama:not-in-the-catalog"] {
        let response = acting(app.post(&agents), "manager")
            .header("idempotency-key", "unknown")
            .json(json!({"agent_type":"writer", "name":"Invalid", "brain":brain}))
            .await;
        assert_response(&response, "post", AGENTS, 422);
        assert!(response.json()["errors"]["brain"].is_array());
    }

    let create = || acting(app.post(&agents), "admin").header("idempotency-key", "provision");
    let created = create().json(input.clone()).await;
    assert_response(&created, "post", AGENTS, 201);
    let id = created.json()["id"].as_str().unwrap().to_owned();
    let url = format!("{agents}/{id}");
    let dm = laravel::db::query!(
        "SELECT channel_id FROM direct_messages WHERE workspace_id = {workspace} AND ((user1_id = 'admin' AND user2_id = {id}) OR (user2_id = 'admin' AND user1_id = {id}))"
    ).select_one().await.unwrap();
    let dm_channel: String = dm
        .expect("provisioning created a real direct conversation")
        .try_get("channel_id")
        .unwrap();

    let avatar = created.json()["avatar_url"].as_str().unwrap().to_owned();
    let avatar = app.get(&avatar).await;
    avatar.assert_ok();
    assert_eq!(avatar.header("content-type"), Some("image/svg+xml"));
    assert!(avatar.text().starts_with("<svg "));

    for (path, template) in [
        (url.clone(), AGENT),
        (format!("{url}/overview"), OVERVIEW),
        (format!("{url}/identity-files"), FILES),
    ] {
        assert_response(
            &acting(app.get(&path), "viewer").await,
            "get",
            template,
            200,
        );
    }
    assert_response(
        &acting(app.get(format!("{agents}/{foreign_agent}")), "admin").await,
        "get",
        AGENT,
        404,
    );
    assert_response(
        &acting(app.get(&agents), "viewer").await,
        "get",
        AGENTS,
        200,
    );
    assert_eq!(
        acting(app.get(&agents), "viewer").await.json()["data"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    let overview = acting(app.get(format!("{url}/overview")), "manager").await;
    assert_eq!(overview.json()["identity"]["name"], "Worker");
    assert_eq!(overview.json()["manager"]["id"], "manager");
    let files = format!("{url}/identity-files");
    let shown = acting(app.get(&files), "manager").await;
    assert_eq!(shown.json()["files"].as_array().unwrap().len(), 3);
    let memory = format!("{files}/memory");
    for (actor, status) in [("member", 403), ("manager", 200)] {
        let response = acting(app.put(&memory), actor)
            .json(json!({"content":"Useful facts"}))
            .await;
        assert_response(&response, "put", FILE, status);
    }
    let edited = acting(app.patch(&url), "manager").json(json!({"name":"Renamed", "status":"working",
        "current_task":null, "sleeping_until":"2027-01-02T03:04:00.000Z", "sleeping_reason":"Review"})).await;
    assert_response(&edited, "patch", AGENT, 200);
    assert_eq!(edited.json()["status"], "working");
    assert_eq!(create().json(input.clone()).await.json(), created.json());
    let mut different = input.clone();
    different["name"] = json!("Another intent");
    assert_response(&create().json(different).await, "post", AGENTS, 409);

    // Management and grant gates are independent. Denials survive in the ledger.
    let tools = format!("{url}/grants/tools");
    assert_response(
        &acting(app.put(&tools), "manager")
            .json(json!({"grants":[]}))
            .await,
        "put",
        TOOLS,
        403,
    );
    assert_response(&acting(app.put(&tools), "admin").json(json!({"grants":[{"scope_key":"read_channel","permission":"deny","requires_approval":false}]})).await, "put", TOOLS, 204);
    let setup = format!("{url}/grants");
    for scope in [
        "channels",
        "document-folders",
        "file-folders",
        "integrations",
    ] {
        let response = acting(app.put(format!("{setup}/{scope}")), "admin")
            .json(json!({"keys":[]}))
            .await;
        assert_response(&response, "put", GRANTS, 204);
    }
    let response = acting(app.put(format!("{setup}/channels")), "admin")
        .json(json!({"keys":[overseas]}))
        .await;
    assert_response(&response, "put", GRANTS, 404);
    let reassigned = |actor| acting(app.patch(&url), actor).json(json!({"manager_id":"member"}));
    assert_response(&reassigned("manager").await, "patch", AGENT, 403);
    assert_response(&reassigned("admin").await, "patch", AGENT, 200);

    laravel::db::query!("UPDATE workspace_members SET role = 'member' WHERE workspace_id = {workspace} AND user_id = 'admin'")
        .update().await.unwrap();
    let replay = create().json(input).await;
    assert_response(&replay, "post", AGENTS, 403);
    assert_eq!(
        replay.json()["code"],
        "agent_manager_assignment_requires_admin"
    );
    let audit = laravel::db::query!(
        "SELECT action, effect FROM authorization_ledger_entries WHERE workspace_id = {workspace}
         AND action IN ('agent.grants.replace', 'agent.manager.reassign', 'agent.update_grants')"
    )
    .select()
    .await
    .unwrap();
    assert_eq!(
        audit
            .iter()
            .filter(|row| row.try_get::<String>("action").unwrap() == "agent.grants.replace")
            .count(),
        5
    );
    assert!(
        audit
            .iter()
            .any(|row| row.try_get::<String>("action").unwrap() == "agent.manager.reassign")
    );
    assert!(
        audit.iter().any(
            |row| row.try_get::<String>("action").unwrap() == "agent.update_grants"
                && row.try_get::<String>("effect").unwrap() == "deny"
        )
    );

    assert_response(
        &acting(app.delete(&url), "manager").await,
        "delete",
        AGENT,
        403,
    );
    // A retained authored message refuses deletion and rolls back the DM and identity cleanup.
    let message = Uuid::new_v4().to_string();
    laravel::db::query!(
        "INSERT INTO public.messages (id, author_id, channel_id, content, timestamp)
         VALUES ({message}, {id}, {dm_channel}, 'Retained history', now())"
    )
    .insert()
    .await
    .unwrap();
    assert_response(
        &acting(app.delete(&url), "member").await,
        "delete",
        AGENT,
        409,
    );
    assert_response(&acting(app.get(&files), "member").await, "get", FILES, 200);
    let retained =
        laravel::db::query!("SELECT id FROM direct_messages WHERE channel_id = {dm_channel}")
            .select_one()
            .await
            .unwrap();
    assert!(retained.is_some());
    laravel::db::query!("DELETE FROM public.messages WHERE id = {message}")
        .delete()
        .await
        .unwrap();
    assert_response(
        &acting(app.delete(&url), "member").await,
        "delete",
        AGENT,
        204,
    );
    assert_response(&acting(app.get(&url), "member").await, "get", AGENT, 404);
    let events = laravel::db::query!(
        "SELECT type AS event_type FROM workspace_events WHERE workspace_id = {workspace} AND subject = {id}"
    ).select().await.unwrap();
    assert_eq!(
        events
            .iter()
            .filter(|row| row.try_get::<String>("event_type").unwrap() == "agent.updated")
            .count(),
        10
    );
    assert!(
        events
            .iter()
            .any(|row| row.try_get::<String>("event_type").unwrap() == "agent.status.updated")
    );
}
