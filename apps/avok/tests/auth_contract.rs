//! Exercise the shared extractors through real Laravel session and route middleware.

use app::{
    http::auth::{AuthorizedWorkspace, Principal},
    testing::configure,
};
use laravel::{foundation::Application, testing::prelude::*};
use serde_json::json;
use uuid::Uuid;

#[path = "support/identity.rs"]
mod identity;

use identity::actor_in_workspace;

fn create() -> Application {
    configure()
        .with_routing(|routing, _| {
            routing.api(|router| {
                router
                    .middleware(laravel::cookie::EncryptCookies::default())
                    .middleware(laravel::session::StartSession)
                    .group(|router| {
                        router.get("/v1/contract/workspaces/{workspace}", read);
                        router.post("/v1/contract/workspaces/{workspace}", read);
                    });
            });
        })
        .refresh_database()
        .create()
}

async fn read(workspace: AuthorizedWorkspace, principal: Principal) -> String {
    format!("{}:{}", workspace.scope().id(), principal.id())
}

#[laravel::test(app = create)]
async fn workspace_extractors_distinguish_visibility_from_write_access(app: Application) {
    // A real member may read, while writes still pass through the engine.
    let workspace = Uuid::new_v4();
    let foreign = Uuid::new_v4();
    let actor = Uuid::new_v4().to_string();
    actor_in_workspace(&actor, workspace, "viewer")
        .await
        .unwrap();
    actor_in_workspace("another-member", foreign, "member")
        .await
        .unwrap();

    let path = |id| format!("/api/v1/contract/workspaces/{id}");
    app.get(path(workspace)).await.assert_status(401);
    app.get(path(workspace))
        .with_session(app::testing::acting_as(&actor))
        .await
        .assert_ok()
        .assert_see(&format!("{workspace}:{actor}"));
    app.post(path(workspace))
        .with_session(app::testing::acting_as(&actor))
        .await
        .assert_status(403)
        .assert_json_path("code", "role_read_only");

    // A real foreign tenant, a nonexistent tenant and a malformed path match.
    for path in [
        path(foreign),
        path(Uuid::new_v4()),
        "/api/v1/contract/workspaces/bad-id".into(),
    ] {
        app.get(path)
            .with_session(app::testing::acting_as(&actor))
            .await
            .assert_status(404)
            .assert_exact_json(json!({"message": "Not found.", "code": "not_found"}));
    }

    // Authorization headers cannot fall back to an ambient browser login.
    app.get(path(workspace))
        .with_session(app::testing::acting_as(&actor))
        .header("authorization", "Bearer invalid")
        .await
        .assert_status(401);
}
