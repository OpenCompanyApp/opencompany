//! Exercise the directory and agent lifecycle through the shared OpenAPI contract.

use laravel::{
    foundation::Application,
    testing::{MakesHttpRequests, TestRequest},
};
use serde_json::{Value, json};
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

/// Offer a model that needs no key or network access.
async fn enable_ollama(app: &Application, base: &str) {
    acting(app.patch(format!("{base}/ai-providers/ollama")), "admin")
        .json(json!({"enabled":true}))
        .await
        .assert_status(200);
}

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
    let ollama = async || {
        let models = acting(app.get(format!("{base}/agent-models")), "manager").await;
        assert_response(&models, "get", MODELS, 200);
        models.json()["models"]
            .as_array()
            .unwrap()
            .iter()
            .find(|model| model["provider"] == "ollama")
            .map(|model| model["id"].as_str().unwrap().to_owned())
    };
    // A local model server is offered only after an admin turns it on.
    assert_eq!(ollama().await, None);
    enable_ollama(&app, &base).await;
    let brain = ollama().await.expect("bundled no-auth model");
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

    for (path, template) in [(url.clone(), AGENT), (format!("{url}/overview"), OVERVIEW)] {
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
    let docs = async || {
        let overview = acting(app.get(format!("{url}/overview")), "admin").await;
        assert_response(&overview, "get", OVERVIEW, 200)
            .assert_json_path("vfs_policy.interface_enabled", true);
        overview.json()["vfs_policy"]["rows"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["path"] == "/docs")
            .cloned()
            .unwrap()
    };
    let free = docs().await;
    assert_eq!(free["actions"], json!(["read", "create", "edit", "delete"]));
    assert_eq!(free["status"], "enabled");
    let rule = |tool, permission, asks| json!({"scope_key":tool, "permission":permission, "requires_approval":asks});
    assert_response(
        &acting(app.put(&tools), "admin")
            .json(json!({"grants":[
                rule("read_channel", "deny", false),
                rule("delete_document", "deny", false),
                rule("create_document", "allow", true),
            ]}))
            .await,
        "put",
        TOOLS,
        204,
    );
    // The settings page reports the same grants that a run is checked against.
    let limited = docs().await;
    assert_eq!(limited["actions"], json!(["read", "create", "edit"]));
    assert_eq!(limited["approval"], "To create");
    assert_eq!(limited["status"], "limited");
    assert_eq!(limited["reason"], "An admin rule denies: delete.");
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

const DOCUMENTS: &str = "/workspaces/{workspace}/documents";
const DOCUMENT: &str = "/workspaces/{workspace}/documents/{document}";
const DOCUMENT_SEARCH: &str = "/workspaces/{workspace}/documents/search";
const COMMENTS: &str = "/workspaces/{workspace}/documents/{document}/comments";
const VERSIONS: &str = "/workspaces/{workspace}/documents/{document}/versions";
const VERSION: &str = "/workspaces/{workspace}/documents/{document}/versions/{version}";
const ATTACHMENTS: &str = "/workspaces/{workspace}/documents/{document}/attachments";
const ATTACHMENT: &str = "/workspaces/{workspace}/documents/{document}/attachments/{attachment}";
const PALETTE: &str = "/workspaces/{workspace}/search";

/// The settings page sends back the whole rule set, so everything the server
/// stored has to be on it. A lost denial would quietly give a tool back.
#[laravel::test]
async fn saving_one_tool_rule_keeps_every_other_rule(app: Application) {
    let workspace = Uuid::new_v4();
    actor_in_workspace("admin", workspace, "admin")
        .await
        .unwrap();
    let agent = Uuid::new_v4().to_string();
    laravel::db::query!(
        "INSERT INTO users (id, name, type, workspace_id) VALUES ({agent}, 'Clerk', 'agent', {workspace})"
    )
    .insert()
    .await
    .unwrap();
    laravel::db::query!(
        "UPDATE workspaces SET governance_preset = 'company' WHERE id = {workspace}"
    )
    .update()
    .await
    .unwrap();
    let url = format!("/api/v1/workspaces/{workspace}/agents/{agent}");
    let overview = async || {
        let overview = acting(app.get(format!("{url}/overview")), "admin").await;
        assert_response(&overview, "get", OVERVIEW, 200);
        overview.json()
    };
    let save = async |grants: &[Value]| {
        let saved = acting(app.put(format!("{url}/grants/tools")), "admin")
            .json(json!({"grants": grants}))
            .await;
        assert_response(&saved, "put", TOOLS, 204);
    };
    let tool = |overview: &Value, id: &str| {
        let listed = overview["tools"].as_array().unwrap();
        let mut found = listed.iter().filter(|tool| tool["id"] == id);
        let tool = found.next().unwrap_or_else(|| panic!("{id} is missing"));
        assert!(found.next().is_none(), "{id} is listed twice");
        tool.clone()
    };
    let docs = |overview: &Value| {
        let rows = overview["vfs_policy"]["rows"].as_array().unwrap();
        rows.iter()
            .find(|row| row["path"] == "/docs")
            .unwrap()
            .clone()
    };
    // What the page sends: the stored rules and nothing for the other tools.
    let rules = |overview: &Value| {
        let tools = overview["tools"].as_array().unwrap();
        tools
            .iter()
            .filter(|tool| !tool["rule"].is_null())
            .map(|tool| {
                json!({
                    "scope_key": tool["id"], "permission": tool["rule"]["permission"],
                    "requires_approval": tool["rule"]["requires_approval"],
                })
            })
            .collect::<Vec<_>>()
    };

    let fresh = overview().await;
    assert!(rules(&fresh).is_empty());
    for (area, tools) in [
        ("Chat", &["read_channel", "send_message"][..]),
        ("Memory", &["recall_memory", "save_memory"]),
        ("Code", &["code_exec"]),
        (
            "Shared tools",
            &["vfs_exec", "vfs_read", "vfs_write", "vfs_patch", "vfs_rm"],
        ),
        ("Agents", &["update_agent_identity_file"]),
        (
            "Documents",
            &[
                "search_documents",
                "create_document",
                "update_document",
                "delete_document",
            ],
        ),
        ("Files", &["delete_file"]),
        (
            "Lists",
            &["create_list_item", "update_list_item", "delete_list_item"],
        ),
        ("Routines", &["get_routine"]),
        (
            "Tables",
            &["add_table_row", "update_table_row", "delete_table_row"],
        ),
    ] {
        let groups = fresh["tool_groups"].as_array().unwrap();
        assert!(groups.iter().any(|group| group["name"] == area), "{area}");
        for id in tools {
            assert_eq!(tool(&fresh, id)["app"], area, "{id}");
        }
    }
    // The Company preset asks before a delete. That is an outcome, not a rule.
    let delete = tool(&fresh, "delete_document");
    assert_eq!(delete["enabled"], true);
    assert_eq!(delete["requires_approval"], true);
    assert_eq!(docs(&fresh)["approval"], "To delete");

    let grant = |id: &str, permission: &str, asks: bool| json!({"scope_key": id, "permission": permission, "requires_approval": asks});
    let denied = grant("delete_document", "deny", false);
    let retired = grant("retired_tool", "allow", true);
    save(&[denied.clone(), retired.clone()]).await;
    let stored = overview().await;
    assert_eq!(tool(&stored, "delete_document")["enabled"], false);
    assert_eq!(tool(&stored, "retired_tool")["app"], "Other rules");

    let mut page = rules(&stored);
    page.push(grant("send_message", "allow", true));
    save(&page).await;
    let kept = overview().await;
    let mut expected = vec![denied, retired, grant("send_message", "allow", true)];
    let mut actual = rules(&kept);
    for rules in [&mut expected, &mut actual] {
        rules.sort_by_key(|rule| rule["scope_key"].as_str().unwrap().to_owned());
    }
    assert_eq!(actual, expected);
    assert_eq!(tool(&kept, "send_message")["requires_approval"], true);
    assert_eq!(
        docs(&kept)["actions"],
        json!(["read", "create", "edit"]),
        "the path list follows the same rules"
    );

    // A shared tool decides for the areas behind it, in both lists.
    save(&[grant("vfs_write", "deny", false)]).await;
    let closed = overview().await;
    let create = tool(&closed, "create_document");
    assert_eq!(
        (&create["rule"], &create["enabled"]),
        (&json!(null), &json!(false))
    );
    assert_eq!(docs(&closed)["actions"], json!(["read"]));
}

/// The IDs on the first page of a collection.
fn ids(response: &laravel::testing::TestResponse) -> Vec<String> {
    response.json()["data"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| row["id"].as_str().unwrap().to_owned())
        .collect()
}

/// An agent's identity and memory belong to its manager and the workspace
/// admins, whichever endpoint serves them. Documents conceal them from others.
#[laravel::test]
async fn identity_and_memory_are_limited_to_the_manager_and_admins(app: Application) {
    let workspace = Uuid::new_v4();
    let foreign = Uuid::new_v4();
    for (actor, role) in [
        ("admin", "admin"),
        ("manager", "member"),
        ("member", "member"),
        ("approver", "approver"),
        ("viewer", "viewer"),
    ] {
        actor_in_workspace(actor, workspace, role).await.unwrap();
    }
    actor_in_workspace("outsider", foreign, "admin")
        .await
        .unwrap();
    let base = format!("/api/v1/workspaces/{workspace}");
    let agents = format!("{base}/agents");
    enable_ollama(&app, &base).await;
    let brain = acting(app.get(format!("{base}/agent-models")), "admin")
        .await
        .json()["models"][0]["id"]
        .clone();
    let mut created = Vec::new();
    for (name, manager) in [("Scribe", "manager"), ("Clerk", "admin")] {
        let response = acting(app.post(&agents), "admin")
            .header("idempotency-key", name)
            .json(json!({
                "agent_type": "writer", "name": name, "brain": brain, "manager_id": manager,
                "identity": {
                    "identity": format!("- **Name**: {name} the lighthouse keeper\n- **Vibe**: lighthouse"),
                    "instructions": "Keep the lighthouse lit",
                    "memory": "The lighthouse key is under the mat",
                },
            }))
            .await;
        assert_response(&response, "post", AGENTS, 201);
        created.push((
            response.json()["id"].as_str().unwrap().to_owned(),
            response.json()["docs_folder_id"]
                .as_str()
                .unwrap()
                .to_owned(),
        ));
    }
    let (agent, folder) = created.remove(0);
    let (_, other_folder) = created.remove(0);
    let agent_url = format!("{agents}/{agent}");
    let files_url = format!("{agent_url}/identity-files");
    let documents = format!("{base}/documents");
    let files = acting(app.get(&files_url), "manager").await;
    assert_response(&files, "get", FILES, 200);
    let protected = files.json()["files"]
        .as_array()
        .unwrap()
        .iter()
        .map(|file| file["id"].as_str().unwrap().to_owned())
        .collect::<Vec<_>>();
    assert_eq!(protected.len(), 3);

    // Children of a protected document, and a memory file from an older
    // installation that never carried the system flag.
    let memory = protected[2].clone();
    let imported = Uuid::new_v4().to_string();
    let comment = Uuid::new_v4().to_string();
    let version = Uuid::new_v4().to_string();
    let attachment = Uuid::new_v4().to_string();
    laravel::db::query!(
        "INSERT INTO documents (id, workspace_id, title, content, author_id, parent_id)
         SELECT {imported}, workspace_id, 'lighthouse.md', 'An imported lighthouse topic', {agent}, parent_id
           FROM documents WHERE id = {memory}"
    )
    .insert()
    .await
    .unwrap();
    laravel::db::query!(
        "INSERT INTO document_comments (id, document_id, author_id, content)
         VALUES ({comment}, {memory}, 'member', 'Written while the file was visible')"
    )
    .insert()
    .await
    .unwrap();
    laravel::db::query!(
        "INSERT INTO document_versions (id, document_id, title, content, content_format, author_id, version_number)
         VALUES ({version}, {memory}, 'MEMORY.md', 'An older lighthouse key', 'markdown', {agent}, 1)"
    )
    .insert()
    .await
    .unwrap();
    let stored = format!("{workspace}/document-attachments/plan.txt");
    laravel::db::query!(
        "INSERT INTO document_attachments (id, document_id, filename, original_name, mime_type, size, url, uploaded_by_id)
         VALUES ({attachment}, {memory}, 'plan.txt', 'plan.txt', 'text/plain', 4, {stored}, {agent})"
    )
    .insert()
    .await
    .unwrap();
    let document = format!("{documents}/{memory}");
    let search = format!("{documents}/search?query=lighthouse");
    let palette = format!("{base}/search?type=documents&q=MEMORY");

    for actor in ["admin", "manager"] {
        assert_response(&acting(app.get(&files_url), actor).await, "get", FILES, 200);
        let overview = acting(app.get(format!("{agent_url}/overview")), actor).await;
        assert_response(&overview, "get", OVERVIEW, 200)
            .assert_json_path("identity.description", "lighthouse");
        let listed = acting(app.get(format!("{documents}?limit=100")), actor).await;
        assert_response(&listed, "get", DOCUMENTS, 200);
        let listed = ids(&listed);
        for id in protected.iter().chain([&folder, &imported]) {
            assert!(listed.contains(id), "{actor}");
        }
        // The shared folder keeps the manager's tree connected. Another
        // agent's folder stays with its own manager and the admins.
        assert_eq!(listed.contains(&other_folder), actor == "admin");
        let hits = acting(app.get(&search), actor).await;
        assert_response(&hits, "get", DOCUMENT_SEARCH, 200);
        assert!(ids(&hits).contains(&memory) && ids(&hits).contains(&imported));
        let hits = acting(app.get(&palette), actor).await;
        assert_response(&hits, "get", PALETTE, 200);
        assert!(ids(&hits).contains(&memory));
        for (path, template) in [
            (document.clone(), DOCUMENT),
            (format!("{documents}/{imported}"), DOCUMENT),
            (format!("{document}/comments"), COMMENTS),
            (format!("{document}/versions"), VERSIONS),
            (format!("{document}/versions/{version}"), VERSION),
            (format!("{document}/attachments"), ATTACHMENTS),
            (format!("{document}/attachments/{attachment}"), ATTACHMENT),
        ] {
            assert_response(&acting(app.get(&path), actor).await, "get", template, 200);
        }
        // Visibility never makes the files editable through Docs.
        let write = acting(app.patch(&document), actor)
            .json(json!({"title": "Renamed"}))
            .await;
        assert_response(&write, "patch", DOCUMENT, 403).assert_json_path("code", "system_document");
    }

    for actor in ["member", "approver", "viewer"] {
        let refused = acting(app.get(&files_url), actor).await;
        assert_response(&refused, "get", FILES, 403)
            .assert_json_path("code", "agent_manager_required");
        let overview = acting(app.get(format!("{agent_url}/overview")), actor).await;
        assert_response(&overview, "get", OVERVIEW, 200)
            .assert_json_path("identity.name", "Scribe")
            .assert_json_path("identity.description", "");
        assert!(!overview.text().contains("lighthouse"));
        for (path, template) in [
            (format!("{documents}?limit=100"), DOCUMENTS),
            (search.clone(), DOCUMENT_SEARCH),
            (palette.clone(), PALETTE),
        ] {
            let page = acting(app.get(&path), actor).await;
            assert_response(&page, "get", template, 200);
            assert!(ids(&page).is_empty(), "{actor}: {path}");
        }
        for (path, template) in [
            (format!("{documents}?parent_id={folder}"), DOCUMENTS),
            (document.clone(), DOCUMENT),
            (format!("{documents}/{imported}"), DOCUMENT),
            (format!("{document}/comments"), COMMENTS),
            (format!("{document}/versions"), VERSIONS),
            (format!("{document}/versions/{version}"), VERSION),
            (format!("{document}/attachments"), ATTACHMENTS),
            (format!("{document}/attachments/{attachment}"), ATTACHMENT),
        ] {
            let response = acting(app.get(&path), actor).await;
            assert_response(&response, "get", template, 404).assert_json_path("code", "not_found");
        }
        // A viewer's write is refused before any lookup, so a hidden document
        // and one that never existed give the same answer to everyone.
        let refusal = if actor == "viewer" { 403 } else { 404 };
        let missing = format!("{documents}/{}", Uuid::new_v4());
        let mut answers = Vec::new();
        for target in [&document, &missing] {
            let comment = acting(app.post(format!("{target}/comments")), actor)
                .json(json!({"content": "Still here?"}))
                .await;
            assert_response(&comment, "post", COMMENTS, refusal);
            let rename = acting(app.patch(target), actor)
                .json(json!({"title": "Renamed"}))
                .await;
            assert_response(&rename, "patch", DOCUMENT, refusal);
            answers.push([comment.json(), rename.json()]);
        }
        assert_eq!(answers[0], answers[1], "{actor}");
    }
    // Another workspace's admin learns nothing about either resource.
    for (path, template) in [(&files_url, FILES), (&document, DOCUMENT)] {
        assert_response(
            &acting(app.get(path), "outsider").await,
            "get",
            template,
            404,
        );
    }
    let denials = laravel::db::query!(
        "SELECT count(*) AS total FROM authorization_ledger_entries
          WHERE workspace_id = {workspace} AND action = 'agent.read_identity' AND effect = 'deny'"
    )
    .select_one()
    .await
    .unwrap()
    .unwrap();
    assert_eq!(denials.try_get::<i64>("total").unwrap(), 3);

    // Access follows the current manager.
    let moved = acting(app.patch(&agent_url), "admin")
        .json(json!({"manager_id": "member"}))
        .await;
    assert_response(&moved, "patch", AGENT, 200);
    for (actor, files_status, document_status) in [("member", 200, 200), ("manager", 403, 404)] {
        let response = acting(app.get(&files_url), actor).await;
        assert_response(&response, "get", FILES, files_status);
        let response = acting(app.get(&document), actor).await;
        assert_response(&response, "get", DOCUMENT, document_status);
    }
}
