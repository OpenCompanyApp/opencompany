//! Work API contract and state-transition scenarios shared with the PHP SPA.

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

/// A wider exception is created in the same commit as the human answer and
/// uses only the server's pinned call, even when the approval is raced or retried.
#[laravel::test]
async fn approval_scope_pins_one_call_and_denies_widening_for_purge(app: Application) {
    let workspace = Uuid::new_v4();
    identity::actor_in_workspace("scope-approver", workspace, "approver")
        .await
        .unwrap();
    laravel::db::query!(
        "INSERT INTO users (id, name, type, workspace_id) VALUES ('scope-agent', 'Agent', 'agent', {workspace})"
    ).insert().await.unwrap();

    let task = Uuid::new_v4();
    let run = Uuid::new_v4();
    laravel::db::query!(
        "INSERT INTO tasks (id, workspace_id, title, requester_id) VALUES ({task}, {workspace}, 'Task', 'scope-approver')"
    ).insert().await.unwrap();
    laravel::db::query!(
        "INSERT INTO agent_runs (id, workspace_id, task_id, kind, agent_id)
         VALUES ({run}, {workspace}, {task}, 'assigned_task', 'scope-agent')"
    )
    .insert()
    .await
    .unwrap();

    let pin = "a".repeat(64);
    let expired = "2001-01-01T00:00:00Z";
    let future = "2099-01-01T00:00:00Z";
    for (class, choice, expiry, expected) in [
        ("purge", "always", None, 422),
        ("exposure_widening", "always", None, 422),
        ("structural", "always", None, 422),
        ("external_send", "until", Some(expired), 422),
        ("external_send", "once", None, 200),
        ("external_send", "run", None, 200),
        ("external_send", "task", None, 200),
        ("external_send", "until", Some(future), 200),
        ("external_send", "always", None, 200),
    ] {
        let id = Uuid::new_v4().to_string();
        let data = json!({
            "runtime": {"run_id":run, "surface":"provider", "sequence":"1", "signature":"old"},
            "pin": {"tool":"scope_tool","action_class":class,"digest":pin},
        })
        .to_string();
        laravel::db::query!(
            "INSERT INTO approval_requests (id, workspace_id, title, description, type, requester_id, tool_execution_context, created_at)
             VALUES ({id}, {workspace}, 'Review', '', 'action', 'scope-agent', CAST({data} AS JSON), now())"
        ).insert().await.unwrap();
        let path = format!("/api/v1/workspaces/{workspace}/approvals/{id}/decide");
        let mut body = json!({"decision":"approved","scope":choice});
        if let Some(expiry) = expiry {
            body["expires_at"] = json!(expiry);
        }
        let answer = acting(app.post(&path), "scope-approver")
            .json(body.clone())
            .await;
        assert_work(&answer, "post", "/approvals/{approval}/decide", expected);
        if expected == 200 {
            assert_eq!(answer.json()["scope"], choice);
            acting(app.post(&path), "scope-approver")
                .json(body)
                .await
                .assert_status(409);
        }
    }

    // GIN-2877 parity: a time-limited exception needs a UTC `Z` expiry. Missing, numeric
    // offset and lowercase-z values all fail on `expires_at` with the shared message, and
    // the approval stays pending so a corrected request can still resolve it.
    let id = Uuid::new_v4().to_string();
    let data = json!({
        "runtime": {"run_id":run, "surface":"provider", "sequence":"1", "signature":"old"},
        "pin": {"tool":"scope_tool","action_class":"external_send","digest":pin},
    })
    .to_string();
    laravel::db::query!(
        "INSERT INTO approval_requests (id, workspace_id, title, description, type, requester_id, tool_execution_context, created_at)
         VALUES ({id}, {workspace}, 'Review', '', 'action', 'scope-agent', CAST({data} AS JSON), now())"
    ).insert().await.unwrap();
    let path = format!("/api/v1/workspaces/{workspace}/approvals/{id}/decide");
    for expiry in [
        None,
        Some(json!("2099-01-01T02:00:00+02:00")),
        Some(json!("2099-01-01T00:00:00z")),
        Some(json!(4_102_444_800_u64)),
    ] {
        let mut body = json!({"decision":"approved","scope":"until"});
        if let Some(expiry) = expiry {
            body["expires_at"] = expiry;
        }
        let answer = acting(app.post(&path), "scope-approver").json(body).await;
        assert_work(&answer, "post", "/approvals/{approval}/decide", 422);
        assert_eq!(
            answer.json()["errors"]["expires_at"][0],
            "Enter an RFC 3339 expiry."
        );
    }

    let grants = laravel::db::query!(
        "SELECT COUNT(*) FROM policy_grants WHERE workspace_id = {workspace} AND agent_id = 'scope-agent' AND exact_call = {pin}
         AND ((scope = 'run' AND run_id = {run}) OR (scope = 'task' AND task_id = {task})
           OR (scope = 'until' AND expires_at > now()) OR scope = 'always')"
    ).scalar::<i64>().await.unwrap();
    assert_eq!(grants, Some(4));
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

    let path = format!("{base}/agent-runs/{run}");
    let list = acting(app.get(format!("{base}/agent-runs")), actor).await;
    assert_work(&list, "get", "/agent-runs", 200);
    assert_eq!(list.json()["data"][0]["id"], run.to_string());
    let shown = acting(app.get(&path), actor).await;
    assert_work(&shown, "get", "/agent-runs/{run}", 200);
    assert_eq!(shown.json()["task_id"], task.to_string());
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
    let undo = acting(app.post(format!("{path}/revert")), actor)
        .header("Idempotency-Key", "undo-changes")
        .await;
    assert_work(&undo, "post", "/agent-runs/{run}/revert", 200);
    assert_eq!(undo.json()["reverted"], 1);
    assert_eq!(undo.json()["conflicts"][0]["subject_id"], "human-edited");

    let people = acting(app.get(format!("{base}/work-participants")), actor).await;
    assert_work(&people, "get", "/work-participants", 200);
    assert_eq!(people.json()["data"][0]["id"], actor);
    let status = acting(app.get(format!("{base}/work-status")), actor).await;
    assert_work(&status, "get", "/work-status", 200);

    let usage = acting(app.get(format!("{base}/token-usage?period=all")), actor).await;
    assert_work(&usage, "get", "/token-usage", 200);
    assert_eq!(usage.json()["summary"]["prompt_tokens"], 3);
    acting(
        app.get(format!("{base}/token-usage?period=yesterday")),
        actor,
    )
    .await
    .assert_status(422);
}
