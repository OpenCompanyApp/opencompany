//! Route plug-ins mirror api/openapi/areas. Each plug-in owns its paths relative
//! to /api/v1 even when it also groups routes under an authorized workspace.

use crate::http::auth::browser::VerifyXsrf;
use laravel::{cookie::EncryptCookies, routing::Router, session::StartSession};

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
    invitations,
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

/// Mount each area and render unknown paths using the API error contract.
pub(crate) fn register(router: &mut Router) {
    router.prefix("/v1").group(|router| {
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
