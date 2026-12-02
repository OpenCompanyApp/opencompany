//! Workspace ownership for app-encrypted integration/provider settings.

use laravel::{
    model::{Column, model},
    str::Uuid,
};

use crate::models::workspace_scope::{Direct, ScopedModel, WorkspaceOwned, WorkspaceScope};

/// The runtime reads the ciphertext from the legacy Laravel encrypted column.
#[model(table = "integration_settings")]
pub(crate) struct ProviderSettings {
    pub id: String,
    pub workspace_id: Uuid,
    pub integration_id: String,
    pub config: String,
    pub enabled: bool,
    pub is_default: bool,
}

impl ScopedModel for ProviderSettings {
    type Owner = Direct;
}

impl WorkspaceOwned for ProviderSettings {
    const WORKSPACE: Column<Self, Uuid> = Self::workspace_id;
}

/// Find the workspace default only. A disabled row is returned to the caller
/// so it cannot silently fall back to installation credentials.
pub(crate) async fn provider_settings(
    scope: &WorkspaceScope,
    provider: &str,
) -> laravel::Result<Option<ProviderSettings>> {
    scope
        .query::<ProviderSettings>()
        .filter(ProviderSettings::integration_id.eq(provider))
        .filter(ProviderSettings::is_default.eq(true))
        .first()
        .await
}

/// Installation integration keys with enabled settings in the scoped workspace.
/// The caller separates chat model providers from integration grants.
pub(crate) async fn integration_keys(scope: &WorkspaceScope) -> laravel::Result<Vec<String>> {
    Ok(scope
        .query::<ProviderSettings>()
        .filter(ProviderSettings::enabled.eq(true))
        .get()
        .await?
        .into_iter()
        .map(|row| row.integration_id)
        .collect())
}

/// Upsert the browser fixture's default provider with an encrypted config.
pub(crate) async fn seed_model_settings(
    scope: &WorkspaceScope,
    provider: &str,
    encrypted: &str,
) -> laravel::Result<()> {
    use crate::models::workspace_scope::ScopedChanges;
    let settings = ScopedChanges::default()
        .set(ProviderSettings::config, encrypted)?
        .set(ProviderSettings::enabled, true)?;
    if let Some(row) = provider_settings(scope, provider).await? {
        WorkspaceScope::update(scope, row.id, settings).await?;
    } else {
        WorkspaceScope::create(
            scope,
            Uuid::new_v4().to_string(),
            (),
            settings
                .set(ProviderSettings::integration_id, provider)?
                .set(ProviderSettings::is_default, true)?,
        )
        .await?
        .ok_or_else(|| laravel::Error::msg("Provider fixture configuration was not inserted."))?;
    }
    Ok(())
}
