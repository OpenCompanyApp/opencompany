//! Request handlers and typed resources grouped by OpenAPI area.

pub(crate) mod chat;
pub(crate) mod client_config;
pub(crate) mod docs;
pub(crate) mod identity;

/// Render a generic 404 regardless of whether a missing path resembles a
/// workspace resource path.
pub(crate) async fn not_found() -> laravel::Result<()> {
    Err(laravel::abort(404))
}
pub mod auth;
pub mod invitations;
pub mod me;
pub mod realtime;
pub mod setup;
pub(crate) mod tables_lists;
pub mod workspaces;
