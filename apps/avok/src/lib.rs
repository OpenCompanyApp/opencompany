//! OpenCompany's API and process composition on Laravel for Rust.

// Checking that nested database futures are Send exceeds the default depth of 128.
#![recursion_limit = "256"]

mod app;
pub mod config;
mod console;
pub mod domains;
pub mod http;
pub mod models;
mod routes;
mod services;
pub mod testing;

pub use app::configure;

#[doc(hidden)]
pub use domains::vfs::file_worker_protocol;
