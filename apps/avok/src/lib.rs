//! OpenCompany's API and process composition on Laravel for Rust.

// Checking that nested database futures are Send exceeds the default depth of 128.
#![recursion_limit = "256"]

pub mod app;
pub mod config;
mod console;
pub mod domains;
pub mod http;
pub mod models;
mod routes;
pub mod testing;

#[doc(hidden)]
pub use domains::vfs::file_worker_protocol;
