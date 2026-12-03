//! Discord adapter: signed interactions and Bot REST calls.
//!
//! The app supplies per-connection credentials and owns durable receipts,
//! retries and authorization. Protocol secrets and authenticated user input are
//! never logged by this module.
//!
//! Discord regular messages do not arrive over HTTP. Chatogrator runs a
//! WebSocket bridge (`chat:discord-gateway`) that forwards gateway dispatches
//! back to the webhook endpoint with a shared secret. This module implements
//! the receiving end of that contract; hosting the bridge is an app process,
//! as described in the crate README.

mod crypto;
mod inbound;
mod outbound;
mod rate_limit;
mod render;

pub use crypto::{REPLAY_WINDOW, SIGNATURE_HEADER, TIMESTAMP_HEADER, verify_signature};
pub use inbound::{GATEWAY_SECRET_HEADER, GATEWAY_SOURCE, GATEWAY_SOURCE_HEADER, plain_text};
pub use outbound::{BotUser, Config, Discord, DiscordCall, TEXT_MAX, ThreadKind, UPLOAD_MAX};
pub use rate_limit::{RateLimit, RateLimitScope};
pub use render::{components, embeds, escape_markdown, render_markdown};
