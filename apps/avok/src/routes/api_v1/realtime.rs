//! Routes for the Avok implementation of opencompany.stream/v1.

use laravel::routing::Router;

use crate::http::handlers::api_v1::realtime;

/// Mount stream negotiation, SSE controls, and the fixed-fence replay API.
pub(super) fn register(router: &mut Router) {
    router.get("/workspaces/{workspace}/stream", realtime::open);
    router.post("/workspaces/{workspace}/stream/{connection_id}/commands", realtime::command);
    router.get("/workspaces/{workspace}/events", realtime::events);
}
