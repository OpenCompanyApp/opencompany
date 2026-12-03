//! Workspace ownership for app-encrypted integration/provider settings.

use laravel::{
    model::{Column, model},
    str::Uuid,
    time::Timestamp,
};

use crate::models::workspace_scope::{
    Direct, ScopedChanges, ScopedModel, WorkspaceOwned, WorkspaceScope,
};

/// The runtime reads the ciphertext from the legacy Laravel encrypted column.
#[model(table = "integration_settings")]
pub struct ProviderSettings {
    pub id: String,
    pub workspace_id: Uuid,
    pub integration_id: String,
    pub config: String,
    pub enabled: bool,
    pub is_default: bool,
    pub account_alias: String,
    pub created_at: Option<Timestamp>,
    pub updated_at: Option<Timestamp>,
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
    account(scope, provider, None).await
}

/// Resolve a named account or the deterministic workspace default.
pub(crate) async fn account(
    scope: &WorkspaceScope,
    provider: &str,
    alias: Option<&str>,
) -> laravel::Result<Option<ProviderSettings>> {
    let query = scope
        .query::<ProviderSettings>()
        .filter(ProviderSettings::integration_id.eq(provider));
    if let Some(alias) = alias {
        query
            .filter(ProviderSettings::account_alias.eq(alias))
            .first()
            .await
    } else {
        query
            .filter(ProviderSettings::is_default.eq(true))
            .order_by(ProviderSettings::account_alias.asc())
            .first()
            .await
    }
}

/// All accounts in alias order, including the legacy unnamed account.
pub(crate) async fn accounts(
    scope: &WorkspaceScope,
    provider: &str,
) -> laravel::Result<Vec<ProviderSettings>> {
    scope
        .query::<ProviderSettings>()
        .filter(ProviderSettings::integration_id.eq(provider))
        .order_by(ProviderSettings::account_alias.asc())
        .get()
        .await
}

/// Serialize account changes, including first creation and default promotion.
pub(crate) async fn mutate<T: Send>(
    scope: &WorkspaceScope,
    operation: impl AsyncFnOnce() -> laravel::Result<T> + Send,
) -> laravel::Result<T> {
    scope.serialize(operation).await
}

/// Create the selected workspace's account with an already encrypted payload.
pub(crate) async fn add_account(
    scope: &WorkspaceScope,
    provider: &str,
    alias: &str,
    ciphertext: String,
    enabled: bool,
    is_default: bool,
) -> laravel::Result<ProviderSettings> {
    let now = Timestamp::now();
    WorkspaceScope::create::<ProviderSettings>(
        scope,
        Uuid::new_v4().to_string(),
        (),
        ScopedChanges::default()
            .set(ProviderSettings::integration_id, provider)?
            .set(ProviderSettings::account_alias, alias)?
            .set(ProviderSettings::config, ciphertext)?
            .set(ProviderSettings::enabled, enabled)?
            .set(ProviderSettings::is_default, is_default)?
            .set(ProviderSettings::created_at, now)?
            .set(ProviderSettings::updated_at, now)?,
    )
    .await?
    .ok_or_else(|| laravel::Error::msg("Provider account creation failed."))
}

/// Replace the encrypted configuration without changing its account ownership.
pub(crate) async fn replace(
    scope: &WorkspaceScope,
    row: &mut ProviderSettings,
    ciphertext: String,
    enabled: bool,
) -> laravel::Result<()> {
    WorkspaceScope::update::<ProviderSettings>(
        scope,
        row.id.clone(),
        ScopedChanges::default()
            .set(ProviderSettings::config, ciphertext.clone())?
            .set(ProviderSettings::enabled, enabled)?
            .set(ProviderSettings::updated_at, Timestamp::now())?,
    )
    .await?;
    row.config = ciphertext;
    row.enabled = enabled;
    Ok(())
}

/// Set default membership during a serialized account transition.
pub(crate) async fn set_default(
    scope: &WorkspaceScope,
    row: &ProviderSettings,
    is_default: bool,
) -> laravel::Result<()> {
    WorkspaceScope::update::<ProviderSettings>(
        scope,
        row.id.clone(),
        ScopedChanges::default()
            .set(ProviderSettings::is_default, is_default)?
            .set(ProviderSettings::updated_at, Timestamp::now())?,
    )
    .await?;
    Ok(())
}

/// Delete a named account already resolved through this scope.
pub(crate) async fn remove(scope: &WorkspaceScope, row: &ProviderSettings) -> laravel::Result<()> {
    WorkspaceScope::delete::<ProviderSettings>(scope, row.id.clone()).await?;
    Ok(())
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

/// Reuse the production settings row for the existing browser fixture.
pub(crate) async fn seed_model_settings(
    scope: &WorkspaceScope,
    provider: &str,
    encrypted: &str,
) -> laravel::Result<()> {
    mutate(scope, async || {
        if let Some(mut row) = provider_settings(scope, provider).await? {
            replace(scope, &mut row, encrypted.to_owned(), true).await?;
        } else {
            add_account(scope, provider, "", encrypted.to_owned(), true, true).await?;
        }
        Ok(())
    })
    .await
}
