//! Telegram Bot API adapter. The app supplies per-connection credentials and
//! coordinates durable dispatch. Protocol secrets and authenticated user input
//! are never logged by this module.

mod inbound;
pub mod mini_app;
mod outbound;
mod render;

pub use inbound::SECRET_HEADER;
pub use outbound::{BotApiCall, Config, Telegram, WebhookStatus};
pub use render::{
    escape_html, escape_markdown_v2, legacy_card_html, legacy_markdown_html, render_html,
    render_markdown_v2,
};
