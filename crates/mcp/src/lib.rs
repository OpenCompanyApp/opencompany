//! # `mcp`: the MCP client
//!
//! OpenCompany talks to remote MCP servers through this crate and nothing else. It is
//! the rebuilt client the product direction called for: the official [`rmcp`] crate for
//! the protocol, one SSRF-safe HTTP client for the wire, pinned tool definitions for
//! the governance invariant "a changed definition is disabled until re-approved", and
//! OAuth 2.1 with storage left to the application.
//!
//! ```
//! use std::sync::Arc;
//! use mcp::{Authentication, Client, InMemoryAuthorizationStateStore, InMemoryTokenStore, OAuth, OAuthOptions, Server};
//! use net::NetPolicy;
//!
//! # async fn example() -> Result<(), mcp::Error> {
//! let http = net::SafeClient::new(NetPolicy::new())?;
//! let oauth = OAuth::new(
//!     http.clone(),
//!     InMemoryTokenStore::shared(),
//!     InMemoryAuthorizationStateStore::shared(),
//!     OAuthOptions::new("https://app.example/connections/mcp/callback")?,
//! );
//! let client = Client::new(http).with_oauth(oauth);
//! let server = Server::new("https://mcp.example.com/mcp", Authentication::OAuth)?;
//!
//! let connection = match client.connect(&server).await {
//!     Ok(connection) => Some(connection),
//!     // The server wants OAuth: its challenge seeds the flow, and the URL goes to
//!     // the user. Approvals and session binding are the application's.
//!     Err(error) if error.is_authorization_required() => {
//!         let challenge = error.challenge().map(|challenge| challenge.as_str().to_owned());
//!         let authorization = client
//!             .oauth()
//!             .expect("the client was given an OAuth flow")
//!             .authorize(server.url(), challenge.as_deref(), &[])
//!             .await?;
//!         # let _ = authorization;
//!         None
//!     }
//!     Err(error) => return Err(error),
//! };
//! # let _ = (connection, Arc::new(()));
//! # Ok(())
//! # }
//! ```
//!
//! # Layout
//!
//! | Module | What it owns |
//! |---|---|
//! | [`client`] | [`Client`] and [`Connection`]: the handshake, listing, calls |
//! | [`pinning`] | [`ToolDefinition`], its [`DefinitionHash`], and the [`PinnedSet`] diff |
//! | [`schema`] | The input schema narrowed to the JSON Schema the agent runtime uses |
//! | [`result`] | A tool result reduced to success, text and raw data |
//! | [`config`] | Importing other clients' `mcpServers` configuration files |
//! | [`oauth`] | OAuth 2.1: discovery, registration, PKCE, refresh, storage contracts |
//! | [`transport`] | Building `rmcp`'s Streamable HTTP transport over the `SafeClient` |
//!
//! # Security boundaries
//!
//! * **Network.** Every byte leaves through the application's [`net::SafeClient`].
//!   This crate never builds an HTTP client of its own, never follows a redirect for
//!   an MCP request, checks every URL that came out of a server document before it is
//!   used, and caps what it reads back.
//! * **Errors.** [`Error`] never carries a URL, a header, a token or a response body.
//!   An MCP endpoint URL can hold a bearer token in its query string, so it is treated
//!   as a secret everywhere, including in `Debug` output.
//! * **Server text.** Descriptions, instructions, tool results and error messages are
//!   written by the server and are untrusted input. They are hashed, passed through and
//!   exposed as data; nothing here interprets them or trusts them.
//! * **Approvals.** This crate says which tools are new or changed. It never decides
//!   that one may be called.
//! * **Secrets at rest.** Tokens and pending authorizations are stored through
//!   [`TokenStore`] and [`AuthorizationStateStore`], which the application implements
//!   on its vault.

#![warn(missing_docs)]

pub mod canonical;
pub mod client;
pub mod config;
pub mod error;
pub mod oauth;
pub mod pinning;
pub mod result;
pub mod schema;
pub mod transport;

pub use client::{
    Authentication, Client, ClientOptions, Connection, DEFAULT_REQUEST_TIMEOUT, Limits, Secret,
    Server, ServerInfo,
};
pub use config::{ImportedServer, ServerKind};
pub use error::{Challenge, ConfigError, Error, NotFinite};
pub use oauth::{
    Authorization, AuthorizationStateStore, ClientIdentity, InMemoryAuthorizationStateStore,
    InMemoryTokenStore, OAuth, OAuthError, OAuthOptions, PendingAuthorization, StoredToken,
    TokenStore,
};
pub use pinning::{
    DefinitionHash, Diff, PinnedSet, ToolDefinition, ToolHints, ToolStatus, definition_hash,
};
pub use result::{CallToolResponse, NO_CONTENT, Normalized};
pub use schema::{parameters, translate};

// The protocol types this crate hands out are `rmcp`'s own; callers should not need
// to name `rmcp` to use them, but they do need the types to match on.
pub use rmcp::ErrorData;
