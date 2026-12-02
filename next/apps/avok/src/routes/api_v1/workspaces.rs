//! Workspaces routes from the API contract.

use laravel::routing::Router;
use crate::http::handlers::api_v1::workspaces;

/// Mount discovery, provisioning and authorized workspace reads.
pub(super) fn register(router: &mut Router) {
    router.get("/workspaces", workspaces::index);
    router.post("/workspaces", workspaces::store);
    router.get("/workspaces/{workspace}", workspaces::show);
}
