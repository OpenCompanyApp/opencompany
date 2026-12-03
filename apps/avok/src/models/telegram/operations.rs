//! Operations projections and bounded local repairs for one bot connection.

use crate::models::workspace_scope::{Direct, ScopedModel, WorkspaceOwned, WorkspaceScope};
use laravel::{
    model::{Column, model},
    str::Uuid,
    time::Timestamp,
};

/// Existing profile diagnostics. The webhook fingerprint and credential
/// configuration are never part of API responses.
#[model(table = "telegram_integration_profiles")]
pub(crate) struct Profile {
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
}
impl ScopedModel for Profile {
    type Owner = Direct;
}
impl WorkspaceOwned for Profile {
    const WORKSPACE: Column<Self, Uuid> = Self::workspace_id;
}

/// Resolve the one profile of this tenant's selected integration.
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

/// Return only the named workspace's default enabled bot configuration.
pub(crate) async fn default_setting(
    scope: &WorkspaceScope,
) -> laravel::Result<Option<super::Setting>> {
    let model = scope
        .query::<super::Setting>()
        .filter(super::Setting::integration_id.eq("telegram") & super::Setting::enabled.eq(true))
        .filter(super::Setting::is_default.eq(true) | super::Setting::account_alias.eq(""));
    model
        .order_by(super::Setting::is_default.desc())
        .order_by(super::Setting::id.asc())
        .first()
        .await
}

/// Safe fields from getMe and getWebhookInfo. The connection's webhook secret
/// is written only through the integrations settings boundary.
pub(crate) struct Health<'a> {
    pub bot_id: &'a str,
    pub username: Option<String>,
    pub webhook: Option<String>,
    pub pending: Option<i32>,
    pub status: &'a str,
    pub synced: bool,
}

/// Save a health observation under the workspace lock and return the profile.
pub(crate) async fn save_health(
    scope: &WorkspaceScope,
    setting: &str,
    health: Health<'_>,
) -> laravel::Result<Profile> {
    use crate::models::workspace_scope::ScopedChanges;
    let now = Timestamp::now();
    let mut changes = ScopedChanges::default()
        .set(Profile::bot_id, Some(health.bot_id.to_owned()))?
        .set(Profile::bot_username, health.username)?
        .set(Profile::webhook_url, health.webhook)?
        .set(Profile::pending_update_count, health.pending)?
        .set(Profile::health_status, health.status)?
        .set(Profile::last_health_checked_at, Some(now))?;
    if health.synced {
        changes = changes.set(Profile::command_sync_status, "synced")?;
    }
    let id = match profile(scope, setting).await? {
        Some(row) => {
            WorkspaceScope::update::<Profile>(scope, row.id, changes).await?;
            row.id
        }
        None => {
            let id = Uuid::new_v4();
            WorkspaceScope::create::<Profile>(
                scope,
                id,
                (),
                changes.set(Profile::integration_setting_id, setting)?,
            )
            .await?;
            id
        }
    };
    scope
        .find(id)
        .await?
        .ok_or_else(|| laravel::Error::msg("Missing stored Telegram profile."))
}
