//! Area-owned models and the database access boundary.

pub(crate) mod accounts;
pub mod chat;
pub(crate) mod client_config;
pub mod docs;
pub mod events;
pub mod files;
pub(crate) mod global_tables;
pub mod tables;
pub mod workspace_scope;
pub mod workspaces;

pub mod runtime;
