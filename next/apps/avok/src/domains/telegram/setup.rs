//! Telegram bot setup sends only typed protocol operations through the wire
//! adapter. URL and secret come from server settings, never request JSON.

use serde_json::Value;

use super::{
    operations::profile_resource,
    settings::{ChatAdapterSettings, StoredSettings, TelegramSettings},
};
use crate::{
    domains::chat::invalid,
    models::{telegram, workspace_scope::WorkspaceScope},
};

/// A setup operation selected by an authorized API route.
#[derive(Clone, Copy)]
pub(crate) enum Action {
    Health,
    Register,
    Sync,
}

const UPDATES: &[&str] = &[
    "message",
    "edited_message",
    "callback_query",
    "my_chat_member",
    "chat_member",
];
const COMMANDS: &[(&str, &str)] = &[
    ("link", "Link your OpenCompany account"),
    ("lane", "Set up an OpenCompany group topic"),
];

/// Run a health, webhook or command operation and persist the safe profile.
/// Tokens, raw diagnostics and upstream error descriptions never leave here.
pub(crate) async fn run(
    scope: &WorkspaceScope,
    setting: &str,
    config: &TelegramSettings,
    action: Action,
) -> laravel::Result<Value> {
    let bad = |_| invalid("telegram", "Could not complete the Telegram operation.");
    let row = StoredSettings
        .connection(scope, setting)
        .await?
        .ok_or_else(|| laravel::abort(404))?;
    let adapter = config.adapter(&row).map_err(bad)?;
    let bot = adapter.identity().await.map_err(bad)?;
    let base = laravel::config().app.url.to_string();
    let webhook = url::Url::parse(&base)
        .and_then(|base| base.join("/api/webhooks/chat/telegram"))
        .map_err(|_| {
            invalid(
                "telegram",
                "Configure a public application URL for Telegram.",
            )
        })?;
    match action {
        Action::Health => {}
        Action::Register => adapter
            .register_webhook(&webhook, UPDATES)
            .await
            .map_err(bad)?,
        Action::Sync => adapter.sync_commands(COMMANDS).await.map_err(bad)?,
    }
    let status = adapter.webhook_info().await.map_err(bad)?;
    let url = status["url"].as_str().filter(|url| !url.is_empty());
    let saved = scope
        .serialize(async || {
            telegram::save_health(
                scope,
                setting,
                telegram::Health {
                    bot_id: &bot.id.to_string(),
                    username: bot.username,
                    webhook: url
                        .filter(|url| super::operations::safe_webhook_url(url))
                        .map(str::to_owned),
                    pending: status["pending_update_count"]
                        .as_u64()
                        .and_then(|count| count.try_into().ok()),
                    status: if url == Some(webhook.as_str()) {
                        "healthy"
                    } else {
                        "degraded"
                    },
                    synced: matches!(action, Action::Sync),
                },
            )
            .await
        })
        .await?;
    Ok(profile_resource(Some(&saved)))
}
