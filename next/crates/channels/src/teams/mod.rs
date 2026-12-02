//! Microsoft Teams via the Bot Framework Connector. The application owns
//! connection selection, durable receipts and approval authorization.

mod auth;
mod inbound;
mod outbound;
mod render;

pub use crate::connector_jwt::{KeySource, SigningKey};
pub use auth::{AccessToken, ClientCredentials, OpenIdKeys, TokenSource};
pub use outbound::{Config, Teams};
pub use render::{MESSAGE_BYTES, render_card, render_markdown};
