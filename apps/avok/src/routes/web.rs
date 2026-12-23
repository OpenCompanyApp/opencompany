//! Routes outside the versioned API: signed links, public files and the web client.
//!
//! They get none of Laravel's web group, so a route that reads the browser session
//! asks for the session middleware itself.

use laravel::{cookie::EncryptCookies, routing::Router, session::StartSession};

use crate::{
    domains::{agents::avatar, events::peer::PEER_PATH, telegram},
    http::handlers::{api_v1, spa, storage},
};

pub(crate) fn register(router: &mut Router) {
    router
        .middleware((EncryptCookies::default(), StartSession))
        .group(|router| {
            router.get("/email/verify/{id}/{hash}", api_v1::auth::verify_email);
            router.get("/telegram/link/{token}", telegram::link::claim);
        });

    router.prefix(avatar::PREFIX).group(|router| {
        router.get("/{avatar}", api_v1::agents::avatar);
    });
    router.get("/cal/{token}", api_v1::files_calendar::calendar::public_feed);
    router.get("/storage/{*path}", storage::avatar);

    // Other processes of this installation forward volatile realtime updates here.
    router.post(PEER_PATH, api_v1::realtime::peer);

    // The framework sends the files in `public/` itself before it tries the fallback, and the client
    // is built there by default. These routes come first, so its pages get their cache header.
    for page in ["/", "/index.html", "/telegram.html"] {
        router.get(page, spa::serve);
    }
    router.fallback(spa::serve);
}
