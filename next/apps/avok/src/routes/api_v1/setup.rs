//! First-run status and provisioning routes.

use laravel::routing::Router;
use crate::http::handlers::api_v1::setup;

/// Mount the installation bootstrap operations.
pub(super) fn register(router: &mut Router) {
    router.get("/setup", setup::show);
    router.post("/setup", setup::store);
}
