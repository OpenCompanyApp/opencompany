//! Exercise workspace administration through the same HTTP boundary as the SPA.

use laravel::{
    http::Method,
    str::Uuid,
    testing::{TestRequest, TestResponse, prelude::*},
};
use serde_json::{Value, json};

#[path = "support/identity.rs"]
mod identity;
#[path = "support/openapi.rs"]
mod openapi;

struct Browser {
    app: Application,
    session: TestResponse,
    workspace: String,
}

impl Browser {
    async fn owner(app: Application) -> Self {
        let csrf = app.get("/api/v1/auth/csrf").await;
        let session = app
            .post("/api/v1/setup")
            .with_cookies_from(&csrf)
            .header("x-xsrf-token", csrf.cookie("XSRF-TOKEN").unwrap())
            .json(json!({
                "name":"Ada", "email":"ada@example.test", "workspace_name":"Office",
                "password":"test-password", "password_confirmation":"test-password"
            }))
            .await;
        session.assert_status(201);
        let workspace = session.json()["workspace"]["id"]
            .as_str()
            .unwrap()
            .to_owned();
        Self {
            app,
            session,
            workspace,
        }
    }

    fn request(&self, method: &str, path: &str, key: &str) -> TestRequest {
        self.app
            .request(
                method.to_uppercase().parse::<Method>().unwrap(),
                format!("/api/v1/workspaces/{}{path}", self.workspace),
            )
            .with_cookies_from(&self.session)
            .header("x-xsrf-token", self.session.cookie("XSRF-TOKEN").unwrap())
            .header("idempotency-key", key)
    }

    async fn call(
        &self,
        method: &str,
        path: &str,
        template: &str,
        status: u16,
        body: Value,
        key: &str,
    ) -> Value {
        let response = self.request(method, path, key).json(body).await;
        openapi::assert_response(
            &response,
            method,
            &format!("/workspaces/{{workspace}}{template}"),
            status,
        );
        if status == 204 {
            Value::Null
        } else {
            response.json()
        }
    }

    async fn get(&self, path: &str, template: &str) -> Value {
        self.call("get", path, template, 200, Value::Null, "").await
    }
}

#[laravel::test]
async fn administration_conceals_foreign_workspaces_and_denies_viewer_writes(app: Application) {
    // All operations, including commands and nested grants, use the same path tenant.
    let api = Browser::owner(app).await;
    let foreign = Uuid::new_v4().to_string();
    let target = Uuid::new_v4().to_string();
    let csrf = api.app.get("/api/v1/auth/csrf").await;
    let operations = openapi::operations(&["Workspace administration"]);
    assert_eq!(operations.len(), 20);
    for &(method, path) in &operations {
        let endpoint = format!("/api/v1{}", concrete(path, &foreign, &target));
        let verb = method.to_uppercase().parse::<Method>().unwrap();
        let response = api
            .app
            .request(verb.clone(), &endpoint)
            .with_cookies_from(&csrf)
            .header("x-xsrf-token", csrf.cookie("XSRF-TOKEN").unwrap())
            .await;
        openapi::assert_response(&response, method, path, 401);
        let response = api
            .app
            .request(verb, &endpoint)
            .with_cookies_from(&api.session)
            .header("x-xsrf-token", api.session.cookie("XSRF-TOKEN").unwrap())
            .await;
        openapi::assert_response(&response, method, path, 404);
        assert_eq!(
            response.json(),
            json!({"code":"not_found", "message":"Not found."})
        );
    }

    let actor = api.session.json()["me"]["user"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let workspace = Uuid::parse_str(&api.workspace).unwrap();
    // Demoting the fixture in storage makes the same session take the viewer path.
    laravel::db::query!("UPDATE workspaces SET owner_id = NULL WHERE id = {workspace}")
        .statement()
        .await
        .unwrap();
    laravel::db::query!("UPDATE workspace_members SET role = 'viewer' WHERE workspace_id = {workspace} AND user_id = {actor}")
        .statement().await.unwrap();
    for (method, path) in operations
        .into_iter()
        .filter(|(method, _)| *method != "get")
    {
        let endpoint = format!("/api/v1{}", concrete(path, &api.workspace, &target));
        let verb = method.to_uppercase().parse::<Method>().unwrap();
        let response = api
            .app
            .request(verb, &endpoint)
            .with_cookies_from(&api.session)
            .header("x-xsrf-token", api.session.cookie("XSRF-TOKEN").unwrap())
            .await;
        openapi::assert_response(&response, method, path, 403);
        assert_eq!(response.json()["code"], "role_read_only");
    }
}

fn concrete(path: &str, workspace: &str, target: &str) -> String {
    path.replace("{workspace}", workspace)
        .replace("{command}", "pause-agents")
        .replace("{member}", target)
        .replace("{invitation}", target)
        .replace("{agent}", target)
        .replace("{grant}", target)
        .replace("{disk}", target)
}

/// A preset only changes defaults. What someone allowed, denied or revoked by
/// hand stays as it was, whichever way the workspace switches.
#[laravel::test]
async fn every_preset_switch_keeps_explicit_grants(app: Application) {
    let api = Browser::owner(app).await;
    let workspace = Uuid::parse_str(&api.workspace).unwrap();
    laravel::db::query!(
        "INSERT INTO users (id, name, type, status, workspace_id)
         VALUES ('scribe', 'Scribe', 'agent', 'idle', {workspace})"
    )
    .insert()
    .await
    .unwrap();
    laravel::db::query!(
        "INSERT INTO agent_permissions (id, agent_id, scope_type, scope_key, permission, requires_approval)
         VALUES ('allowed', 'scribe', 'tool', 'web_search', 'allow', false),
                ('asks', 'scribe', 'tool', 'update_document', 'allow', true),
                ('denied', 'scribe', 'tool', 'send_message', 'deny', false)"
    )
    .insert()
    .await
    .unwrap();
    laravel::db::query!(
        "INSERT INTO policy_grants (id, workspace_id, agent_id, tool_slug, scope, created_at, expires_at, revoked_at)
         VALUES (gen_random_uuid(), {workspace}, 'scribe', 'web_search', 'always', now(), NULL, NULL),
                (gen_random_uuid(), {workspace}, 'scribe', 'update_document', 'always', now(), now() + interval '1 day', NULL),
                (gen_random_uuid(), {workspace}, 'scribe', 'send_message', 'always', now(), NULL, now())"
    )
    .insert()
    .await
    .unwrap();
    let explicit = async || {
        laravel::db::query!(
            "SELECT concat(
                (SELECT json_agg(p ORDER BY p.id) FROM agent_permissions p WHERE p.agent_id = 'scribe'),
                (SELECT json_agg(g ORDER BY g.id) FROM policy_grants g WHERE g.workspace_id = {workspace}))"
        )
        .scalar::<String>()
        .await
        .unwrap()
        .unwrap()
    };
    let before = explicit().await;

    // This path takes each of the six directions once.
    let settings = "/settings/workspace";
    for preset in [
        "personal", "team", "company", "personal", "company", "team", "personal",
    ] {
        let saved = api
            .call(
                "patch",
                settings,
                settings,
                200,
                json!({"governance_preset":preset}),
                "",
            )
            .await;
        assert_eq!(saved["preset"], preset);
        assert_eq!(explicit().await, before, "{preset}");
    }
}

#[laravel::test]
async fn roster_invitation_preset_and_audit_follow_the_workspace_contract(app: Application) {
    let api = Browser::owner(app).await;
    let workspace = Uuid::parse_str(&api.workspace).unwrap();
    let foreign = Uuid::new_v4();
    identity::actor_in_workspace("colleague", workspace, "member")
        .await
        .unwrap();
    // The target exists but its owner is a different tenant.
    identity::actor_in_workspace("other", foreign, "member")
        .await
        .unwrap();
    let other =
        laravel::db::query!("SELECT id FROM workspace_members WHERE workspace_id = {foreign}")
            .scalar::<Uuid>()
            .await
            .unwrap()
            .unwrap();
    let foreign_path = format!("/members/{other}");
    api.call(
        "get",
        &foreign_path,
        "/members/{member}",
        404,
        Value::Null,
        "",
    )
    .await;

    let first = api.get("/members?limit=1", "/members").await;
    let cursor = first["meta"]["next_cursor"].as_str().unwrap();
    let second = api
        .get(&format!("/members?limit=1&cursor={cursor}"), "/members")
        .await;
    let previous = second["meta"]["prev_cursor"].as_str().unwrap();
    assert_eq!(
        api.get(&format!("/members?limit=1&cursor={previous}"), "/members")
            .await,
        first
    );
    let list = api.get("/members", "/members").await;
    let members = list["data"].as_array().unwrap();
    let owner = members.iter().find(|row| row["role"] == "owner").unwrap()["id"]
        .as_str()
        .unwrap();
    let colleague = members
        .iter()
        .find(|row| row["user_id"] == "colleague")
        .unwrap()["id"]
        .as_str()
        .unwrap();
    let path = "/members/{member}";
    let target = format!("/members/{colleague}");
    assert_eq!(api.get(&target, path).await["role"], "member");
    assert_eq!(
        api.call("patch", &target, path, 200, json!({"role":"viewer"}), "")
            .await["role"],
        "viewer"
    );
    assert_eq!(
        api.call(
            "delete",
            &format!("/members/{owner}"),
            path,
            403,
            Value::Null,
            ""
        )
        .await["code"],
        "owner_protected"
    );

    let preset = "/settings/workspace";
    assert_eq!(api.get(preset, preset).await["preset"], "team");
    assert_eq!(
        api.call(
            "patch",
            preset,
            preset,
            200,
            json!({"governance_preset":"company"}),
            ""
        )
        .await["preset"],
        "company"
    );
    api.call("delete", &target, path, 204, Value::Null, "")
        .await;
    let reset = api
        .call(
            "patch",
            preset,
            preset,
            200,
            json!({"governance_preset":null}),
            "",
        )
        .await;
    assert_eq!(reset["preset"], "personal");
    assert!(reset["governance_preset"].is_null());
    let events = laravel::db::query!(
        "SELECT count(*) FROM workspace_events WHERE workspace_id = {workspace}
        AND type = 'workspace.governance_preset_changed'"
    )
    .scalar::<i64>()
    .await
    .unwrap();
    assert_eq!(events, Some(2));

    let path = "/invitations";
    let input = json!({"email":"NEW@example.test","role":"approver"});
    let created = api
        .call("post", path, path, 201, input.clone(), "invitation")
        .await;
    assert_eq!(
        api.call("post", path, path, 201, input.clone(), "invitation")
            .await,
        created
    );
    api.call("post", path, path, 409, input, "different-intent")
        .await;
    let token = created["acceptance_url"]
        .as_str()
        .unwrap()
        .rsplit('/')
        .next()
        .unwrap();
    let public = api.app.get(format!("/api/v1/invitations/{token}")).await;
    public.assert_ok();
    assert_eq!(public.json()["expires_at"], created["expires_at"]);
    let ledger = "/authorization-ledger";
    let pending = api.get(path, path).await;
    assert_eq!(pending["data"][0]["email"], "new@example.test");
    assert!(pending["data"][0].get("acceptance_url").is_none());
    assert!(!api.get(ledger, ledger).await.to_string().contains(token));
    let bodies = laravel::db::query!(
        "SELECT body::text FROM api_request_replays WHERE workspace_id = {workspace}"
    )
    .scalar::<String>()
    .await
    .unwrap()
    .unwrap();
    assert!(!bodies.contains(token));
    let id = created["id"].as_str().unwrap();
    api.call(
        "delete",
        &format!("{path}/{id}"),
        "/invitations/{invitation}",
        204,
        Value::Null,
        "",
    )
    .await;
    api.app
        .get(format!("/api/v1/invitations/{token}"))
        .await
        .assert_status(404);

    let query = format!("{ledger}?kind=security_change&action=member.*&limit=1");
    assert!(
        api.get(&query, ledger).await["meta"]["has_more"]
            .as_bool()
            .unwrap()
    );
    api.call(
        "get",
        &format!("{ledger}?since=yesterday"),
        ledger,
        422,
        Value::Null,
        "",
    )
    .await;
    let integrity = "/authorization-ledger/integrity";
    assert_eq!(api.get(integrity, integrity).await["ok"], true);
    laravel::db::query!(
        "UPDATE authorization_ledger_entries SET reason = 'tampered'
        WHERE workspace_id = {workspace} AND sequence = 1"
    )
    .statement()
    .await
    .unwrap();
    assert_eq!(
        api.get(integrity, integrity).await,
        json!({"ok":false,"checked":0,"broken_at":1})
    );
}

#[laravel::test]
async fn settings_commands_grants_and_disk_configuration_keep_their_own_boundaries(
    app: Application,
) {
    let api = Browser::owner(app).await;
    let workspace = Uuid::parse_str(&api.workspace).unwrap();
    let foreign = Uuid::new_v4();
    identity::actor_in_workspace("other", foreign, "admin")
        .await
        .unwrap();
    let actor = api.session.json()["me"]["user"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    laravel::db::query!(
        "INSERT INTO users (id,name,type,workspace_id,status)
        VALUES ('settings-agent','Settings agent','agent',{workspace},'idle'),
               ('foreign-agent','Foreign agent','agent',{foreign},'idle')"
    )
    .statement()
    .await
    .unwrap();
    laravel::db::query!(
        "INSERT INTO workspace_disks (id,workspace_id,name,driver)
        VALUES ('fixture-disk',{workspace},'Local disk','local'),
               ('foreign-disk',{foreign},'Foreign disk','local')"
    )
    .statement()
    .await
    .unwrap();

    let settings = "/settings";
    let before = api.get(settings, settings).await;
    assert!(
        before["web_providers"]["fetch"]
            .as_array()
            .unwrap()
            .contains(&json!("direct"))
    );
    let invalid = api
        .call(
            "patch",
            settings,
            settings,
            422,
            json!({"agents":{"auto_spawn":"false"},
        "organization":{"org_timezone":"not-a-timezone"}}),
            "",
        )
        .await;
    assert!(invalid["errors"]["agents.auto_spawn"].is_array());
    assert!(invalid["errors"]["organization.org_timezone"].is_array());
    let pass = api.call("patch", settings, settings, 200, json!({
        "organization":{"org_name":"Acme","org_email":"admin@example.test"},
        "policies":{"action_policies":[{"id":"policy","name":"Policy","pattern":"read:*","level":"require_approval","cost_threshold":3}]},
        "web":{"web_country":"BE"}
    }), "").await;
    assert_eq!(
        pass["policies"]["action_policies"][0]["cost_threshold"],
        3.0
    );
    let cleared = api
        .call(
            "patch",
            settings,
            settings,
            200,
            json!({
                "organization":{"org_email":null}, "web":{"web_country":null}
            }),
            "",
        )
        .await;
    assert_eq!(
        cleared["organization"],
        json!({"org_name":"Acme","org_email":"","org_timezone":"UTC"})
    );
    assert!(cleared["web"]["web_country"].is_null());

    let diagnostics = "/settings/diagnostics";
    let result = api.get(diagnostics, diagnostics).await;
    assert_eq!(result["logs_scope"], "hidden");
    assert_eq!(result["logs"], json!([]));
    let command = "/settings/commands/{command}";
    let pause = "/settings/commands/pause-agents";
    let message = api
        .call("post", pause, command, 200, Value::Null, "pause")
        .await;
    assert_eq!(
        api.call("post", pause, command, 200, Value::Null, "pause")
            .await,
        message
    );
    let local_state = laravel::db::query!("SELECT status FROM users WHERE id = 'settings-agent'")
        .scalar::<String>()
        .await
        .unwrap();
    let foreign_state = laravel::db::query!("SELECT status FROM users WHERE id = 'foreign-agent'")
        .scalar::<String>()
        .await
        .unwrap();
    assert_eq!(local_state.as_deref(), Some("paused"));
    assert_eq!(foreign_state.as_deref(), Some("idle"));
    let owner_only = "/settings/commands/clear-conversation-summaries";
    laravel::db::query!("UPDATE workspaces SET owner_id = NULL WHERE id = {workspace}")
        .statement()
        .await
        .unwrap();
    api.call("post", owner_only, command, 403, Value::Null, "danger")
        .await;
    api.call(
        "post",
        "/settings/commands/resume-agents",
        command,
        200,
        Value::Null,
        "resume",
    )
    .await;
    laravel::db::query!("UPDATE workspaces SET owner_id = {actor} WHERE id = {workspace}")
        .statement()
        .await
        .unwrap();
    api.call("post", owner_only, command, 200, Value::Null, "danger")
        .await;
    api.call(
        "post",
        "/settings/commands/unknown",
        command,
        404,
        Value::Null,
        "unknown",
    )
    .await;

    let grants = "/agents/{agent}/policy-grants";
    let path = "/agents/settings-agent/policy-grants";
    let input = json!({"tool_slug":"web_search","scope":"always"});
    api.call(
        "get",
        "/agents/foreign-agent/policy-grants",
        grants,
        404,
        Value::Null,
        "",
    )
    .await;
    let created = api
        .call("post", path, grants, 201, input.clone(), "grant")
        .await;
    assert_eq!(
        api.call("post", path, grants, 201, input, "grant").await,
        created
    );
    let preset = "/settings/workspace";
    api.call(
        "patch",
        preset,
        preset,
        200,
        json!({"governance_preset":"team"}),
        "",
    )
    .await;
    assert_eq!(api.get(path, grants).await["data"], json!([created]));
    let target = format!("{path}/{}", created["id"].as_str().unwrap());
    let grant = "/agents/{agent}/policy-grants/{grant}";
    assert_eq!(api.get(&target, grant).await, created);
    api.call("delete", &target, grant, 204, Value::Null, "")
        .await;
    let revoked = api.get(&target, grant).await;
    assert!(revoked["revoked_at"].is_string());
    api.call("delete", &target, grant, 204, Value::Null, "")
        .await;
    assert_eq!(api.get(&target, grant).await, revoked);

    let configuration = "/storage-disks/{disk}/configuration";
    let disk = api
        .get("/storage-disks/fixture-disk/configuration", configuration)
        .await;
    assert_eq!(disk["has_key"], false);
    api.call(
        "get",
        "/storage-disks/foreign-disk/configuration",
        configuration,
        404,
        Value::Null,
        "",
    )
    .await;
}

#[laravel::test]
async fn memory_commands_queue_index_and_only_clear_the_active_workspace(app: Application) {
    let api = Browser::owner(app).await;
    let workspace = api.workspace.parse::<Uuid>().unwrap();
    let owner = api.session.json()["me"]["user"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let other = Uuid::new_v4();
    identity::actor_in_workspace("memory-other", other, "admin")
        .await
        .unwrap();
    laravel::db::query!(
        "INSERT INTO users (id,name,type,workspace_id,status)
         VALUES ('memory-agent','Memory Agent','agent',{workspace},'idle'),
                ('memory-agent-other','Another Agent','agent',{other},'idle')"
    )
    .statement()
    .await
    .unwrap();
    laravel::db::query!(
        "INSERT INTO public.documents
           (id, workspace_id, title, content, author_id, parent_id, is_folder, is_system)
         VALUES ('admin-agents', {workspace}, 'agents', '', {owner}, NULL, true, true),
                ('admin-agent-root', {workspace}, 'memory-agent', '', 'memory-agent', 'admin-agents', true, true),
                ('admin-memory-folder', {workspace}, 'memory', '', 'memory-agent', 'admin-agent-root', true, true),
                ('admin-core-memory', {workspace}, 'MEMORY.md', 'local memory', 'memory-agent', 'admin-memory-folder', false, true),
                ('admin-shared-doc', {workspace}, 'Ordinary doc', 'shared content', {owner}, NULL, false, false),
                ('other-agents', {other}, 'agents', '', 'memory-other', NULL, true, true),
                ('other-agent-root', {other}, 'another-agent', '', 'memory-agent-other', 'other-agents', true, true),
                ('other-memory-folder', {other}, 'memory', '', 'memory-agent-other', 'other-agent-root', true, true),
                ('other-core-memory', {other}, 'MEMORY.md', 'foreign memory', 'memory-agent-other', 'other-memory-folder', false, true)"
    ).statement().await.unwrap();
    let command = "/settings/commands/{command}";
    let queued = api
        .call(
            "post",
            "/settings/commands/reindex-documents",
            command,
            200,
            Value::Null,
            "index-memory",
        )
        .await;
    assert_eq!(
        queued["message"],
        "Reindex: 2 document(s) queued for indexing."
    );
    let reset = api
        .call(
            "post",
            "/settings/commands/reset-memory",
            command,
            200,
            Value::Null,
            "reset-memory",
        )
        .await;
    assert_eq!(reset["message"], "Agent memory has been reset.");
    let rows = laravel::db::query!(
        "SELECT id, content FROM documents WHERE id IN ('admin-core-memory', 'admin-shared-doc', 'other-core-memory') ORDER BY id"
    ).select().await.unwrap();
    let content = rows
        .iter()
        .map(|row| row.try_get::<String>("content").unwrap())
        .collect::<Vec<_>>();
    assert_eq!(content, ["", "shared content", "foreign memory"]);
    let local_chunk = laravel::db::query!(
        "SELECT count(*) FROM document_chunks WHERE workspace_id = {workspace} AND document_id = 'admin-core-memory'"
    ).scalar::<i64>().await.unwrap();
    assert_eq!(local_chunk, Some(0));
}
