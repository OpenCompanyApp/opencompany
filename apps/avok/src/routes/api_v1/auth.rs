//! Browser sign-in, device sign-in and password-recovery routes from the auth area.

use laravel::{http::middleware::Throttle, routing::Router};
use crate::http::handlers::api_v1::auth::{self, device};

/// Mount the authentication operations behind the API session middleware.
pub(super) fn register(router: &mut Router) {
    router.prefix("/auth").group(|router| {
        router.get("/csrf", auth::csrf);
        router.post("/login", auth::login);
        router.post("/logout", auth::logout);
        router.post("/register", auth::register);
        router.post("/password/forgot", auth::forgot);
        router.post("/password/reset", auth::reset);
        router.post("/password/confirm", auth::confirm);
        router.post("/email/verification-notification", auth::verification_notice);
        router.post("/device-sign-ins/lookup", device::look_up);
    });
    router.prefix("/workspaces/{workspace}/device-sign-ins").group(|router| {
        router.post("/approve", device::approve);
        router.post("/deny", device::deny);
    });
}

/// Mount the two operations a device calls before it has a credential. They
/// read no cookies, so they need no session or XSRF check. Each network has
/// its own limits, and one device polls 12 times per minute.
pub(super) fn register_device(router: &mut Router) {
    router.prefix("/auth/device-sign-ins").group(|router| {
        router
            .post("/", device::start)
            .middleware(Throttle::per_minute(10).bucket("device-sign-in-start"));
        router
            .post("/token", device::token)
            .middleware(Throttle::per_minute(120).bucket("device-sign-in-token"));
    });
}
