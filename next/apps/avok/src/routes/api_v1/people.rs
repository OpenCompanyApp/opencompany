//! Routes for the OpenAPI People area.

use laravel::routing::Router;
use crate::http::handlers::api_v1::people;

pub(super) fn register(router: &mut Router) {
    router.prefix("/workspaces/{workspace}/people").group(|router| {
        router.get("/", people::list);
        router.get("/{person}", people::show);
        router.put("/me/presence", people::presence);
    });
}
