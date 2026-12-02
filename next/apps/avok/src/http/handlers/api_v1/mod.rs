//! Request handlers and typed resources grouped by OpenAPI area.

pub(crate) mod account;
pub(crate) mod agents;
pub(crate) mod chat;
pub(crate) mod client_config;
mod directory_page;
pub(crate) mod docs;
pub(crate) mod files_calendar;
pub(crate) mod identity;
pub(crate) mod integrations;
pub(crate) mod people;
mod replay;
pub(crate) mod telegram_mini_app;
pub(crate) mod workspace_admin;

/// Render a generic 404 regardless of whether a missing path resembles a
/// workspace resource path.
pub(crate) async fn not_found() -> laravel::Result<()> {
    Err(laravel::abort(404))
}
pub mod auth;
pub mod invitations;
pub mod me;
pub mod realtime;
pub(crate) mod routines_dev;
pub mod setup;
pub(crate) mod tables_lists;
pub(crate) mod telegram_ops;
pub(crate) mod work;
pub mod workspaces;
