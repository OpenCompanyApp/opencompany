//! Current-account operations from the me area.

use laravel::{routing::Router, http::Method};
use crate::http::handlers::api_v1::me;

/// Mount account read, edit, deletion and password operations.
pub(super) fn register(router: &mut Router) {
    router.get("/me", me::show);
    router.patch("/me", me::patch_profile);
    router.on(&[Method::DELETE], "/me", me::delete_profile);
    router.put("/me/password", me::change_password);
}
