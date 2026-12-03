//! Routes described by the Work OpenAPI area.

use crate::http::handlers::api_v1::work::{activity, approvals, reports, runs, steps, tasks};
use laravel::{http::Method, routing::Router};

/// Mount Work under the shared browser session and workspace write middleware.
pub(super) fn register(router: &mut Router) {
    router.prefix("/workspaces/{workspace}").group(|router| {
        router.get("/work-participants", reports::participants);
        router.get("/work-status", reports::status);
        router.get("/token-usage", reports::usage);
        router.get("/agent-runs", runs::index);
        router.get("/agent-runs/{run}", runs::show);
        router.post("/agent-runs/{run}/revert", runs::revert);
        router.get("/activity", activity::index);
        router.get("/tasks", tasks::index);
        router.post("/tasks", tasks::store_task);
        router.get("/tasks/counts", tasks::counts);
        router.get("/tasks/{task}", tasks::show);
        router.on(&[Method::PATCH], "/tasks/{task}", tasks::patch_task);
        router.on(&[Method::DELETE], "/tasks/{task}", tasks::remove_task);
        router.post("/tasks/{task}/transition", tasks::transition);
        router.get("/tasks/{task}/subtasks", tasks::subtasks);
        router.get("/tasks/{task}/steps", steps::index);
        router.post("/tasks/{task}/steps", steps::store_step);
        router.get("/tasks/{task}/steps/{step}", steps::show);
        router.on(
            &[Method::PATCH],
            "/tasks/{task}/steps/{step}",
            steps::patch_step,
        );
        router.post("/tasks/{task}/steps/{step}/complete", steps::complete);
        router.get("/approvals", approvals::index);
        router.post("/approvals", approvals::store_approval);
        router.get("/approvals/counts", approvals::counts);
        router.get("/approvals/{approval}", approvals::show);
        router.post("/approvals/{approval}/decide", approvals::decide);
    });
}
