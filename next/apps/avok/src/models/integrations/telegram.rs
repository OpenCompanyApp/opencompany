//! Workspace-local Telegram health and delivery projections over PHP records.

use laravel::{
    db::Json,
    model::{Column, model},
    str::Uuid,
    time::Timestamp,
};
use serde_json::Value;

use crate::models::workspace_scope::{
    Direct, ScopedChanges, ScopedModel, WorkspaceOwned, WorkspaceScope,
};

/// The bot's saved diagnostic state. Provider proof and raw messages are excluded.
#[model(table = "telegram_integration_profiles")]
pub struct Profile {
    pub id: Uuid,
    pub workspace_id: Uuid,
    pub integration_setting_id: String,
    pub bot_id: Option<String>,
    pub bot_username: Option<String>,
    pub webhook_url: Option<String>,
    pub health_status: String,
    pub command_sync_status: String,
    pub profile_sync_status: String,
    pub pending_update_count: Option<i32>,
    pub last_health_checked_at: Option<Timestamp>,
    pub created_at: Option<Timestamp>,
    pub updated_at: Option<Timestamp>,
}

/// Receipt metadata only. The larger inbound JSON is not fetched by list routes.
#[model(table = "telegram_update_receipts")]
pub struct Receipt {
    pub id: Uuid,
    pub workspace_id: Uuid,
    pub integration_setting_id: String,
    pub update_id: String,
    pub update_type: String,
    pub status: String,
    pub retry_count: i32,
    pub received_at: Timestamp,
    pub processed_at: Option<Timestamp>,
}

/// This legacy row holds the request so its method can be projected. The input
/// and provider response never enter the HTTP response.
#[model(table = "telegram_deliveries")]
pub struct Delivery {
    pub id: Uuid,
    pub workspace_id: Uuid,
    pub integration_setting_id: String,
    pub chat_id: String,
    pub telegram_message_id: Option<String>,
    pub request_payload: Option<Json<Value>>,
    pub status: String,
    pub attempts: i32,
    pub created_at: Option<Timestamp>,
    pub sent_at: Option<Timestamp>,
}

/// Count expired open interactions without fetching interaction tokens.
#[model(table = "telegram_interactions")]
pub struct Interaction {
    pub id: Uuid,
    pub workspace_id: Uuid,
    pub integration_setting_id: String,
    pub resolved_at: Option<Timestamp>,
    pub final_status: Option<String>,
    pub expires_at: Option<Timestamp>,
}

/// Lightweight projection for identifying drifted Telegram channel mappings.
#[model(table = "telegram_conversations")]
pub struct Conversation {
    pub id: Uuid,
    pub workspace_id: Uuid,
    pub integration_setting_id: String,
    pub channel_id: Option<String>,
    pub chat_id: String,
    pub topic_id: Option<String>,
    pub direct_messages_topic_id: Option<String>,
    pub archived_at: Option<Timestamp>,
}

/// The scoped messenger channel fields needed to compare a mapping.
#[model(table = "channels")]
struct ChannelMapping {
    id: String,
    workspace_id: Uuid,
    #[column("type")]
    kind: String,
    external_provider: Option<String>,
    external_id: Option<String>,
}

macro_rules! workspace_owned {
    ($($model:ty),+) => {$(
        impl ScopedModel for $model {
            type Owner = Direct;
        }
        impl WorkspaceOwned for $model {
            const WORKSPACE: Column<Self, Uuid> = Self::workspace_id;
        }
    )+};
}
workspace_owned!(
    Profile,
    Receipt,
    Delivery,
    Interaction,
    Conversation,
    ChannelMapping
);

/// Bot health returned by a successful read-only reachability check.
pub(crate) struct Health {
    pub bot_id: String,
    pub username: Option<String>,
    pub webhook_url: String,
    pub health_status: &'static str,
    pub pending_update_count: i32,
}

/// Read the profile for a verified workspace-local integration account.
pub(crate) async fn profile(
    scope: &WorkspaceScope,
    setting: &str,
) -> laravel::Result<Option<Profile>> {
    scope
        .query::<Profile>()
        .filter(Profile::integration_setting_id.eq(setting))
        .first()
        .await
}

/// Return only the current bot's persisted receipts.
pub(crate) async fn receipts(
    scope: &WorkspaceScope,
    setting: &str,
) -> laravel::Result<Vec<Receipt>> {
    scope
        .query::<Receipt>()
        .filter(Receipt::integration_setting_id.eq(setting))
        .get()
        .await
}

/// Return only the current bot's persisted deliveries.
pub(crate) async fn deliveries(
    scope: &WorkspaceScope,
    setting: &str,
) -> laravel::Result<Vec<Delivery>> {
    scope
        .query::<Delivery>()
        .filter(Delivery::integration_setting_id.eq(setting))
        .filter(Delivery::created_at.is_not_null())
        .get()
        .await
}

/// Match PHP's recent failure counts within only the selected account.
pub(crate) async fn failure_counts(
    scope: &WorkspaceScope,
    setting: &str,
) -> laravel::Result<(u64, u64)> {
    let cutoff = Timestamp::from_second(Timestamp::now().as_second() - 86400)?;
    let receipts = scope
        .query::<Receipt>()
        .filter(Receipt::integration_setting_id.eq(setting))
        .filter(Receipt::status.eq("failed"))
        .filter(Receipt::received_at.ge(cutoff))
        .count()
        .await?;
    let deliveries = scope
        .query::<Delivery>()
        .filter(Delivery::integration_setting_id.eq(setting))
        .filter(Delivery::status.eq("failed"))
        .filter(Delivery::created_at.ge(cutoff))
        .count()
        .await?;
    Ok((receipts, deliveries))
}

/// Count the same candidate classes as PHP without loading message contents.
pub(crate) async fn repair_candidates(
    scope: &WorkspaceScope,
    setting: &str,
) -> laravel::Result<u64> {
    let expired = scope
        .query::<Interaction>()
        .filter(Interaction::integration_setting_id.eq(setting))
        .filter(Interaction::resolved_at.is_null())
        .filter(Interaction::final_status.is_null() | Interaction::final_status.eq(""))
        .filter(Interaction::expires_at.le(Timestamp::now()))
        .count()
        .await?
        .min(50);
    let conversations = scope
        .query::<Conversation>()
        .filter(Conversation::integration_setting_id.eq(setting))
        .get()
        .await?;
    let keys = conversations
        .iter()
        .filter_map(|row| row.channel_id.clone())
        .collect::<Vec<_>>();
    let channels = scope
        .query::<ChannelMapping>()
        .filter(ChannelMapping::id.is_in(keys))
        .get()
        .await?;
    let mapped = channels
        .iter()
        .map(|row| (row.id.as_str(), row))
        .collect::<std::collections::BTreeMap<_, _>>();
    let mut broken = 0;
    let mut orphaned: u64 = 0;
    for row in conversations {
        if let Some(channel) = row.channel_id.as_deref() {
            let expected = if let Some(topic) = row.topic_id {
                format!("{}:{topic}", row.chat_id)
            } else if let Some(topic) = row.direct_messages_topic_id {
                format!("{}:dm:{topic}", row.chat_id)
            } else {
                row.chat_id
            };
            if mapped.get(channel).is_none_or(|record| {
                record.kind != "external"
                    || record.external_provider.as_deref() != Some("telegram")
                    || record.external_id.as_deref() != Some(expected.as_str())
            }) {
                broken += 1;
            }
        } else if row.archived_at.is_none() {
            orphaned += 1;
        }
    }
    Ok(expired + orphaned.min(50) + broken)
}

/// Persist the latest profile only while the domain holds its workspace lock.
pub(crate) async fn store_health(
    scope: &WorkspaceScope,
    setting: &str,
    health: Health,
) -> laravel::Result<Profile> {
    let now = Timestamp::now();
    let changes = ScopedChanges::default()
        .set(Profile::bot_id, health.bot_id)?
        .set(Profile::bot_username, health.username)?
        .set(Profile::webhook_url, health.webhook_url)?
        .set(Profile::health_status, health.health_status)?
        .set(Profile::pending_update_count, health.pending_update_count)?
        .set(Profile::last_health_checked_at, now)?
        .set(Profile::updated_at, now)?;
    if let Some(row) = profile(scope, setting).await? {
        WorkspaceScope::update::<Profile>(scope, row.id, changes).await?;
    } else {
        WorkspaceScope::create::<Profile>(
            scope,
            Uuid::new_v4(),
            (),
            changes
                .set(Profile::integration_setting_id, setting)?
                .set(Profile::created_at, now)?,
        )
        .await?;
    }
    profile(scope, setting)
        .await?
        .ok_or_else(|| laravel::Error::msg("Telegram profile was not saved."))
}
