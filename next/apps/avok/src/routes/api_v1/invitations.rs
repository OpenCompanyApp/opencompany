//! Public lookup and session-backed invitation acceptance routes.

use laravel::routing::Router;
use crate::http::handlers::api_v1::invitations;

/// Mount the two invitation token operations.
pub(super) fn register(router: &mut Router) {
    router.get("/invitations/{token}", invitations::show);
    router.post("/invitations/{token}/accept", invitations::accept);
}
