//! # `web`: search and fetch for OpenCompany agents
//!
//! A framework-free port of the PHP `App\Domain\Web` runtime: the provider
//! contracts, every provider adapter, extraction, the workspace access policy,
//! the cache key and usage record shapes, and the mode logic behind the
//! `web_search` and `web_fetch` tools. Behaviour is pinned by the vectors in
//! `tests/conformance/web/`, which the PHP application records through
//! `tests/Feature/Conformance/WebConformanceTest.php` and this crate runs
//! with documented security and compatibility corrections.
//!
//! Storage, workspace identity and credentials stay in the application. The
//! crate takes them as traits: [`storage::WorkspaceSettings`] for workspace settings,
//! [`registry::CredentialStore`] for integration settings, [`storage::WebCache`] and
//! [`storage::WebUsageRecorder`] for the two stores the managers touch, and [`transport::Egress`]
//! for the network. [`transport::NetEgress`] sends every production request
//! through `net::SafeClient`, which owns the network policy.
//!
//! ## Layout
//!
//! * [`php_compat`]: PHP string and JSON semantics the port keeps byte for
//!   byte (wire bodies, cache key hashes, tool output).
//! * [`value_objects`]: requests, results and the extracted page shape.
//! * [`providers`]: [`providers::WebSearchProvider`] and [`providers::WebFetchProvider`] plus one
//!   adapter per provider.
//! * [`registry`], [`managers`]: provider lookup, selection order, fallback,
//!   cache and usage recording.
//! * [`extraction`]: HTML to Markdown, Markdown to outline and sections, and
//!   Markdown to plain text.
//! * [`safety`]: the workspace domain policy and the target vetting that
//!   keeps private URLs away from third-party readers.
//! * [`tool`]: mode selection, chunk tokens and the text
//!   the agent sees.

#![warn(missing_docs)]

pub mod error;
pub mod extraction;
mod fetch_request;
pub use fetch_request::WebFetchRequest;
pub mod managers;
pub mod php_compat;
pub mod providers;
pub mod registry;
pub mod safety;
pub mod storage;
pub mod tool;
pub mod transport;
pub mod value_objects;

pub use error::WebError;
pub use value_objects::{
    ExtractedPage, JsonMap, OutlineEntry, SectionMap, WebCapability, WebFetchResponse,
    WebSearchRequest, WebSearchResponse, WebSearchResult,
};
