//! Mini App routes carry provider proof in the body and are independent of
//! browser authentication, session state and CSRF cookies.

use laravel::{http::middleware::Throttle, routing::Router};

use crate::http::handlers::api_v1::telegram_mini_app as telegram;

/// Mount stateless Mini App discovery and context routes.
pub(super) fn register_telegram(router: &mut Router) {
    router
        .prefix("/telegram/mini-app")
        .middleware(Throttle::per_minute(30).bucket("telegram-mini-app"))
        .group(|router| {
            router.post("/workspaces", telegram::workspaces);
            router.post("/workspaces/{workspace}/context", telegram::context);
            router.post("/workspaces/{workspace}/commands", telegram::command);
            router.post("/workspaces/{workspace}/panels/{panel}", telegram::panel);
        });
}

/// Continue serving deployed WebViews with the historical request paths.
pub(super) fn register_legacy(router: &mut Router) {
    router
        .prefix("/telegram/mini-app")
        .middleware(Throttle::per_minute(30).bucket("telegram-mini-app"))
        .group(|router| {
            router.post("/workspaces", telegram::legacy_workspaces);
            router.post("/session", telegram::legacy_session);
            router.post("/panel", telegram::legacy_panel);
            router.post("/action", telegram::legacy_action);
        });
}
