//! Account endpoints under the v1 workspace boundary.

use crate::http::handlers::api_v1::account;
use account::credentials;
use laravel::{http::Method, routing::Router};

/// Register the inbox and workspace palette endpoints.
pub(super) fn register(router: &mut Router) {
    router.get("/me/sessions", credentials::devices);
    router.on(&[Method::DELETE], "/me/sessions/{session}", credentials::revoke_device);
    router.prefix("/workspaces/{workspace}").group(|router| {
        router.get("/notifications", account::inbox);
        router.get("/notifications/unread-count", account::unread);
        router.post("/notifications/mark-all-read", account::mark_all);
        router.patch("/notifications/{notification}", account::set_read);
        router.get("/search", account::search);
        router.get("/personal-access-tokens", credentials::tokens);
        router.post("/personal-access-tokens", credentials::issue_token);
        router.on(&[Method::DELETE], "/personal-access-tokens/{token}", credentials::revoke_token);
    });
}
