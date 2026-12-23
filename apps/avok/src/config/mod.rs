//! Typed environment configuration for the application and its framework services.
//!
//! A `#[config::section]` function adjusts one framework section and Laravel finds it by itself.
//! The other files hold Avok's own settings.

mod cache;
pub(crate) mod code;
pub(crate) mod cors;
pub mod database;
pub mod files;
mod filesystems;
mod mail;
mod queue;
pub(crate) mod runtime_ai;
mod session;
pub mod vault;
pub(crate) mod vfs;
mod workflow;
