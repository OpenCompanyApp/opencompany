//! Slack Events API, interaction callbacks, Block Kit and Web API.
//! OpenCompany owns connection selection, durable receipts and authorization.

mod inbound;
mod outbound;
mod render;

pub use outbound::{Config, Slack};
pub use render::{render_card, render_mrkdwn, to_markdown};
