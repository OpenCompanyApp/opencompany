//! Keeps the public storage folder of an old installation out of reach.

use std::path::{Component, Path};

use laravel::http::{Middleware, Next, Request, Response};
use percent_encoding::percent_decode_str;

/// Refuse every address that leads to `public/storage`, except the plain `/storage/…`, which has its
/// own route for avatars.
///
/// An installation upgraded in place can still have PHP's `public/storage` link. The framework sends
/// the files in `public/` itself, without asking the policy engine, so this runs before it.
pub(crate) struct RefuseLegacyStorage;

impl Middleware for RefuseLegacyStorage {
    async fn handle(&self, request: Request, next: Next) -> laravel::Result<Response> {
        let path = request.uri().path();
        let has_route = path.strip_prefix("/storage/").is_some_and(|file| !file.is_empty());
        if !has_route && names_storage(path) {
            return Err(laravel::abort(404));
        }
        Ok(next.run(request).await)
    }
}

/// Whether a file server that decodes `path` would look in a folder called `storage`. It ignores
/// repeated slashes and `.`, and some file systems ignore case.
pub(crate) fn names_storage(path: &str) -> bool {
    let decoded = percent_decode_str(path).decode_utf8_lossy();
    Path::new(decoded.as_ref())
        .components()
        .find(|component| matches!(component, Component::Normal(_) | Component::ParentDir))
        .is_some_and(|component| component.as_os_str().eq_ignore_ascii_case("storage"))
}
