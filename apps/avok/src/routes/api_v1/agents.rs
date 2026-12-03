//! Routes for the OpenAPI Agents area.

use laravel::{http::Method, routing::Router};

use crate::http::handlers::api_v1::agents;

/// Register the literal tools route before the parameterized access scope.
pub(super) fn register(router: &mut Router) {
    router.prefix("/workspaces/{workspace}").group(|router| {
        router.get("/agent-models", agents::models);
        router.get("/agents", agents::list);
        router.post("/agents", agents::provision);
        router.prefix("/agents/{agent}").group(|router| {
            router.get("/", agents::show);
            router.patch("/", agents::edit_profile);
            router.on(&[Method::DELETE], "/", agents::remove);
            router.get("/overview", agents::overview);
            router.get("/identity-files", agents::files);
            router.put("/identity-files/{kind}", agents::replace_file);
            router.put("/grants/tools", agents::tools);
            router.put("/grants/{scope}", agents::grants);
        });
    });
}
