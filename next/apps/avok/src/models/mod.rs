//! Area-owned models and the database access boundary.

pub(crate) mod accounts;
pub(crate) mod client_config;
pub mod events;
pub(crate) mod global_tables;
pub mod tables;
pub mod workspace_scope;
pub mod workspaces;

pub mod runtime;
