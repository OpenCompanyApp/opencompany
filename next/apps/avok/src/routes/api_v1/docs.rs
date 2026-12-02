//! Document routes from the API contract.

use crate::http::handlers::api_v1::docs;
use laravel::routing::Router;

/// Mount the workspace document tree and its subresources.
pub(super) fn register(router: &mut Router) {
    router
        .prefix("/workspaces/{workspace}/documents")
        .group(|router| {
            router.get("/", docs::index);
            router.post("/", docs::create);
            router.get("/search", docs::search);
            router.prefix("/{document}").group(|router| {
                router.get("/", docs::show);
                router.patch("/", docs::update);
                router.delete("/", docs::trash);
                router.post("/restore", docs::restore);
                router.get("/comments", docs::comments);
                router.post("/comments", docs::create_comment);
                router.get("/comments/{comment}", docs::comment);
                router.patch("/comments/{comment}", docs::update_comment);
                router.delete("/comments/{comment}", docs::delete_comment);
                router.get("/versions", docs::versions);
                router.get("/versions/{version}", docs::version);
                router.post("/versions/{version}/restore", docs::restore_version);
            });
        });
}
