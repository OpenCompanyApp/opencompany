//! Route plug-ins mirror api/openapi/areas. Each plug-in owns its paths relative
//! to /api/v1 even when it also groups routes under an authorized workspace.

use crate::http::auth::browser::VerifyXsrf;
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

/// Unsafe operations that modify only the authenticated caller's read state.
/// The workspace read check and the operation's resource policy still apply.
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

/// Mount each area and render unknown paths using the API error contract.
pub(crate) fn register(router: &mut Router) {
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
        router
            .middleware(EncryptCookies::except(["XSRF-TOKEN"]))
            .middleware(StartSession)
            .middleware(VerifyXsrf)
            .middleware(laravel::http::middleware::Throttle::per_minute(60).bucket("api-v1"))
            .group(|router| {
                for register_area in AREAS {
                    register_area(router);
                }
            });
        // Unmatched paths preserve the API envelope even before the app has
        // access to its session or cache tables.
        router.fallback(crate::http::handlers::api_v1::not_found);
    });
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::VIEWER_ALLOWED_OPERATIONS;

    #[test]
    fn viewer_allowed_operations_match_openapi() {
        let spec = oas3::from_yaml(include_str!(
            "../../../../../../api/openapi/dist/openapi.yaml"
        ))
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
