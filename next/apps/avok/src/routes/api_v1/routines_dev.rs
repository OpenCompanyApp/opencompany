//! Versioned routines and Developer tools routes.

use laravel::{http::Method, routing::Router};

use crate::http::handlers::api_v1::routines_dev as area;

/// Register all paths under the explicit workspace boundary.
pub(super) fn register(router: &mut Router) {
    router.prefix("/workspaces/{workspace}").group(|router| {
        router.get("/routine-schedule-preview", area::preview);
        router.post("/routine-deletions", area::bulk_delete);
        router.post("/routine-runs", area::start_bulk);
        router.get("/developer/tool-catalog", area::catalog);
        router.post("/developer/code-executions", area::console);
        router.prefix("/routines").group(|router| {
            router.get("/", area::index);
            router.post("/", area::store);
            router.get("/trash", area::trash);
            router.prefix("/{routine}").group(|router| {
                router.get("/", area::show);
                router.patch("/", area::patch);
                router.on(&[Method::DELETE], "/", area::trash_one);
                router.post("/restore", area::restore);
                router.on(&[Method::DELETE], "/purge", area::purge);
                router.get("/runs", area::runs);
                router.post("/runs", area::start);
                router.get("/script-revisions", area::revisions);
                router.get("/script-revisions/{revision}", area::revision);
            });
        });
    });
}
