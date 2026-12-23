//! Route plug-ins mirror api/openapi/areas. Each plug-in owns its paths relative
//! to /api/v1 even when it also groups routes under an authorized workspace.

use crate::http::{
    auth::browser::VerifyXsrf,
    middleware::{ApiThrottle, MatchedRoute},
};
use laravel::{
    cookie::EncryptCookies,
    http::Method,
    routing::{CurrentRoute, Router},
    session::StartSession,
};
mod telegram_mini_app;

macro_rules! areas {
    ($($area:ident),+ $(,)?) => {
        $(mod $area;)+
        const AREAS: &[fn(&mut Router)] = &[$($area::register),+];
    };
}

areas!(
    account,
    auth,
    agents,
    chat,
    client_config,
    docs,
    files_calendar,
    integrations,
    invitations,
    telegram_ops,
    me,
    people,
    realtime,
    routines_dev,
    setup,
    tables_lists,
    workspace_admin,
    work,
    workspaces
);

/// Unsafe operations that modify only the authenticated caller's read state or
/// answer a device that asks to act as them. The workspace read check and the
/// operation's resource policy still apply.
const VIEWER_ALLOWED_OPERATIONS: &[(Method, &str)] = &[
    (
        Method::PUT,
        "/workspaces/{workspace}/channels/{channel}/read",
    ),
    (
        Method::PUT,
        "/workspaces/{workspace}/channels/{channel}/typing",
    ),
    (Method::PUT, "/workspaces/{workspace}/people/me/presence"),
    (
        Method::PATCH,
        "/workspaces/{workspace}/notifications/{notification}",
    ),
    (
        Method::POST,
        "/workspaces/{workspace}/notifications/mark-all-read",
    ),
    (
        Method::POST,
        "/workspaces/{workspace}/device-sign-ins/approve",
    ),
    (Method::POST, "/workspaces/{workspace}/device-sign-ins/deny"),
];

/// Check the router's matched template and the actual HTTP method. Missing
/// route metadata leaves the default workspace write requirement in force.
pub(crate) fn viewer_allowed(method: &Method, route: Option<&CurrentRoute>) -> bool {
    route
        .and_then(|route| route.uri().strip_prefix("/api/v1"))
        .is_some_and(|path| {
            VIEWER_ALLOWED_OPERATIONS
                .iter()
                .any(|(allowed_method, allowed_path)| {
                    method == allowed_method && path == *allowed_path
                })
        })
}

/// Mount each area. Laravel answers unknown paths under /api without a session,
/// and `register_errors` renders that 404 using the API error contract.
pub(crate) fn register(router: &mut Router, throttle: ApiThrottle) {
    telegram_mini_app::register_legacy(router);
    router
        .middleware(
            laravel::http::middleware::Throttle::per_minute(1200).bucket("telegram-webhook"),
        )
        .group(|router| {
            router.post(
                "/webhooks/chat/telegram",
                crate::domains::telegram::verify::webhook,
            );
        });
    router.post(
        "/webhooks/telegram",
        crate::domains::telegram::verify::retired,
    );
    router.prefix("/v1").group(|router| {
        telegram_mini_app::register_telegram(router);
        auth::register_device(router);
        router
            .middleware(EncryptCookies::except(["XSRF-TOKEN"]))
            .middleware(StartSession)
            .middleware(VerifyXsrf)
            .middleware(throttle)
            .middleware(MatchedRoute)
            .group(|router| {
                for register_area in AREAS {
                    register_area(router);
                }
            });
    });
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::VIEWER_ALLOWED_OPERATIONS;

    #[test]
    fn viewer_allowed_operations_match_openapi() {
        let spec = oas3::from_yaml(include_str!("../../../../../api/openapi/dist/openapi.yaml"))
            .expect("parse the bundled OpenAPI document");
        let paths = spec.paths.expect("bundled paths");
        let documented: BTreeSet<_> = paths
            .iter()
            .flat_map(|(path, item)| {
                item.methods()
                    .into_iter()
                    .filter(|(_, operation)| {
                        operation.extensions.get("viewer-allowed")
                            == Some(&serde_json::Value::Bool(true))
                    })
                    .map(move |(method, _)| (method.as_str().to_owned(), path.as_str()))
            })
            .collect();
        let registered: BTreeSet<_> = VIEWER_ALLOWED_OPERATIONS
            .iter()
            .map(|(method, path)| (method.as_str().to_owned(), *path))
            .collect();
        assert_eq!(registered, documented);
    }
}
