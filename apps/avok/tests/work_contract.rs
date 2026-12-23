//! Work API contract and state-transition scenarios shared with the PHP SPA.

use laravel::{
    foundation::Application,
    testing::{MakesHttpRequests, TestRequest},
};
use serde::Deserialize;
use serde_json::{Value, json};
use uuid::Uuid;

#[path = "support/identity.rs"]
mod identity;
#[path = "support/openapi.rs"]
mod openapi;

fn acting(request: TestRequest, id: &str) -> TestRequest {
    request
        .with_session(app::testing::acting_as(id))
        .with_session(json!({"_token": "work-test-xsrf"}))
        .header("x-xsrf-token", "work-test-xsrf")
}

#[laravel::test]
async fn approval_decisions_are_scoped_and_claimed_once(app: Application) {
    // A real approval offered to the requester, an ordinary member, and an
    // approver must preserve the engine's first-denial reason.
    let workspace = Uuid::new_v4();
    let other = Uuid::new_v4();
    for (actor, role) in [
        ("requester", "admin"),
        ("member", "member"),
        ("approver", "approver"),
    ] {
        identity::actor_in_workspace(actor, workspace, role)
            .await
            .unwrap();
    }
    identity::actor_in_workspace("approver", other, "admin")
        .await
        .unwrap();
    let id = Uuid::new_v4().to_string();
    laravel::db::query!(
        "INSERT INTO approval_requests (id, workspace_id, title, description, type, status, requester_id, created_at)
         VALUES ({id}, {workspace}, 'Review', '', 'access', 'pending', 'requester', CURRENT_TIMESTAMP)"
    ).insert().await.unwrap();

    let other_record = format!("/api/v1/workspaces/{other}/approvals/{id}/decide");
    acting(app.post(other_record), "approver")
        .json(json!({"decision":"approved"}))
        .await
        .assert_status(404);

    const PATH: &str = "/workspaces/{workspace}/approvals/{approval}/decide";
    let record = format!("/api/v1/workspaces/{workspace}/approvals/{id}/decide");
    for (actor, code) in [
        ("requester", "approval_self_resolution_forbidden"),
        ("member", "approval_role_required"),
    ] {
        let response = acting(app.post(&record), actor)
            .json(json!({"decision":"approved"}))
            .await;
        openapi::assert_response(&response, "post", PATH, 403);
        assert_eq!(response.json()["code"], code);
    }

    let response = acting(app.post(&record), "approver")
        .json(json!({"decision":"rejected"}))
        .await;
    openapi::assert_response(&response, "post", PATH, 200);
    assert_eq!(response.json()["responder_id"], "approver");
    assert_eq!(response.json()["can_resolve"], false);
    let response = acting(app.post(&record), "approver")
        .json(json!({"decision":"approved"}))
        .await;
    openapi::assert_response(&response, "post", PATH, 409);
}

#[laravel::test]
async fn an_expired_approval_cannot_be_decided(app: Application) {
    let workspace = Uuid::new_v4();
    identity::actor_in_workspace("requester", workspace, "member")
        .await
        .unwrap();
    identity::actor_in_workspace("approver", workspace, "approver")
        .await
        .unwrap();
    let id = Uuid::new_v4().to_string();
    laravel::db::query!(
        "INSERT INTO approval_requests (id, workspace_id, title, description, type, status, requester_id, created_at, expires_at)
         VALUES ({id}, {workspace}, 'Review', '', 'access', 'pending', 'requester',
                 CURRENT_TIMESTAMP - INTERVAL '2 days', CURRENT_TIMESTAMP - INTERVAL '1 day')"
    ).insert().await.unwrap();

    let record = format!("/api/v1/workspaces/{workspace}/approvals/{id}");
    for decision in ["approved", "rejected"] {
        let response = acting(app.post(format!("{record}/decide")), "approver")
            .json(json!({"decision":decision}))
            .await;
        assert_work(&response, "post", "/approvals/{approval}/decide", 409);
    }
    let shown = acting(app.get(&record), "approver").await;
    assert_work(&shown, "get", "/approvals/{approval}", 200);
    assert_eq!(shown.json()["status"], "expired");
    let decisions =
        laravel::db::query!("SELECT count(*) FROM approval_decisions WHERE approval_id = {id}")
            .scalar::<i64>()
            .await
            .unwrap();
    assert_eq!(decisions, Some(0));
}

/// One language-neutral decision case, as consumed by the PHP contract test.
#[derive(Deserialize)]
struct ApprovalDecisionCase {
    name: String,
    fixture: String,
    body: Value,
    status: u16,
    audit: bool,
    code: Option<String>,
    field: Option<String>,
    message: Option<String>,
    scope: Option<String>,
    grant: Option<bool>,
}

/// Seed the same standalone approval and run relationships as PHP's fixture.
async fn decision_fixture(
    variant: &str,
    workspace: Uuid,
    responder: &str,
) -> (String, String, Uuid, Uuid) {
    let run_workspace = if variant == "foreign_run" {
        let other = Uuid::new_v4();
        let slug = other.to_string();
        laravel::db::query!(
            "INSERT INTO workspaces (id, name, slug) VALUES ({other}, 'Other', {slug})"
        )
        .insert()
        .await
        .unwrap();
        other
    } else {
        workspace
    };
    let agent = Uuid::new_v4().to_string();
    laravel::db::query!(
        "INSERT INTO users (id, name, type, workspace_id) VALUES ({agent}, 'Agent', 'agent', {workspace})"
    ).insert().await.unwrap();
    let run_agent = if matches!(variant, "other_agent" | "foreign_run") {
        let other = Uuid::new_v4().to_string();
        laravel::db::query!(
            "INSERT INTO users (id, name, type, workspace_id) VALUES ({other}, 'Other agent', 'agent', {run_workspace})"
        ).insert().await.unwrap();
        other
    } else {
        agent.clone()
    };
    let run_channel = if variant == "other_channel" {
        let channel = Uuid::new_v4().to_string();
        laravel::db::query!(
            "INSERT INTO channels (id, workspace_id, name) VALUES ({channel}, {run_workspace}, 'Other channel')"
        ).insert().await.unwrap();
        Some(channel)
    } else {
        None
    };
    let task = Uuid::new_v4();
    let run = Uuid::new_v4();
    laravel::db::query!(
        "INSERT INTO tasks (id, workspace_id, title, requester_id) VALUES ({task}, {run_workspace}, 'Review scope', {responder})"
    ).insert().await.unwrap();
    laravel::db::query!(
        "INSERT INTO agent_runs (id, workspace_id, task_id, kind, agent_id, channel_id)
         VALUES ({run}, {run_workspace}, {task}, 'assigned_task', {run_agent}, {run_channel})"
    )
    .insert()
    .await
    .unwrap();

    let context = (variant != "legacy").then(|| {
        let run_id = match variant {
            "missing_run" => Uuid::new_v4().to_string(),
            "invalid_run" => "not-a-uuid".into(),
            _ => run.to_string(),
        };
        let class = match variant {
            "floor" => "floor",
            "unknown_class" => "unrecognized",
            "purge_class" => "purge",
            "exposure_class" => "exposure_widening",
            "structural_class" => "structural",
            _ => "external_send",
        };
        json!({
            "runtime": {"run_id": run_id},
            "pin": {
                "tool": if variant == "invalid_tool" { "scope.tool" } else { "scope_tool" },
                "digest": if variant == "invalid_digest" { "A" } else { "a" }.repeat(64),
                "action_class": class,
            }
        })
        .to_string()
    });
    let approval = Uuid::new_v4().to_string();
    laravel::db::query!(
        "INSERT INTO approval_requests (id, workspace_id, title, description, type, status, requester_id, tool_execution_context, created_at)
         VALUES ({approval}, {workspace}, 'Review scope', '', 'action', 'pending', {agent}, CAST({context} AS JSON), now())"
    ).insert().await.unwrap();
    (approval, agent, run, task)
}

/// Shared cases distinguish malformed input from policy-checked attempts and
/// verify that only a successful wider decision writes an exact-call grant.
#[laravel::test]
async fn shared_approval_decisions_match_php(app: Application) {
    let cases: Vec<ApprovalDecisionCase> = serde_json::from_str(include_str!(
        "../../../tests/conformance/api-v1/work/approval-decide.json"
    ))
    .unwrap();
    let responder = "scope-approver";
    const PATH: &str = "/workspaces/{workspace}/approvals/{approval}/decide";
    for case in cases {
        let workspace = Uuid::new_v4();
        identity::actor_in_workspace(responder, workspace, "approver")
            .await
            .unwrap();
        let (approval, agent, run, task) =
            decision_fixture(&case.fixture, workspace, responder).await;
        let path = format!("/api/v1/workspaces/{workspace}/approvals/{approval}/decide");
        let answer = acting(app.post(&path), responder)
            .json(case.body.clone())
            .await;
        let response = answer.json();
        let name = &case.name;
        openapi::assert_response(&answer, "post", PATH, case.status);

        let decisions = || async {
            laravel::db::query!(
                "SELECT COUNT(*) FROM authorization_ledger_entries
                 WHERE workspace_id = {workspace} AND action = 'approval.resolve' AND resource_id = {approval}"
            ).scalar::<i64>().await.unwrap().unwrap()
        };
        assert_eq!(decisions().await, i64::from(case.audit), "{name}");
        let stored_status = laravel::db::query!(
            "SELECT status FROM approval_requests WHERE workspace_id = {workspace} AND id = {approval}"
        ).scalar::<String>().await.unwrap().unwrap();
        if case.status == 200 {
            assert_eq!(response["scope"], json!(case.scope), "{name}");
            assert_eq!(response["status"], "approved", "{name}");
            assert_eq!(response["responder_id"], responder, "{name}");
            assert!(response.get("tool_execution_context").is_none(), "{name}");
            assert_eq!(stored_status, "approved", "{name}");

            let retry = acting(app.post(&path), responder)
                .json(case.body.clone())
                .await;
            openapi::assert_response(&retry, "post", PATH, 409);
            assert_eq!(decisions().await, 2, "{name}");
        } else {
            assert_eq!(response["code"], json!(case.code), "{name}");
            let field = case.field.as_deref().unwrap();
            assert_eq!(response["errors"][field], json!([case.message]), "{name}");
            assert_eq!(stored_status, "pending", "{name}");
        }

        let grant = case.grant.unwrap_or(false);
        let grants = laravel::db::query!(
            "SELECT COUNT(*) FROM policy_grants WHERE workspace_id = {workspace}"
        )
        .scalar::<i64>()
        .await
        .unwrap();
        let changes = laravel::db::query!(
            "SELECT COUNT(*) FROM authorization_ledger_entries
             WHERE workspace_id = {workspace} AND action = 'policy_grant.issue'"
        )
        .scalar::<i64>()
        .await
        .unwrap();
        assert_eq!(grants, Some(i64::from(grant)), "{name}");
        assert_eq!(changes, Some(i64::from(grant)), "{name}");
        if !grant {
            continue;
        }

        // Check the saved lifetime, exact call, actor, and matching issue ledger entry.
        let scope = case.scope.as_deref().unwrap();
        let persisted = laravel::db::query!(
            r#"SELECT json_build_object(
                    'agent_id', g.agent_id, 'tool_slug', g.tool_slug, 'scope', g.scope,
                    'exact_call', g.exact_call, 'granted_by_id', g.granted_by_id,
                    'run_id', g.run_id, 'task_id', g.task_id,
                    'expires_at', to_char(g.expires_at, 'YYYY-MM-DD"T"HH24:MI:SS"Z"'),
                    'reason', g.reason, 'decision_scope', a.tool_execution_context->>'decision_scope',
                    'details', l.details
                )::text
                FROM policy_grants g
                JOIN approval_requests a ON a.workspace_id = g.workspace_id AND a.id = {approval}
                JOIN authorization_ledger_entries l ON l.workspace_id = g.workspace_id
                  AND l.action = 'policy_grant.issue' AND l.resource_id = g.id::text
                WHERE g.workspace_id = {workspace}"#
        ).scalar::<String>().await.unwrap().unwrap();
        assert_eq!(
            serde_json::from_str::<Value>(&persisted).unwrap(),
            json!({
                "agent_id": agent, "tool_slug": "scope_tool", "scope": scope,
                "exact_call": "a".repeat(64), "granted_by_id": responder,
                "run_id": (scope == "run").then_some(run),
                "task_id": (scope == "task").then_some(task),
                "expires_at": case.body["expires_at"], "reason": format!("Approval {approval}"),
                "decision_scope": scope,
                "details": {"approval_id": approval, "agent_id": agent, "tool_slug": "scope_tool", "scope": scope},
            }),
            "{name}"
        );
    }
}

/// Imported sends must pass both the current tool rule and the current
/// channel policy for the stamped human. A duplicate answer cannot post twice.
#[laravel::test]
async fn imported_php_approval_rechecks_the_tool_and_represented_human(app: Application) {
    let workspace = Uuid::new_v4();
    let foreign = Uuid::new_v4();
    for (actor, tenant, role) in [
        ("import-approver", workspace, "approver"),
        ("import-human", workspace, "member"),
        ("import-former", foreign, "member"),
    ] {
        identity::actor_in_workspace(actor, tenant, role)
            .await
            .unwrap();
    }
    let agent = Uuid::new_v4().to_string();
    let channel = Uuid::new_v4().to_string();
    laravel::db::query!(
        "INSERT INTO users (id,name,type,workspace_id) VALUES ({agent},'Agent','agent',{workspace})"
    )
    .insert()
    .await
    .unwrap();
    laravel::db::query!(
        "INSERT INTO channels (id,workspace_id,name,type) VALUES ({channel},{workspace},'Imported','public')"
    ).insert().await.unwrap();
    for (principal, deny, expected) in [
        ("import-human", false, "posted"),
        ("import-former", false, "denied"),
        ("import-human", true, "denied"),
    ] {
        if deny {
            let rule = Uuid::new_v4().to_string();
            laravel::db::query!(
                "INSERT INTO agent_permissions (id,agent_id,scope_type,scope_key,permission)
                 VALUES ({rule},{agent},'tool','send_channel_message','deny')"
            )
            .insert()
            .await
            .unwrap();
        }
        let id = Uuid::new_v4().to_string();
        let data = json!({
            "tool_slug":"send_channel_message",
            "parameters":{"channelId":channel, "content":id},
            "on_behalf_of_user_id":principal,
        })
        .to_string();
        laravel::db::query!(
            "INSERT INTO approval_requests (id,workspace_id,type,title,description,requester_id,channel_id,tool_execution_context)
             VALUES ({id},{workspace},'action','Imported review','',{agent},{channel},CAST({data} AS JSON))"
        ).insert().await.unwrap();
        let path = format!("/api/v1/workspaces/{workspace}/approvals/{id}/decide");
        let body = json!({"decision":"approved"});
        let first = acting(app.post(&path), "import-approver")
            .json(body.clone())
            .await;
        assert_work(&first, "post", "/approvals/{approval}/decide", 200);
        let disposition = laravel::db::query!(
            "SELECT tool_execution_context->'execution'->>'disposition' FROM approval_requests WHERE id = {id}"
        ).scalar::<String>().await.unwrap();
        assert_eq!(disposition.as_deref(), Some(expected));
        acting(app.post(&path), "import-approver")
            .json(body)
            .await
            .assert_status(409);
        let posts = laravel::db::query!(
            "SELECT COUNT(*) FROM messages WHERE channel_id = {channel} AND content = {id}"
        )
        .scalar::<i64>()
        .await
        .unwrap();
        assert_eq!(posts, Some(i64::from(expected == "posted")));
    }
}

const BASE: &str = "/workspaces/{workspace}";
const TASK: &str = "/workspaces/{workspace}/tasks/{task}";
const STEP: &str = "/workspaces/{workspace}/tasks/{task}/steps/{step}";

fn assert_work(response: &laravel::testing::TestResponse, method: &str, suffix: &str, status: u16) {
    openapi::assert_response(response, method, &format!("{BASE}{suffix}"), status);
}

fn resource_id(response: &laravel::testing::TestResponse) -> String {
    response.json()["id"]
        .as_str()
        .expect("resource ID")
        .to_owned()
}

#[laravel::test]
async fn tasks_steps_replay_and_emit_into_the_activity_log(app: Application) {
    let workspace = Uuid::new_v4();
    let other = Uuid::new_v4();
    let base = format!("/api/v1/workspaces/{workspace}");
    let actor = "work-editor";
    for scope in [workspace, other] {
        identity::actor_in_workspace(actor, scope, "admin")
            .await
            .unwrap();
    }

    // The creation receipt survives normalized field ordering, and a
    // different payload cannot reuse it.
    let task_body = json!({"title":"Draft","priority":"high"});
    let created = acting(app.post(format!("{base}/tasks")), actor)
        .header("Idempotency-Key", "new-task")
        .json(task_body.clone())
        .await;
    assert_work(&created, "post", "/tasks", 201);
    assert_eq!(created.json()["requester_id"], actor);
    let same = acting(app.post(format!("{base}/tasks")), actor)
        .header("Idempotency-Key", "new-task")
        .json(task_body)
        .await;
    assert_eq!(same.json(), created.json());
    acting(app.post(format!("{base}/tasks")), actor)
        .header("Idempotency-Key", "new-task")
        .json(json!({"title":"Changed"}))
        .await
        .assert_status(409);
    let task = resource_id(&created);
    let path = format!("{base}/tasks/{task}");
    let patched = acting(app.patch(&path), actor)
        .json(json!({"title":"Expanded draft"}))
        .await;
    openapi::assert_response(&patched, "patch", TASK, 200);
    let child = acting(app.post(format!("{base}/tasks")), actor)
        .header("Idempotency-Key", "child")
        .json(json!({"title":"Child","parent_task_id":task}))
        .await;
    assert_work(&child, "post", "/tasks", 201);
    let detail = acting(app.get(format!("{path}/subtasks")), actor).await;
    assert_work(&detail, "get", "/tasks/{task}/subtasks", 200);
    assert_eq!(detail.json()["data"][0]["id"], resource_id(&child));
    let counts = acting(app.get(format!("{base}/tasks/counts")), actor).await;
    assert_work(&counts, "get", "/tasks/counts", 200);
    assert_eq!(counts.json()["total"], 1);
    let tasks = acting(
        app.get(format!("{base}/tasks?status=pending&search=draft")),
        actor,
    )
    .await;
    assert_work(&tasks, "get", "/tasks", 200);
    assert_eq!(tasks.json()["data"][0]["id"], task);
    acting(app.get(format!("{base}/tasks?cursor=invalid")), actor)
        .await
        .assert_status(422);
    acting(app.get(format!("{base}/tasks?status=unknown")), actor)
        .await
        .assert_status(422);

    let step = acting(app.post(format!("{path}/steps")), actor)
        .header("Idempotency-Key", "new-step")
        .json(json!({"description":"Collect notes"}))
        .await;
    assert_work(&step, "post", "/tasks/{task}/steps", 201);
    let step_id = resource_id(&step);
    let step_path = format!("{path}/steps/{step_id}");
    let steps = acting(app.get(format!("{path}/steps")), actor).await;
    assert_work(&steps, "get", "/tasks/{task}/steps", 200);
    assert_eq!(steps.json()["data"][0]["id"], step_id);
    // A persisted diagnostic can predate the public projection and its defaults.
    let legacy = json!({"code_meta": {"error": {"column": 4, "effectStatus": "denied"}}});
    let step_key = laravel::str::Uuid::parse_str(&step_id).unwrap();
    laravel::db::query!("UPDATE task_steps SET metadata = {legacy} WHERE id = {step_key}")
        .statement()
        .await
        .unwrap();
    let shown = acting(app.get(&step_path), actor).await;
    openapi::assert_response(&shown, "get", STEP, 200);
    assert_eq!(
        shown.json()["metadata"]["code_meta"]["error"]["effect_status"],
        "denied"
    );
    let updated = acting(app.patch(&step_path), actor)
        .json(json!({"step_type":"decision"}))
        .await;
    openapi::assert_response(&updated, "patch", STEP, 200);
    let complete = acting(app.post(format!("{step_path}/complete")), actor).await;
    assert_work(
        &complete,
        "post",
        "/tasks/{task}/steps/{step}/complete",
        200,
    );
    assert_eq!(complete.json()["status"], "completed");

    // Exercise both the durable receipt and the direct transition path on
    // the default test thread stack.
    let start = || {
        acting(app.post(format!("{path}/transition")), actor)
            .header("Idempotency-Key", "start-task")
            .json(json!({"action":"start"}))
    };
    let started = start().await;
    assert_work(&started, "post", "/tasks/{task}/transition", 200);
    assert_eq!(started.json()["status"], "active");
    assert_eq!(start().await.json(), started.json());

    for (action, state) in [
        ("pause", "paused"),
        ("resume", "active"),
        ("complete", "completed"),
    ] {
        let response = acting(app.post(format!("{path}/transition")), actor)
            .json(json!({"action":action}))
            .await;
        assert_work(&response, "post", "/tasks/{task}/transition", 200);
        assert_eq!(response.json()["status"], state);
    }
    let shown = acting(app.get(&path), actor).await;
    openapi::assert_response(&shown, "get", TASK, 200);
    assert_eq!(shown.json()["steps"][0]["id"], step_id);
    assert_eq!(shown.json()["completed_step_count"], 1);

    // Activity is emitted transactionally and retains both start transitions.
    let completion = acting(
        app.get(format!("{base}/activity?type=task_completed")),
        actor,
    )
    .await;
    assert_work(&completion, "get", "/activity", 200);
    assert_eq!(completion.json()["data"][0]["subject"]["id"], task);
    let starts = acting(
        app.get(format!("{base}/activity?type=task_started&limit=1")),
        actor,
    )
    .await;
    assert_work(&starts, "get", "/activity", 200);
    let cursor = starts.json()["meta"]["next_cursor"]
        .as_str()
        .unwrap()
        .to_owned();
    let second = acting(
        app.get(format!(
            "{base}/activity?type=task_started&limit=1&cursor={cursor}"
        )),
        actor,
    )
    .await;
    assert_work(&second, "get", "/activity", 200);
    assert_ne!(
        second.json()["data"][0]["id"],
        starts.json()["data"][0]["id"]
    );

    // Scope the step by its parent as well as by its workspace.
    let wrong = format!("{base}/tasks/{}/steps/{step_id}", resource_id(&child));
    acting(app.get(wrong), actor).await.assert_status(404);
    let foreign = format!("/api/v1/workspaces/{other}/tasks");
    acting(app.get(format!("{foreign}/{task}/steps/{step_id}")), actor)
        .await
        .assert_status(404);
    acting(app.post(foreign), actor)
        .header("Idempotency-Key", "foreign-child")
        .json(json!({"title":"Cross tenant child","parent_task_id":task}))
        .await
        .assert_status(404);
    let deleted = acting(app.delete(&path), actor).await;
    openapi::assert_response(&deleted, "delete", TASK, 204);
}

#[laravel::test]
async fn approval_creation_preview_and_private_channel_filters(app: Application) {
    let workspace = Uuid::new_v4();
    let base = format!("/api/v1/workspaces/{workspace}");
    let actor = "approval-editor";
    let outsider = "approval-viewer";
    identity::actor_in_workspace(actor, workspace, "admin")
        .await
        .unwrap();
    identity::actor_in_workspace(outsider, workspace, "approver")
        .await
        .unwrap();
    laravel::db::query!(
        "INSERT INTO users (id, name, type, workspace_id) VALUES ('approval-agent', 'Test Agent', 'agent', {workspace})"
    ).insert().await.unwrap();

    let channel = acting(app.post(format!("{base}/channels")), actor)
        .json(json!({"name":"Private approval","type":"private"}))
        .await;
    let channel_id = resource_id(&channel);
    acting(
        app.post(format!("{base}/channels/{channel_id}/messages")),
        actor,
    )
    .json(json!({"content":"Private case notes"}))
    .await
    .assert_status(201);
    let mine = acting(app.get(format!("{base}/activity?type=message")), actor).await;
    assert_work(&mine, "get", "/activity", 200);
    assert_eq!(mine.json()["data"][0]["subject"]["id"], channel_id);
    assert!(
        !mine.json()["data"][0]["description"]
            .as_str()
            .unwrap()
            .contains("Private case notes")
    );
    let hidden = acting(
        app.get(format!("{base}/activity?type=message&limit=1")),
        outsider,
    )
    .await;
    assert_eq!(hidden.json()["data"], json!([]));
    assert_eq!(hidden.json()["meta"]["has_more"], false);
    let body = json!({"type":"access","title":"Read file","requester_id":"approval-agent","channel_id":channel_id});
    let created = acting(app.post(format!("{base}/approvals")), actor)
        .header("Idempotency-Key", "approval")
        .json(body.clone())
        .await;
    assert_work(&created, "post", "/approvals", 201);
    let id = resource_id(&created);
    let path = format!("{base}/approvals/{id}");
    let updated = json!({"vfs_approval":{"subject":"files/report","approval_tool":"read","preview":{"password":"secret"}}}).to_string();
    laravel::db::query!(
        "UPDATE approval_requests SET tool_execution_context = CAST({updated} AS JSON) WHERE id = {id}"
    ).update().await.unwrap();
    let shown = acting(app.get(&path), actor).await;
    assert_work(&shown, "get", "/approvals/{approval}", 200);
    assert_eq!(shown.json()["scope"], "read");
    assert!(shown.json().get("tool_execution_context").is_none());
    let lists = acting(
        app.get(format!("{base}/approvals?status=pending&search=Test")),
        actor,
    )
    .await;
    assert_work(&lists, "get", "/approvals", 200);
    assert_eq!(lists.json()["data"][0]["id"], id);
    let counts = acting(app.get(format!("{base}/approvals/counts")), outsider).await;
    assert_work(&counts, "get", "/approvals/counts", 200);
    assert_eq!(counts.json()["total"], 0);
    acting(app.get(&path), outsider).await.assert_status(404);
    acting(app.post(format!("{path}/decide")), outsider)
        .json(json!({"decision":"approved"}))
        .await
        .assert_status(404);
    let events = acting(
        app.get(format!("{base}/activity?type=approval_needed")),
        outsider,
    )
    .await;
    assert_eq!(events.json()["data"], json!([]));
    let events = acting(
        app.get(format!("{base}/activity?type=approval_needed")),
        actor,
    )
    .await;
    assert_eq!(events.json()["data"][0]["subject"]["id"], id);
    // Losing the channel means the original receipt cannot be obtained.
    laravel::db::query!(
        "DELETE FROM channel_members WHERE channel_id = {channel_id} AND user_id = {actor}"
    )
    .delete()
    .await
    .unwrap();
    acting(app.post(format!("{base}/approvals")), actor)
        .header("Idempotency-Key", "approval")
        .json(body)
        .await
        .assert_status(404);
}

#[laravel::test]
async fn runtime_views_and_reports_use_durable_records(app: Application) {
    let workspace = Uuid::new_v4();
    let other = Uuid::new_v4();
    let actor = "runtime-reporter";
    let base = format!("/api/v1/workspaces/{workspace}");
    identity::actor_in_workspace(actor, workspace, "admin")
        .await
        .unwrap();
    identity::actor_in_workspace(actor, other, "admin")
        .await
        .unwrap();
    let task = Uuid::new_v4();
    let run = Uuid::new_v4();
    laravel::db::query!(
        "INSERT INTO tasks (id, workspace_id, title, requester_id, created_at)
         VALUES ({task}, {workspace}, 'Run summary', {actor}, CURRENT_TIMESTAMP)"
    )
    .insert()
    .await
    .unwrap();
    laravel::db::query!(
        "INSERT INTO agent_runs (id, workspace_id, task_id, kind, created_at)
         VALUES ({run}, {workspace}, {task}, 'assigned_task', CURRENT_TIMESTAMP)"
    )
    .insert()
    .await
    .unwrap();
    // `occurred_at` is timestamp(0): PostgreSQL rounds CURRENT_TIMESTAMP to the nearest
    // second, which can land after the report's `now` upper bound and drop the row. Record
    // the usage a minute ago so the period=all sum is deterministic.
    for (scope, usage) in [(workspace, 3i64), (other, 100i64)] {
        let id = Uuid::new_v4();
        laravel::db::query!(
            "INSERT INTO llm_usage_events (id, workspace_id, purpose, prompt_tokens, occurred_at)
             VALUES ({id}, {scope}, 'assigned_task', {usage}, CURRENT_TIMESTAMP - INTERVAL '1 minute')"
        )
        .insert()
        .await
        .unwrap();
    }
    // One provider bills an amount, the other has only a catalog price.
    for (estimated, actual) in [
        (None, Some(0.25)),
        (Some(0.5), None),
        (Some(9.0), Some(0.125)),
    ] {
        let id = Uuid::new_v4();
        laravel::db::query!(
            "INSERT INTO llm_usage_events
                 (id, workspace_id, purpose, resolved_model, estimated_cost_usd, actual_cost_usd, occurred_at)
             VALUES ({id}, {workspace}, 'assigned_task', 'priced', CAST({estimated} AS double precision),
                 CAST({actual} AS double precision), CURRENT_TIMESTAMP - INTERVAL '1 minute')"
        )
        .insert()
        .await
        .unwrap();
    }

    let path = format!("{base}/agent-runs/{run}");
    let list = acting(app.get(format!("{base}/agent-runs")), actor).await;
    assert_work(&list, "get", "/agent-runs", 200);
    assert_eq!(list.json()["data"][0]["id"], run.to_string());
    let shown = acting(app.get(&path), actor).await;
    assert_work(&shown, "get", "/agent-runs/{run}", 200);
    assert_eq!(shown.json()["task_id"], task.to_string());
    assert_eq!(shown.json()["undoable_changes"], 0);
    let details = acting(app.get(format!("{base}/tasks/{task}")), actor).await;
    assert_eq!(details.json()["run"]["id"], run.to_string());
    acting(
        app.get(format!("/api/v1/workspaces/{other}/agent-runs/{run}")),
        actor,
    )
    .await
    .assert_status(404);
    let undo = acting(app.post(format!("{path}/revert")), actor)
        .header("Idempotency-Key", "undo")
        .await;
    assert_work(&undo, "post", "/agent-runs/{run}/revert", 200);
    assert_eq!(undo.json(), json!({"reverted":0, "conflicts":[]}));

    // A later human edit keeps its value, while unchanged agent work can
    // be reverted through the existing Docs policy and mutation path.
    for (id, current) in [
        ("unchanged", "Agent title"),
        ("human-edited", "Human title"),
    ] {
        laravel::db::query!(
            "INSERT INTO documents (id, workspace_id, title, content, author_id)
             VALUES ({id}, {workspace}, {current}, '', {actor})"
        )
        .insert()
        .await
        .unwrap();
        let change = Uuid::new_v4();
        let document = r"App\Models\Document";
        let before = json!({"title":"Original"}).to_string();
        let after = json!({"title":"Agent title"}).to_string();
        laravel::db::query!(
            "INSERT INTO change_records (id, workspace_id, run_id, subject_type, subject_id, operation, before, after)
             VALUES ({change}, {workspace}, {run}, {document}, {id}, 'updated',
                 CAST({before} AS JSON), CAST({after} AS JSON))"
        ).insert().await.unwrap();
    }
    let shown = acting(app.get(&path), actor).await;
    assert_eq!(shown.json()["undoable_changes"], 2);
    let undo = acting(app.post(format!("{path}/revert")), actor)
        .header("Idempotency-Key", "undo-changes")
        .await;
    assert_work(&undo, "post", "/agent-runs/{run}/revert", 200);
    assert_eq!(undo.json()["reverted"], 1);
    assert_eq!(
        undo.json()["conflicts"],
        json!([{
            "subject_type": "Document", "subject_id": "human-edited", "operation": "updated",
            "title": "Human title", "table_id": null,
        }])
    );
    let details = acting(app.get(format!("{base}/tasks/{task}")), actor).await;
    assert_eq!(details.json()["run"]["undoable_changes"], 1);

    let people = acting(app.get(format!("{base}/work-participants")), actor).await;
    assert_work(&people, "get", "/work-participants", 200);
    assert_eq!(people.json()["data"][0]["id"], actor);
    let status = acting(app.get(format!("{base}/work-status")), actor).await;
    assert_work(&status, "get", "/work-status", 200);

    let usage = acting(app.get(format!("{base}/token-usage?period=all")), actor).await;
    assert_work(&usage, "get", "/token-usage", 200);
    assert_eq!(usage.json()["summary"]["prompt_tokens"], 3);
    // The billed amount wins over the estimate, and unknown is not zero.
    assert_eq!(usage.json()["summary"]["cost_usd"], 0.875);
    for model in usage.json()["models"].as_array().unwrap() {
        let priced = model["model"] == "priced";
        assert_eq!(model["cost_usd"], json!(priced.then_some(0.875)));
    }
    acting(
        app.get(format!("{base}/token-usage?period=yesterday")),
        actor,
    )
    .await
    .assert_status(422);
}

#[laravel::test]
async fn only_the_represented_person_and_admins_may_undo_a_run(app: Application) {
    // Every member can see this run. The change count and the command must
    // agree on who may undo it, and a skipped row must name its table.
    let workspace = Uuid::new_v4();
    for (actor, role) in [
        ("undo-requester", "member"),
        ("undo-colleague", "member"),
        ("undo-approver", "approver"),
        ("undo-viewer", "viewer"),
        ("undo-admin", "admin"),
    ] {
        identity::actor_in_workspace(actor, workspace, role)
            .await
            .unwrap();
    }
    let task = Uuid::new_v4();
    let run = Uuid::new_v4();
    laravel::db::query!(
        "INSERT INTO tasks (id, workspace_id, title, requester_id, created_at)
         VALUES ({task}, {workspace}, 'Tidy the leads', 'undo-requester', CURRENT_TIMESTAMP)"
    )
    .insert()
    .await
    .unwrap();
    laravel::db::query!(
        "INSERT INTO agent_runs (id, workspace_id, task_id, kind, status, on_behalf_of_user_id, created_at)
         VALUES ({run}, {workspace}, {task}, 'assigned_task', 'completed', 'undo-requester', CURRENT_TIMESTAMP)"
    )
    .insert()
    .await
    .unwrap();
    let table = Uuid::new_v4();
    let row = Uuid::new_v4();
    laravel::db::query!(
        "INSERT INTO data_tables (id, workspace_id, name) VALUES ({table}, {workspace}, 'Leads')"
    )
    .insert()
    .await
    .unwrap();
    let cells = json!({"name":"Human"}).to_string();
    laravel::db::query!(
        "INSERT INTO data_table_rows (id, table_id, data) VALUES ({row}, {table}, CAST({cells} AS JSON))"
    )
    .insert()
    .await
    .unwrap();
    let change = Uuid::new_v4();
    let subject = r"App\Models\DataTableRow";
    let subject_id = row.to_string();
    let before = json!({"data":{"name":"Original"}}).to_string();
    let after = json!({"data":{"name":"Agent"}}).to_string();
    laravel::db::query!(
        "INSERT INTO change_records (id, workspace_id, run_id, subject_type, subject_id, operation, before, after)
         VALUES ({change}, {workspace}, {run}, {subject}, {subject_id}, 'updated',
             CAST({before} AS JSON), CAST({after} AS JSON))"
    )
    .insert()
    .await
    .unwrap();

    let path = format!("/api/v1/workspaces/{workspace}/agent-runs/{run}");
    for (actor, changes, status) in [
        ("undo-colleague", 0, 403),
        ("undo-approver", 0, 403),
        ("undo-viewer", 0, 403),
        ("undo-requester", 1, 200),
        ("undo-admin", 1, 200),
    ] {
        let shown = acting(app.get(&path), actor).await;
        assert_work(&shown, "get", "/agent-runs/{run}", 200);
        assert_eq!(shown.json()["undoable_changes"], changes, "{actor}");
        let undo = acting(app.post(format!("{path}/revert")), actor)
            .header("Idempotency-Key", "undo")
            .await;
        assert_work(&undo, "post", "/agent-runs/{run}/revert", status);
        if status == 200 {
            assert_eq!(
                undo.json(),
                json!({"reverted": 0, "conflicts": [{
                    "subject_type": "DataTableRow", "subject_id": subject_id, "operation": "updated",
                    "title": "Leads", "table_id": table,
                }]})
            );
        }
    }
}

const DECIDE_PATH: &str = "/workspaces/{workspace}/approvals/{approval}/decide";

async fn company_fixture() -> Uuid {
    let workspace = Uuid::new_v4();
    for (actor, role) in [
        ("company-requester", "admin"),
        ("company-first", "approver"),
        ("company-second", "admin"),
    ] {
        identity::actor_in_workspace(actor, workspace, role)
            .await
            .unwrap();
    }
    laravel::db::query!("UPDATE workspaces SET governance_preset='company' WHERE id={workspace}")
        .statement()
        .await
        .unwrap();
    workspace
}

async fn company_purge(app: &Application, workspace: Uuid) -> (Uuid, Value) {
    let item = Uuid::new_v4();
    laravel::db::query!(
        "INSERT INTO data_tables (id,workspace_id,name,deleted_at)
         VALUES ({item},{workspace},'To purge',CURRENT_TIMESTAMP)"
    )
    .statement()
    .await
    .unwrap();
    let pending = acting(
        app.delete(format!(
            "/api/v1/workspaces/{workspace}/tables/{item}/purge"
        )),
        "company-requester",
    )
    .header("Idempotency-Key", item.to_string())
    .await;
    openapi::assert_response(
        &pending,
        "delete",
        "/workspaces/{workspace}/tables/{table}/purge",
        202,
    );
    let response = pending.json();
    assert_eq!(response["approval"]["required_approvals"], 2);
    assert_eq!(response["approval"]["decisions"], json!([]));
    (item, response)
}

async fn decide_company(
    app: &Application,
    pending: &Value,
    actor: &str,
    choice: &str,
    status: u16,
) -> Value {
    let response = acting(app.post(pending["decision_url"].as_str().unwrap()), actor)
        .json(json!({"decision": choice}))
        .await;
    openapi::assert_response(&response, "post", DECIDE_PATH, status);
    response.json()
}

#[laravel::test]
async fn company_purge_waits_for_distinct_humans_and_rejection_is_terminal(app: Application) {
    let workspace = company_fixture().await;
    let (item, pending) = company_purge(&app, workspace).await;
    let self_resolution =
        decide_company(&app, &pending, "company-requester", "approved", 403).await;
    assert_eq!(
        self_resolution["code"],
        "approval_self_resolution_forbidden"
    );

    // Even a forged browser session for an agent row cannot become a human.
    laravel::db::query!(
        "INSERT INTO users (id,name,type,workspace_id) VALUES ('company-agent','Agent','agent',{workspace})"
    ).statement().await.unwrap();
    let agent = acting(
        app.post(pending["decision_url"].as_str().unwrap()),
        "company-agent",
    )
    .json(json!({"decision":"approved"}))
    .await;
    openapi::assert_response(&agent, "post", DECIDE_PATH, 401);

    let first = decide_company(&app, &pending, "company-first", "approved", 200).await;
    assert_eq!(first["status"], "partially_approved");
    assert_eq!(first["decisions"][0]["actor"]["id"], "company-first");
    assert!(first["responded_at"].is_null());
    assert_eq!(first["can_resolve"], false);

    let base = format!("/api/v1/workspaces/{workspace}");
    let counts = acting(
        app.get(format!("{base}/approvals/counts")),
        "company-second",
    )
    .await;
    openapi::assert_response(
        &counts,
        "get",
        "/workspaces/{workspace}/approvals/counts",
        200,
    );
    assert_eq!(counts.json()["partially_approved"], 1);
    let list = acting(
        app.get(format!("{base}/approvals?status=partially_approved")),
        "company-second",
    )
    .await;
    openapi::assert_response(&list, "get", "/workspaces/{workspace}/approvals", 200);
    assert_eq!(list.json()["data"][0]["id"], first["id"]);

    let id = first["id"].as_str().unwrap();
    let event = laravel::db::query!(
        "SELECT count(*) FROM workspace_events WHERE workspace_id={workspace} AND type='approval.updated'
         AND public_payload->'approval'->>'id'={id}
         AND public_payload->'approval'->>'status'='partially_approved'"
    ).select_one().await.unwrap().unwrap();
    assert_eq!(event.try_get::<i64>("count").unwrap(), 1);
    assert!(
        laravel::db::query!("SELECT id FROM data_tables WHERE id={item}")
            .select_one()
            .await
            .unwrap()
            .is_some()
    );

    let duplicate = decide_company(&app, &pending, "company-first", "rejected", 409).await;
    assert_eq!(duplicate["code"], "conflict");
    let other = Uuid::new_v4();
    identity::actor_in_workspace("company-second", other, "admin")
        .await
        .unwrap();
    let cross_workspace = format!("/api/v1/workspaces/{other}/approvals/{id}/decide");
    acting(app.post(cross_workspace), "company-second")
        .json(json!({"decision":"approved"}))
        .await
        .assert_status(404);

    let rejected = decide_company(&app, &pending, "company-second", "rejected", 200).await;
    assert_eq!(rejected["status"], "rejected");
    assert_eq!(rejected["decisions"].as_array().unwrap().len(), 2);
    assert!(
        laravel::db::query!("SELECT id FROM data_tables WHERE id={item}")
            .select_one()
            .await
            .unwrap()
            .is_some()
    );

    let (item, pending) = company_purge(&app, workspace).await;
    decide_company(&app, &pending, "company-first", "approved", 200).await;
    let completed = decide_company(&app, &pending, "company-second", "approved", 200).await;
    assert_eq!(completed["status"], "approved");
    assert!(completed["purge"]["completed_at"].is_string());
    assert_eq!(completed["decisions"][1]["actor"]["id"], "company-second");
    assert!(
        laravel::db::query!("SELECT id FROM data_tables WHERE id={item}")
            .select_one()
            .await
            .unwrap()
            .is_none()
    );
    decide_company(&app, &pending, "company-second", "approved", 409).await;
}

#[laravel::test]
async fn company_trash_proposals_apply_once_and_leave_a_replay_receipt(app: Application) {
    let workspace = company_fixture().await;
    let table = Uuid::new_v4();
    let row = Uuid::new_v4();
    laravel::db::query!(
        "INSERT INTO data_tables (id,workspace_id,name) VALUES ({table},{workspace},'Inventory')"
    )
    .statement()
    .await
    .unwrap();
    laravel::db::query!(
        "INSERT INTO data_table_rows (id, table_id, data) VALUES ({row},{table},'{{}}')"
    )
    .statement()
    .await
    .unwrap();
    let base = format!("/api/v1/workspaces/{workspace}");
    let table_path = format!("{base}/tables/{table}");
    let row_path = format!("{table_path}/rows/{row}");
    for (url, path, area) in [
        (
            row_path.as_str(),
            "/workspaces/{workspace}/tables/{table}/rows/{row}",
            "table_rows",
        ),
        (
            table_path.as_str(),
            "/workspaces/{workspace}/tables/{table}",
            "tables",
        ),
    ] {
        let request =
            || acting(app.delete(url), "company-requester").header("Idempotency-Key", area);
        let pending = request().await;
        openapi::assert_response(&pending, "delete", path, 202);
        let pending = pending.json();
        assert_eq!(pending["approval"]["required_approvals"], 1);
        assert_eq!(pending["approval"]["trash"]["area"], area);
        acting(app.get(url), "company-requester")
            .await
            .assert_status(200);
        let duplicate = acting(app.delete(url), "company-requester").await;
        openapi::assert_response(&duplicate, "delete", path, 202);
        assert_eq!(
            duplicate.json()["approval"]["id"],
            pending["approval"]["id"]
        );
        let approved = decide_company(&app, &pending, "company-first", "approved", 200).await;
        assert_eq!(approved["status"], "approved");
        acting(app.get(url), "company-requester")
            .await
            .assert_status(404);
        let receipt = request().await;
        openapi::assert_response(&receipt, "delete", path, 202);
        assert_eq!(receipt.json(), pending);
        decide_company(&app, &pending, "company-first", "approved", 409).await;
    }
}

#[laravel::test]
async fn personal_and_team_trash_still_apply_immediately(app: Application) {
    let workspace = company_fixture().await;
    for preset in ["personal", "team"] {
        let table = Uuid::new_v4();
        laravel::db::query!(
            "UPDATE workspaces SET governance_preset={preset} WHERE id={workspace}"
        )
        .statement()
        .await
        .unwrap();
        laravel::db::query!("INSERT INTO data_tables (id,workspace_id,name) VALUES ({table},{workspace},'Inventory')")
            .statement().await.unwrap();
        let response = acting(
            app.delete(format!("/api/v1/workspaces/{workspace}/tables/{table}")),
            "company-requester",
        )
        .await;
        openapi::assert_response(
            &response,
            "delete",
            "/workspaces/{workspace}/tables/{table}",
            204,
        );
    }
}

mod support;

#[tokio::test]
async fn concurrent_humans_settle_a_company_purge_once() {
    // Use real transactions rather than the test wrapper's shared rollback
    // transaction to exercise the workspace lock across two connections.
    support::ScratchDatabase::run(|db| async move {
        let app = db.application();
        app.scope(async || {
            let workspace = company_fixture().await;
            let (item, pending) = company_purge(&app, workspace).await;
            let (first, second) = tokio::join!(
                decide_company(&app, &pending, "company-first", "approved", 200),
                decide_company(&app, &pending, "company-second", "approved", 200),
            );
            let mut statuses = [first["status"].as_str().unwrap(), second["status"].as_str().unwrap()];
            let approval = pending["approval"]["id"].as_str().unwrap();
            let stored: i64 = db.connection.query(
                "SELECT count(DISTINCT actor_id) FROM approval_decisions WHERE approval_id = $1",
            ).bind(approval).scalar().await.unwrap().unwrap();
            assert_eq!(stored, 2);
            assert_eq!(first["decisions"].as_array().unwrap().len() + second["decisions"].as_array().unwrap().len(), 3);
            statuses.sort_unstable();
            assert_eq!(statuses, ["approved", "partially_approved"]);
            let count = laravel::db::query!(
                "SELECT count(*) FROM workspace_events WHERE workspace_id={workspace} AND type='table.purge'"
            ).select_one().await.unwrap().unwrap();
            assert_eq!(count.try_get::<i64>("count").unwrap(), 1);
            assert!(laravel::db::query!("SELECT id FROM data_tables WHERE id={item}")
                .select_one().await.unwrap().is_none());
        }).await;
    }).await;
}

#[laravel::test]
async fn company_trash_proposals_cover_documents_files_lists_and_routines(app: Application) {
    let workspace = company_fixture().await;
    let doc = Uuid::new_v4().to_string();
    let file = Uuid::new_v4().to_string();
    let list = Uuid::new_v4().to_string();
    let routine = Uuid::new_v4().to_string();
    laravel::db::query!(
        "INSERT INTO documents (id,workspace_id,title,content,author_id)
         VALUES ({doc},{workspace},'Notes','','company-requester')"
    )
    .statement()
    .await
    .unwrap();
    laravel::db::query!(
        "INSERT INTO workspace_files (id,workspace_id,name,owner_id,is_folder)
         VALUES ({file},{workspace},'Folder','company-requester',true)"
    )
    .statement()
    .await
    .unwrap();
    laravel::db::query!(
        "INSERT INTO list_items (id,workspace_id,title,description)
         VALUES ({list},{workspace},'Checklist','')"
    )
    .statement()
    .await
    .unwrap();
    laravel::db::query!(
        "INSERT INTO routines (id,workspace_id,name,cron_expression)
         VALUES ({routine},{workspace},'Routine','* * * * *')"
    )
    .statement()
    .await
    .unwrap();
    for (prefix, id, parameter, area) in [
        ("documents", &doc, "document", "documents"),
        ("files", &file, "file", "files"),
        ("list-items", &list, "item", "list_items"),
        ("routines", &routine, "routine", "routines"),
    ] {
        let url = format!("/api/v1/workspaces/{workspace}/{prefix}/{id}");
        let path = format!("/workspaces/{{workspace}}/{prefix}/{{{parameter}}}");
        let pending = acting(app.delete(&url), "company-requester").await;
        openapi::assert_response(&pending, "delete", &path, 202);
        let pending = pending.json();
        assert_eq!(pending["approval"]["trash"]["area"], area);
        assert_eq!(pending["approval"]["trash"]["item_count"], 1);
        let completed = decide_company(&app, &pending, "company-second", "approved", 200).await;
        assert_eq!(completed["status"], "approved");
        acting(app.delete(&url), "company-requester")
            .await
            .assert_status(404);
    }
}

#[laravel::test]
async fn company_exposure_keeps_an_admin_review_slot(app: Application) {
    // An ordinary approver can go first. Another ordinary approver cannot
    // fill the remaining slot or add a decision that would count later.
    let workspace = company_fixture().await;
    identity::actor_in_workspace("company-third", workspace, "approver")
        .await
        .unwrap();
    let approval = Uuid::new_v4().to_string();
    laravel::db::query!(
        "INSERT INTO approval_requests
            (id,workspace_id,requester_id,title,description,type,required_approvals,requires_admin_approval)
         VALUES ({approval},{workspace},'company-requester','Exposure','', 'action',2,true)"
    ).statement().await.unwrap();
    let pending = json!({"decision_url":format!("/api/v1/workspaces/{workspace}/approvals/{approval}/decide")});
    let first = decide_company(&app, &pending, "company-first", "approved", 200).await;
    assert_eq!(first["status"], "partially_approved");
    let denied = decide_company(&app, &pending, "company-third", "approved", 403).await;
    assert_eq!(denied["code"], "approval_role_required");
    let completed = decide_company(&app, &pending, "company-second", "approved", 200).await;
    assert_eq!(completed["status"], "approved");
    assert_eq!(completed["decisions"].as_array().unwrap().len(), 2);
}

#[laravel::test]
async fn document_trash_sharing_is_checked_on_every_affected_record(app: Application) {
    let workspace = company_fixture().await;
    let folder = Uuid::new_v4().to_string();
    let child = Uuid::new_v4().to_string();
    let denied = "company-first";
    laravel::db::query!(
        "INSERT INTO documents (id,workspace_id,title,content,author_id,is_folder,parent_id)
         VALUES ({folder},{workspace},'Proposed folder','','company-requester',true,NULL),
                ({child},{workspace},'Private child','','company-requester',false,{folder})"
    )
    .statement()
    .await
    .unwrap();
    laravel::db::query!(
        "INSERT INTO document_permissions (id,document_id,user_id,role)
         VALUES (gen_random_uuid()::text,{child},'company-second','viewer')"
    )
    .statement()
    .await
    .unwrap();
    let base = format!("/api/v1/workspaces/{workspace}");
    let pending = acting(
        app.delete(format!("{base}/documents/{folder}")),
        "company-requester",
    )
    .await;
    openapi::assert_response(
        &pending,
        "delete",
        "/workspaces/{workspace}/documents/{document}",
        202,
    );
    let pending = pending.json();
    assert_eq!(pending["approval"]["trash"]["item_count"], 2);
    acting(app.get(pending["approval_url"].as_str().unwrap()), denied)
        .await
        .assert_status(404);
    assert_eq!(
        acting(app.get(format!("{base}/approvals?type=trash")), denied)
            .await
            .json()["data"],
        json!([])
    );
    assert_eq!(
        acting(app.get(format!("{base}/approvals/counts")), denied)
            .await
            .json()["pending"],
        0
    );
    decide_company(&app, &pending, denied, "approved", 404).await;

    laravel::db::query!(
        "INSERT INTO document_permissions (id,document_id,user_id,role)
         VALUES (gen_random_uuid()::text,{child},{denied},'viewer')"
    )
    .statement()
    .await
    .unwrap();
    let result = decide_company(&app, &pending, denied, "approved", 200).await;
    assert_eq!(result["status"], "approved");
    assert!(result["details"].is_null());
    let audit = laravel::db::query!(
        "SELECT actor_id FROM authorization_ledger_entries
         WHERE workspace_id={workspace} AND action='trash.moved_to_trash' AND resource_id={folder}"
    )
    .select_one()
    .await
    .unwrap()
    .unwrap();
    assert_eq!(
        audit.try_get::<String>("actor_id").unwrap(),
        "company-requester"
    );
}

/// Seed the legacy scope fingerprint independently of the Avok receipt store.
async fn php_receipt(path: &str, workspace: Uuid, key: &str, status: i16, body: &str) {
    use sha2::{Digest, Sha256};
    let scope = json!([
        "company-requester",
        workspace,
        "DELETE",
        path.trim_start_matches('/'),
        key
    ])
    .to_string()
    .replace('/', r"\/");
    let scope_hash = hex::encode(Sha256::digest(scope));
    let payload_hash = hex::encode(Sha256::digest(b"[]"));
    laravel::db::query!(
        "INSERT INTO work_request_replays (scope_hash,payload_hash,status,body,expires_at)
         VALUES ({scope_hash},{payload_hash},{status},{body},CURRENT_TIMESTAMP + INTERVAL '1 hour')"
    )
    .statement()
    .await
    .unwrap();
}

#[laravel::test]
async fn php_purge_receipts_replay_before_and_after_the_shape_migration(app: Application) {
    // Seed old responses into the schema installed by Avok's migrations.
    let workspace = company_fixture().await;
    let (item, pending) = company_purge(&app, workspace).await;
    let path = format!("/api/v1/workspaces/{workspace}/tables/{item}/purge");
    let template = "/workspaces/{workspace}/tables/{table}/purge";
    let mut rewritten = pending.clone();
    rewritten["approval"]["required_approvals"] = json!(1);
    let mut older = rewritten.clone();
    for field in ["required_approvals", "trash", "decisions"] {
        older["approval"].as_object_mut().unwrap().remove(field);
    }
    for (key, body) in [("before-shape", older), ("after-shape", rewritten.clone())] {
        php_receipt(&path, workspace, key, 202, &body.to_string()).await;
        let replay = acting(app.delete(&path), "company-requester")
            .header("Idempotency-Key", key)
            .await;
        openapi::assert_response(&replay, "delete", template, 202);
        assert_eq!(replay.json(), rewritten);
    }

    // PHP successfully removed the file before cutover. Avok can replay
    // that 204 after the rows and original storage claim have disappeared.
    let file = Uuid::new_v4();
    let path = format!("/api/v1/workspaces/{workspace}/files/{file}/purge");
    php_receipt(&path, workspace, "php-file", 204, "").await;
    let replay = acting(app.delete(path), "company-requester")
        .header("Idempotency-Key", "php-file")
        .await;
    openapi::assert_response(
        &replay,
        "delete",
        "/workspaces/{workspace}/files/{file}/purge",
        204,
    );
}
