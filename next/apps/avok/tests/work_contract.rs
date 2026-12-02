//! Work API contract and state-transition scenarios shared with the PHP SPA.

use laravel::{foundation::Application, testing::{MakesHttpRequests, TestRequest}};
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
    for (actor, role) in [("requester", "admin"), ("member", "member"), ("approver", "approver")] {
        identity::actor_in_workspace(actor, workspace, role).await.unwrap();
    }
    identity::actor_in_workspace("approver", other, "admin").await.unwrap();
    let id = Uuid::new_v4().to_string();
    laravel::db::query!(
        "INSERT INTO approval_requests (id, workspace_id, title, description, type, status, requester_id, created_at)
         VALUES ({id}, {workspace}, 'Review', '', 'access', 'pending', 'requester', CURRENT_TIMESTAMP)"
    ).insert().await.unwrap();

    let other_record = format!("/api/v1/workspaces/{other}/approvals/{id}/decision");
    acting(app.post(other_record), "approver").json(json!({"decision":"approved"})).await.assert_status(404);

    const PATH: &str = "/workspaces/{workspace}/approvals/{approval}/decision";
    let record = format!("/api/v1/workspaces/{workspace}/approvals/{id}/decision");
    for (actor, code) in [("requester", "approval_self_resolution_forbidden"), ("member", "approval_role_required")] {
        let response = acting(app.post(&record), actor).json(json!({"decision":"approved"})).await;
        openapi::assert_response(&response, "post", PATH, 403);
        assert_eq!(response.json()["code"], code);
    }

    let response = acting(app.post(&record), "approver").json(json!({"decision":"rejected"})).await;
    openapi::assert_response(&response, "post", PATH, 200);
    assert_eq!(response.json()["responder_id"], "approver");
    assert_eq!(response.json()["can_resolve"], false);
    let response = acting(app.post(&record), "approver").json(json!({"decision":"approved"})).await;
    openapi::assert_response(&response, "post", PATH, 409);
}
