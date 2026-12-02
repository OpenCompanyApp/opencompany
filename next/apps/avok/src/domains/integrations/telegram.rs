//! Telegram bot diagnostics for existing workspace adapter settings.

use laravel::time::Timestamp;
use serde_json::{Value, json};

use crate::models::{
    integrations::{
        settings::{self, ProviderSettings},
        telegram::{self, Delivery, Health, Profile, Receipt},
    },
    workspace_scope::WorkspaceScope,
};

use super::{config, invalid, other_providers::ChatCatalog, providers::public_url};

const ID: &str = "telegram";

/// Match the active workspace bot, preferring the explicit default if enabled.
pub(crate) async fn active(scope: &WorkspaceScope) -> laravel::Result<ProviderSettings> {
    let rows = settings::accounts(scope, ID).await?;
    rows.into_iter()
        .filter(|row| row.enabled)
        .min_by_key(|row| !row.is_default)
        .ok_or_else(|| laravel::abort(404))
}

/// Summarize the installed bot and its recent, workspace-local operations.
pub(crate) async fn diagnostics(
    scope: &WorkspaceScope,
    row: &ProviderSettings,
) -> laravel::Result<Value> {
    let profile = telegram::profile(scope, &row.id).await?;
    let (receipts, deliveries) = telegram::failure_counts(scope, &row.id).await?;
    let expected = webhook_url();
    let stale = profile.as_ref().is_none_or(|profile| {
        profile.webhook_url.as_deref() != Some(&expected)
            || profile
                .last_health_checked_at
                .is_none_or(|checked| checked.as_second() <= Timestamp::now().as_second() - 900)
    });
    let candidates = telegram::repair_candidates(scope, &row.id).await?;
    Ok(json!({
        "profile": profile_resource(profile.as_ref()),
        "failed_receipts_24h": receipts, "failed_deliveries_24h": deliveries,
        "stale_health_profile": stale, "repair_candidate_count": candidates + u64::from(stale),
    }))
}

/// Read the Bot API's current identity and webhook without mutating Telegram.
/// Persist the results only if the settings fingerprint is still current.
pub(crate) async fn health(
    scope: &WorkspaceScope,
    row: &ProviderSettings,
    catalog: &ChatCatalog,
) -> laravel::Result<Value> {
    let fields = config(&row.config)?;
    let adapter = catalog.telegram(&fields).map_err(|_| failure())?;
    let (identity, webhook) =
        tokio::try_join!(adapter.identity(), adapter.webhook_status()).map_err(|_| failure())?;
    let expected = fields
        .get("webhook_url")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .unwrap_or_else(webhook_url);
    let allowed = webhook.allowed_updates.as_array();
    let missing = fields
        .get("allowed_updates")
        .and_then(Value::as_array)
        .is_some_and(|required| {
            required
                .iter()
                .any(|name| allowed.is_none_or(|actual| !actual.contains(name)))
        });
    let status = if webhook.url != expected {
        "webhook_mismatch"
    } else if webhook.has_recent_error || missing {
        "degraded"
    } else {
        "healthy"
    };
    let health = Health {
        bot_id: identity.id.to_string(),
        username: identity.username,
        webhook_url: webhook.url.chars().take(255).collect(),
        health_status: status,
        pending_update_count: i32::try_from(webhook.pending).unwrap_or(i32::MAX),
    };
    settings::mutate(scope, async move || {
        let current = active(scope).await?;
        if current.id != row.id || current.config != row.config {
            return Err(laravel::abort(409));
        }
        let profile = telegram::store_health(scope, &row.id, health).await?;
        Ok(profile_resource(Some(&profile)))
    })
    .await
}

fn webhook_url() -> String {
    format!(
        "{}/api/webhooks/chat/telegram",
        laravel::config().app.url.trim_end_matches('/')
    )
}

fn failure() -> laravel::Error {
    invalid("telegram", "Could not complete the Telegram operation.")
}

fn profile_resource(profile: Option<&Profile>) -> Value {
    json!({
        "bot_id": profile.and_then(|row| row.bot_id.as_ref()),
        "bot_username": profile.and_then(|row| row.bot_username.as_ref()),
        "webhook_url": profile.and_then(|row| row.webhook_url.as_deref()).filter(|url| public_url(url)),
        "health_status": profile.map(|row| row.health_status.as_str()),
        "command_sync_status": profile.map(|row| row.command_sync_status.as_str()),
        "profile_sync_status": profile.map(|row| row.profile_sync_status.as_str()),
        "pending_update_count": profile.and_then(|row| row.pending_update_count),
        "last_health_checked_at": profile.and_then(|row| row.last_health_checked_at).map(|time| time.to_string()),
    })
}

/// The inbound body and internal exceptions stay server-side.
pub(crate) fn receipt(row: Receipt) -> Value {
    json!({
        "id": row.id, "update_id": row.update_id, "update_type": row.update_type,
        "status": row.status, "retry_count": row.retry_count, "received_at": row.received_at.to_string(),
        "processed_at": row.processed_at.map(|time| time.to_string()),
    })
}

/// The delivery log exposes the method and outcome without message text.
pub(crate) fn delivery(row: Delivery) -> Value {
    let method = row
        .request_payload
        .as_ref()
        .and_then(|value| value.0["method"].as_str());
    json!({
        "id": row.id, "chat_id": row.chat_id, "telegram_message_id": row.telegram_message_id,
        "method": method, "status": row.status, "attempts": row.attempts,
        "created_at": row.created_at.map(|time| time.to_string()), "sent_at": row.sent_at.map(|time| time.to_string()),
    })
}
