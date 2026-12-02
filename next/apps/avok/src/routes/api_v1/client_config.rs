//! Public client boot configuration routes.

use laravel::routing::Router;

/// The public ClientConfig read needs neither a session nor a workspace.
pub(super) fn register(router: &mut Router) {
    router.get("/client-config", crate::http::handlers::api_v1::client_config::show);
}
