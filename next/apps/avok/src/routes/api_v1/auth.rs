//! Browser sign-in and password-recovery routes from the auth area.

use laravel::routing::Router;
use crate::http::handlers::api_v1::auth;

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
    });
}
