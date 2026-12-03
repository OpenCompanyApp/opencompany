//! Google Chat API interaction webhooks and service-account message delivery.
//! The application owns credentials, durable receipts and approval decisions.

mod auth;
mod inbound;
mod outbound;
mod render;

pub use crate::connector_jwt::{KeySource, SigningKey};
pub use auth::{Audience, CHAT_BOT_SCOPE, GoogleKeys, TokenSource};
pub use inbound::synchronous_reply;
pub use outbound::{Config, GoogleChat};
pub use render::{MESSAGE_BYTES, render_card, render_text};
