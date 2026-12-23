//! Exercise the routines and Developer OpenAPI operations through Avok.

use laravel::{
    str::Uuid,
    testing::{TestRequest, TestResponse, prelude::*},
};
use serde_json::{Value, json};

#[path = "support/identity.rs"]
mod identity;
#[path = "support/openapi.rs"]
mod openapi;
use identity::actor_in_workspace;
use openapi::assert_response as conforms;

const COLLECTION: &str = "/workspaces/{workspace}/routines";
const ROUTINE: &str = "/workspaces/{workspace}/routines/{routine}";
const RUNS: &str = "/workspaces/{workspace}/routines/{routine}/runs";
const START: &str = "/workspaces/{workspace}/routines/{routine}/run";
const TRASH: &str = "/workspaces/{workspace}/routines/trash";
const RESTORE: &str = "/workspaces/{workspace}/routines/{routine}/restore";
const PURGE: &str = "/workspaces/{workspace}/routines/{routine}/purge";
const DELETE_MANY: &str = "/workspaces/{workspace}/routines/bulk-trash";
const START_MANY: &str = "/workspaces/{workspace}/routines/bulk-run";
const SCHEDULE: &str = "/workspaces/{workspace}/routine-schedule-preview";
const REVISIONS: &str = "/workspaces/{workspace}/routines/{routine}/script-revisions";
const REVISION: &str = "/workspaces/{workspace}/routines/{routine}/script-revisions/{revision}";
const CATALOG: &str = "/workspaces/{workspace}/developer/tool-catalog";
const CONSOLE: &str = "/workspaces/{workspace}/developer/execute-code";
const OWNER: &str = "routine-owner";

fn acting(request: TestRequest, actor: &str) -> TestRequest {
    request
        .with_session(app::testing::acting_as(actor))
        .with_session(json!({"_token": "routine-test-xsrf"}))
        .header("x-xsrf-token", "routine-test-xsrf")
}

fn id(response: &TestResponse) -> String {
    response.json()["id"]
        .as_str()
        .expect("resource ID")
        .to_owned()
}

async fn insert_agent(workspace: Uuid, status: &str) -> String {
    let agent = Uuid::new_v4().to_string();
    laravel::db::query!(
        "INSERT INTO public.users (id, name, type, status, workspace_id)
         VALUES ({agent}, 'Test Agent', 'agent', {status}, {workspace})"
    )
    .insert()
    .await
    .unwrap();
    agent
}

fn input(agent: &str, name: &str) -> Value {
    json!({"agent_id": agent, "name": name, "instructions": "Summarize yesterday.", "cron_expression": "0 9 * * *"})
}

async fn create(app: &Application, base: &str, key: &str, body: Value) -> TestResponse {
    acting(app.post(format!("{base}/routines")), OWNER)
        .header("idempotency-key", key)
        .json(body)
        .await
}

#[laravel::test]
async fn definitions_use_scoped_idempotency_versions_and_bidirectional_cursors(app: Application) {
    let workspace = Uuid::new_v4();
    let foreign = Uuid::new_v4();
    actor_in_workspace(OWNER, workspace, "admin").await.unwrap();
    actor_in_workspace("outsider", foreign, "member")
        .await
        .unwrap();
    actor_in_workspace("viewer", workspace, "viewer")
        .await
        .unwrap();
    let agent = insert_agent(workspace, "offline").await;
    let foreign_agent = insert_agent(foreign, "offline").await;
    let base = format!("/api/v1/workspaces/{workspace}");
    let payload = input(&agent, "Alpha");
    let created = create(&app, &base, "create-alpha", payload.clone()).await;
    conforms(&created, "post", COLLECTION, 201).assert_json_path("version", 1);
    let alpha = id(&created);
    let repeated = create(&app, &base, "create-alpha", payload).await;
    conforms(&repeated, "post", COLLECTION, 201);
    assert_eq!(created.json(), repeated.json());
    let conflict = create(&app, &base, "create-alpha", input(&agent, "Different")).await;
    conforms(&conflict, "post", COLLECTION, 409);
    let bad_assignment = create(
        &app,
        &base,
        "foreign-agent",
        input(&foreign_agent, "Foreign"),
    )
    .await;
    conforms(&bad_assignment, "post", COLLECTION, 404);
    let other = create(&app, &base, "create-bravo", input(&agent, "Bravo")).await;
    conforms(&other, "post", COLLECTION, 201);

    let url = format!("{base}/routines/{alpha}");
    conforms(&app.get(&url).await, "get", ROUTINE, 401);
    conforms(
        &acting(app.get(&url), "outsider").await,
        "get",
        ROUTINE,
        404,
    );
    let forbidden = acting(app.patch(&url), "viewer")
        .json(json!({"name": "Blocked"}))
        .await;
    conforms(&forbidden, "patch", ROUTINE, 403).assert_json_path("code", "role_read_only");
    let show = acting(app.get(&url), OWNER).await;
    conforms(&show, "get", ROUTINE, 200).assert_json_path("agent.name", "Test Agent");
    let pause = acting(app.patch(&url), OWNER)
        .json(json!({"is_active": false, "notify": "if_new"}))
        .await;
    conforms(&pause, "patch", ROUTINE, 200)
        .assert_json_path("version", 1)
        .assert_json_path("is_active", false);
    let change = acting(app.patch(&url), OWNER)
        .json(json!({"instructions": "New prompt", "is_active": true}))
        .await;
    conforms(&change, "patch", ROUTINE, 200)
        .assert_json_path("version", 2)
        .assert_json_path("is_active", true);

    let first = acting(app.get(format!("{base}/routines?limit=1")), OWNER).await;
    conforms(&first, "get", COLLECTION, 200).assert_json_path("data.0.id", &alpha);
    let next = first.json()["meta"]["next_cursor"]
        .as_str()
        .unwrap()
        .to_owned();
    let second = acting(
        app.get(format!("{base}/routines?limit=1&cursor={next}")),
        OWNER,
    )
    .await;
    conforms(&second, "get", COLLECTION, 200).assert_json_path("data.0.id", id(&other));
    let previous = second.json()["meta"]["prev_cursor"]
        .as_str()
        .unwrap()
        .to_owned();
    let back = acting(
        app.get(format!("{base}/routines?limit=1&cursor={previous}")),
        OWNER,
    )
    .await;
    assert_eq!(back.json(), first.json());
    let invalid = acting(app.get(format!("{base}/routines?cursor=junk")), OWNER).await;
    conforms(&invalid, "get", COLLECTION, 422);
}

#[laravel::test]
async fn dispatch_history_and_trash_preserve_the_owner_and_work_tasks(app: Application) {
    let workspace = Uuid::new_v4();
    actor_in_workspace(OWNER, workspace, "admin").await.unwrap();
    actor_in_workspace("runner", workspace, "member")
        .await
        .unwrap();
    let agent = insert_agent(workspace, "offline").await;
    let base = format!("/api/v1/workspaces/{workspace}");
    let first = id(&create(&app, &base, "run-first", input(&agent, "First")).await);
    let paused = id(&create(&app, &base, "run-paused", input(&agent, "Paused")).await);
    let first_url = format!("{base}/routines/{first}");
    let paused_url = format!("{base}/routines/{paused}");
    acting(app.patch(&paused_url), OWNER)
        .json(json!({"is_active": false}))
        .await
        .assert_status(200);
    let runs = format!("{first_url}/runs");
    for _ in 0..2 {
        let start = acting(app.post(format!("{first_url}/run")), "runner")
            .header("idempotency-key", "start-one")
            .await;
        conforms(&start, "post", START, 202)
            .assert_json_path("triggered", 1)
            .assert_json_path("skipped", 0);
    }
    let batch = acting(app.post(format!("{base}/routines/bulk-run")), "runner")
        .header("idempotency-key", "start-many")
        .json(json!({"routine_ids": [first, paused]}))
        .await;
    conforms(&batch, "post", START_MANY, 202)
        .assert_json_path("triggered", 1)
        .assert_json_path("skipped", 1);
    // The creation timestamp, rather than a random task UUID, leads the cursor.
    laravel::db::query!(
        "UPDATE public.tasks SET created_at = TIMESTAMP '2026-01-01' +
            (context->>'run_number')::integer * INTERVAL '1 second'
         WHERE workspace_id = {workspace} AND context->>'routine_id' = {first}"
    )
    .update()
    .await
    .unwrap();
    let page = acting(app.get(format!("{runs}?limit=1")), OWNER).await;
    conforms(&page, "get", RUNS, 200).assert_json_path("data.0.run_number", 2);
    let cursor = page.json()["meta"]["next_cursor"]
        .as_str()
        .unwrap()
        .to_owned();
    let next = acting(app.get(format!("{runs}?limit=1&cursor={cursor}")), OWNER).await;
    conforms(&next, "get", RUNS, 200).assert_json_path("data.0.run_number", 1);

    let history = acting(app.get(&runs), OWNER).await;
    conforms(&history, "get", RUNS, 200);
    let rows = history.json()["data"].as_array().unwrap().clone();
    assert_eq!(rows.len(), 2);

    let task: Uuid = rows[0]["id"].as_str().unwrap().parse().unwrap();
    let principal = laravel::db::query!(
        "SELECT on_behalf_of_user_id FROM public.agent_runs WHERE workspace_id = {workspace} AND task_id = {task}"
    ).select_one().await.unwrap().unwrap();
    assert_eq!(
        principal.try_get::<String>("on_behalf_of_user_id").unwrap(),
        OWNER
    );
    let builtin = "telegram-digest-fixture";
    laravel::db::query!(
        "INSERT INTO public.routines (id, workspace_id, name, kind, built_in_key, cron_expression)
         VALUES ({builtin}, {workspace}, 'Digest', 'builtin', 'telegram.digest', '@daily')"
    )
    .insert()
    .await
    .unwrap();
    conforms(
        &acting(app.delete(format!("{base}/routines/{builtin}")), OWNER).await,
        "delete",
        ROUTINE,
        422,
    );
    conforms(
        &acting(app.delete(&first_url), OWNER).await,
        "delete",
        ROUTINE,
        204,
    );
    let batch_delete = acting(app.post(format!("{base}/routines/bulk-trash")), OWNER)
        .json(json!({"routine_ids": [builtin, paused]}))
        .await;
    conforms(&batch_delete, "post", DELETE_MANY, 200).assert_json_path("deleted", 1);
    let trash = acting(app.get(format!("{base}/routines/trash")), OWNER).await;
    conforms(&trash, "get", TRASH, 200);
    assert_eq!(trash.json()["data"].as_array().unwrap().len(), 2);
    conforms(
        &acting(app.post(format!("{first_url}/restore")), OWNER).await,
        "post",
        RESTORE,
        204,
    );
    assert_eq!(
        acting(app.get(&runs), OWNER).await.json()["data"],
        json!(rows)
    );

    let purge = format!("{paused_url}/purge");
    let requested = acting(app.delete(&purge), OWNER)
        .header("Idempotency-Key", "review-routine-purge")
        .await;
    conforms(&requested, "delete", PURGE, 202);
    let response = requested.json();
    assert_eq!(response["approval"]["purge"]["area"], "routines");
    let reviewer = "routine-purge-reviewer";
    actor_in_workspace(reviewer, workspace, "approver")
        .await
        .unwrap();
    let review = acting(
        app.post(response["decision_url"].as_str().unwrap()),
        reviewer,
    )
    .json(json!({"decision":"approved"}))
    .await;
    conforms(
        &review,
        "post",
        "/workspaces/{workspace}/approvals/{approval}/decide",
        200,
    );
    assert!(review.json()["purge"]["completed_at"].is_string());

    laravel::db::query!(
        "UPDATE public.workspaces SET governance_preset = 'personal' WHERE id = {workspace}"
    )
    .update()
    .await
    .unwrap();
    acting(app.delete(&first_url), OWNER)
        .await
        .assert_status(204);
    let direct = format!("{first_url}/purge");
    for _ in 0..2 {
        let response = acting(app.delete(&direct), OWNER)
            .header("Idempotency-Key", "direct-routine-purge")
            .await;
        conforms(&response, "delete", PURGE, 204);
    }
}

#[laravel::test]
async fn tick_records_each_slot_once_even_if_the_same_slot_is_encountered_again(app: Application) {
    let workspace = Uuid::new_v4();
    actor_in_workspace(OWNER, workspace, "admin").await.unwrap();
    let agent = insert_agent(workspace, "offline").await;
    let base = format!("/api/v1/workspaces/{workspace}");
    let routine = id(&create(&app, &base, "scheduled", input(&agent, "Scheduled")).await);

    for _ in 0..2 {
        laravel::db::query!(
            "UPDATE public.routines SET next_run_at = '2026-01-01 09:00:00'
             WHERE workspace_id = {workspace} AND id = {routine}"
        )
        .update()
        .await
        .unwrap();
        app.command("routines:tick").await.assert_successful();
    }
    let records = laravel::db::query!(
        "SELECT e.id, e.causality_id, a.causality_id AS run_causality,
                a.causality_depth, a.on_behalf_of_user_id, t.context
         FROM public.workspace_events e
         JOIN public.agent_runs a ON a.workspace_id = e.workspace_id
         JOIN public.tasks t ON t.id = a.task_id
         WHERE e.workspace_id = {workspace} AND e.type = 'routine.triggered'"
    )
    .select()
    .await
    .unwrap();
    assert_eq!(records.len(), 1);
    let event = &records[0];
    assert_eq!(
        event.try_get::<Uuid>("causality_id").unwrap(),
        event.try_get::<Uuid>("run_causality").unwrap()
    );
    assert_eq!(event.try_get::<i16>("causality_depth").unwrap(), 1);
    assert_eq!(
        event.try_get::<String>("on_behalf_of_user_id").unwrap(),
        OWNER
    );
    assert_eq!(
        event.try_get::<Value>("context").unwrap()["trigger_event_id"],
        json!(event.try_get::<Uuid>("id").unwrap())
    );
}

/// A schedule has no authority of its own. Every slot needs an owner who may
/// still write here, and a routine that keeps failing stops.
#[laravel::test]
async fn schedule_starts_no_run_after_its_owner_loses_access(app: Application) {
    let workspace = Uuid::new_v4();
    actor_in_workspace(OWNER, workspace, "admin").await.unwrap();
    let agent = insert_agent(workspace, "offline").await;
    let base = format!("/api/v1/workspaces/{workspace}");
    let routine = id(&create(&app, &base, "orphaned", input(&agent, "Orphaned")).await);

    for slot in 1..=5 {
        if slot == 1 {
            laravel::db::query!(
                "UPDATE public.workspace_members SET role = 'viewer'
                 WHERE workspace_id = {workspace} AND user_id = {OWNER}"
            )
            .update()
            .await
            .unwrap();
        } else if slot == 2 {
            laravel::db::query!(
                "DELETE FROM public.workspace_members
                 WHERE workspace_id = {workspace} AND user_id = {OWNER}"
            )
            .delete()
            .await
            .unwrap();
        }
        laravel::db::query!(
            "UPDATE public.routines SET next_run_at = make_timestamp(2026, 1, {slot}, 9, 0, 0)
             WHERE workspace_id = {workspace} AND id = {routine}"
        )
        .update()
        .await
        .unwrap();
        app.command("routines:tick").await.assert_successful();
        let state = laravel::db::query!(
            "SELECT is_active, consecutive_failures,
                    (SELECT count(*) FROM public.agent_runs WHERE workspace_id = {workspace}) AS runs
             FROM public.routines WHERE workspace_id = {workspace} AND id = {routine}"
        )
        .select_one()
        .await
        .unwrap()
        .unwrap();
        assert_eq!(state.try_get::<i64>("runs").unwrap(), 0);
        assert_eq!(state.try_get::<i32>("consecutive_failures").unwrap(), slot);
        assert_eq!(state.try_get::<bool>("is_active").unwrap(), slot < 5);
    }
}

#[laravel::test]
async fn cron_and_developer_diagnostics_follow_the_contract(app: Application) {
    let workspace = Uuid::new_v4();
    actor_in_workspace(OWNER, workspace, "admin").await.unwrap();
    let base = format!("/api/v1/workspaces/{workspace}");
    let schedule = format!("{base}/routine-schedule-preview");
    let preview = acting(
        app.get(format!(
            "{schedule}?cron_expression=0+9+*+*+*&timezone=Europe%2FBrussels"
        )),
        OWNER,
    )
    .await;
    conforms(&preview, "get", SCHEDULE, 200);
    assert_eq!(preview.json()["next_runs"].as_array().unwrap().len(), 5);
    for invalid in [
        "cron_expression=bad&timezone=bad",
        "cron_expression=0+9+31+2+*",
    ] {
        conforms(
            &acting(app.get(format!("{schedule}?{invalid}")), OWNER).await,
            "get",
            SCHEDULE,
            422,
        );
    }
    let catalog = format!("{base}/developer/tool-catalog");
    let empty = acting(app.get(&catalog), OWNER).await;
    conforms(&empty, "get", CATALOG, 200).assert_json_path("groups", json!([]));
    insert_agent(workspace, "idle").await;
    let catalog = acting(app.get(&catalog), OWNER).await;
    conforms(&catalog, "get", CATALOG, 200)
        .assert_json_path("groups.0.code_namespace", "routine")
        .assert_json_path("static_docs.0.slug", "overview")
        .assert_json_path("static_docs.0.title", "Code Mode: restricted Ruby");

    let url = format!("{base}/developer/execute-code");
    let invoke = |body| acting(app.post(&url), OWNER).json(body);
    conforms(&invoke(json!({"mode": "bad"})).await, "post", CONSOLE, 422);
    if std::env::var_os("RUBY_ENGINE_BINARY").is_none() {
        // The production-shaped response also works when the engine is absent.
        let unavailable = invoke(json!({"code": "42"})).await;
        conforms(&unavailable, "post", CONSOLE, 200);
        return;
    }
    let valid = invoke(json!({"code": "puts 'hello'; 6 * 7", "mode": "validate"})).await;
    conforms(&valid, "post", CONSOLE, 200)
        .assert_json_path("output", "")
        .assert_json_path("error", Value::Null);
    let executed = invoke(json!({"code": "puts 'hello'; 6 * 7"})).await;
    conforms(&executed, "post", CONSOLE, 200).assert_json_path("return_value", 42);
    // A validation failure supplies a repair hint while keeping prior lines
    // from running, even if they would have written to the console.
    let syntax =
        invoke(json!({"code": "puts 'before error'\n[1, ,2]\n", "mode": "validate"})).await;
    conforms(&syntax, "post", CONSOLE, 200)
        .assert_json_path("output", "")
        .assert_json_path("error.line", 2)
        .assert_json_path(
            "error.suggestion",
            "Check the highlighted source and validate again before running.",
        );
    let denied = invoke(json!({"code": "app.routine.context()"})).await;
    conforms(&denied, "post", CONSOLE, 200).assert_json_path("error.effect_status", "none");
}

#[laravel::test]
async fn script_revisions_are_immutable_and_a_callback_uses_the_run_principal(app: Application) {
    if std::env::var_os("RUBY_ENGINE_BINARY").is_none() {
        return; // CI provisions the pinned engine before running this scenario.
    }
    let workspace = Uuid::new_v4();
    actor_in_workspace(OWNER, workspace, "admin").await.unwrap();
    let agent = insert_agent(workspace, "idle").await;
    let base = format!("/api/v1/workspaces/{workspace}");
    let original = "app.routine.context()[\"routine_name\"]";
    let script = |source| json!({"agent_id": agent, "name": "Script", "kind": "script", "script": source, "cron_expression": "@daily"});
    let invalid = create(&app, &base, "invalid-source", script("def broken(")).await;
    conforms(&invalid, "post", COLLECTION, 422);
    let created = create(&app, &base, "create-script", script(original)).await;
    conforms(&created, "post", COLLECTION, 201).assert_json_path("version", 1);
    let url = format!("{base}/routines/{}", id(&created));
    let revisions = format!("{url}/script-revisions");
    let first = acting(app.get(&revisions), OWNER).await;
    conforms(&first, "get", REVISIONS, 200);
    let row = first.json()["data"][0].clone();
    assert!(row.get("source").is_none());
    let revision_id = row["id"].as_str().unwrap();

    let start = acting(app.post(format!("{url}/run")), OWNER)
        .header("idempotency-key", "execute-script")
        .await;
    conforms(&start, "post", START, 202)
        .assert_json_path("triggered", 1)
        .assert_json_path("skipped", 0);
    let history = acting(app.get(format!("{url}/runs")), OWNER).await;
    conforms(&history, "get", RUNS, 200)
        .assert_json_path("data.0.status", "completed")
        .assert_json_path("data.0.result.output", "Script");

    let status_events = laravel::db::query!(
        "SELECT public_payload FROM public.workspace_events
         WHERE workspace_id = {workspace} AND type = 'agent.status.updated' ORDER BY position"
    )
    .select()
    .await
    .unwrap();
    let statuses: Vec<Value> = status_events
        .iter()
        .map(|event| event.try_get::<Value>("public_payload").unwrap()["status"].clone())
        .collect();
    assert_eq!(statuses, vec![json!("working"), json!("idle")]);

    // A queued invocation may have been accepted against an earlier version.
    // Hold its first attempt by making the agent unavailable, then resume it
    // after editing. The old receipt must fence the newly supplied source.
    laravel::db::query!("UPDATE public.users SET status = 'offline' WHERE id = {agent}")
        .update()
        .await
        .unwrap();
    let queued = acting(app.post(format!("{url}/run")), OWNER)
        .header("idempotency-key", "delayed-script")
        .await;
    conforms(&queued, "post", START, 202);
    let waiting = laravel::db::query!(
        "SELECT id FROM public.agent_runs WHERE workspace_id = {workspace} AND status = 'waiting'"
    )
    .select_one()
    .await
    .unwrap()
    .unwrap();
    let run = waiting.try_get::<Uuid>("id").unwrap();

    let edit = acting(app.patch(&url), OWNER)
        .json(json!({"script": "puts 'second'"}))
        .await;
    conforms(&edit, "patch", ROUTINE, 200).assert_json_path("version", 2);
    laravel::db::query!("UPDATE public.users SET status = 'idle' WHERE id = {agent}")
        .update()
        .await
        .unwrap();
    let scope = app::models::workspace_scope::WorkspaceScope::new(workspace);
    assert!(
        app::domains::runtime::worker::ProcessAgentRun::queue_resume(&scope, run)
            .await
            .unwrap()
    );
    let fenced = app::models::runtime::find_run(&scope, run)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(fenced.status, "cancelled");
    assert_eq!(fenced.attempt_count, 0);

    let snapshot = acting(app.get(format!("{revisions}/{revision_id}")), OWNER).await;
    conforms(&snapshot, "get", REVISION, 200).assert_json_path("source", original);
    let other = id(&create(&app, &base, "other-routine", input(&agent, "Other")).await);
    let wrong = acting(
        app.get(format!(
            "{base}/routines/{other}/script-revisions/{revision_id}"
        )),
        OWNER,
    )
    .await;
    conforms(&wrong, "get", REVISION, 404);
}

#[laravel::test]
async fn routine_definitions_and_source_revisions_deny_foreign_workspace_access(_app: Application) {
    use app::models::{
        routines::{Routine, ScriptRevision},
        workspace_scope::{ScopedChanges, WorkspaceScope},
    };

    let workspace = Uuid::new_v4();
    let foreign = Uuid::new_v4();
    actor_in_workspace(OWNER, workspace, "admin").await.unwrap();
    actor_in_workspace(OWNER, foreign, "admin").await.unwrap();
    let routine = Uuid::new_v4().to_string();
    let revision = Uuid::new_v4();
    laravel::db::query!(
        "INSERT INTO public.routines (id, workspace_id, name, kind, cron_expression)
         VALUES ({routine}, {foreign}, 'Foreign', 'script', '@daily')"
    )
    .insert()
    .await
    .unwrap();
    laravel::db::query!(
        "INSERT INTO public.routine_script_revisions
         (id, workspace_id, routine_id, source, source_digest, status, created_at)
         VALUES ({revision}, {foreign}, {routine}, '42', 'fixture-digest', 'unadmitted', now())"
    )
    .insert()
    .await
    .unwrap();

    let denied = WorkspaceScope::new(workspace);
    let allowed = WorkspaceScope::new(foreign);
    assert!(
        allowed
            .find::<Routine>(routine.clone())
            .await
            .unwrap()
            .is_some()
    );
    assert!(
        denied
            .find::<Routine>(routine.clone())
            .await
            .unwrap()
            .is_none()
    );
    assert_eq!(
        WorkspaceScope::update::<Routine>(
            &denied,
            routine.clone(),
            ScopedChanges::default()
                .set(Routine::name, "forged")
                .unwrap()
        )
        .await
        .unwrap(),
        0
    );
    assert_eq!(
        WorkspaceScope::delete::<Routine>(&denied, routine)
            .await
            .unwrap(),
        0
    );
    assert!(
        allowed
            .find::<ScriptRevision>(revision)
            .await
            .unwrap()
            .is_some()
    );
    assert!(
        denied
            .find::<ScriptRevision>(revision)
            .await
            .unwrap()
            .is_none()
    );
    assert_eq!(
        WorkspaceScope::update::<ScriptRevision>(
            &denied,
            revision,
            ScopedChanges::default()
                .set(ScriptRevision::source, "forged")
                .unwrap()
        )
        .await
        .unwrap(),
        0
    );
    assert_eq!(
        WorkspaceScope::delete::<ScriptRevision>(&denied, revision)
            .await
            .unwrap(),
        0
    );
}

#[laravel::test]
async fn every_route_resolves_workspace_authority_before_the_operation(app: Application) {
    let workspace = Uuid::new_v4();
    let foreign = Uuid::new_v4();
    actor_in_workspace("viewer", workspace, "viewer")
        .await
        .unwrap();
    actor_in_workspace("outsider", foreign, "member")
        .await
        .unwrap();
    let base = format!("/api/v1/workspaces/{workspace}");
    let operations = [
        ("get", COLLECTION, "/routines"),
        ("post", COLLECTION, "/routines"),
        ("get", ROUTINE, "/routines/example"),
        ("patch", ROUTINE, "/routines/example"),
        ("delete", ROUTINE, "/routines/example"),
        ("get", TRASH, "/routines/trash"),
        ("post", RESTORE, "/routines/example/restore"),
        ("delete", PURGE, "/routines/example/purge"),
        ("get", RUNS, "/routines/example/runs"),
        ("post", START, "/routines/example/run"),
        ("get", REVISIONS, "/routines/example/script-revisions"),
        (
            "get",
            REVISION,
            "/routines/example/script-revisions/10000000-0000-4000-8000-000000000001",
        ),
        ("post", DELETE_MANY, "/routines/bulk-trash"),
        ("post", START_MANY, "/routines/bulk-run"),
        ("get", SCHEDULE, "/routine-schedule-preview"),
        ("get", CATALOG, "/developer/tool-catalog"),
        ("post", CONSOLE, "/developer/execute-code"),
    ];
    for (method, template, suffix) in operations {
        let path = format!("{base}{suffix}");
        let request = || match method {
            "get" => app.get(&path),
            "post" => app.post(&path),
            "patch" => app.patch(&path),
            "delete" => app.delete(&path),
            _ => panic!("fixture uses a documented HTTP method"),
        };
        let guest = request()
            .with_session(json!({"_token": "routine-test-xsrf"}))
            .header("x-xsrf-token", "routine-test-xsrf")
            .await;
        conforms(&guest, method, template, 401);
        let outsider = acting(request(), "outsider").await;
        conforms(&outsider, method, template, 404);
        if method != "get" {
            let denied = acting(request(), "viewer").await;
            conforms(&denied, method, template, 403).assert_json_path("code", "role_read_only");
        }
    }
}
