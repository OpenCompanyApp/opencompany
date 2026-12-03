//! Area-owned models and the database access boundary.

pub(crate) mod account;
pub(crate) mod accounts;
pub(crate) mod agents;
pub mod api_replays;
pub mod calendar;
pub mod changes;
pub mod chat;
pub(crate) mod client_config;
pub(crate) mod directory_page;
pub mod docs;
pub mod events;
pub mod files;
pub(crate) mod global_tables;
pub mod integrations;
pub mod lists;
pub(crate) mod people;
pub mod tables;
pub(crate) mod tables_lists_page;
pub(crate) mod telegram;
pub(crate) mod vfs;
pub mod workspace_admin;
pub mod workspace_scope;
pub mod workspaces;

pub(crate) mod memory;
pub mod routines;
pub mod runtime;
pub(crate) mod work;
