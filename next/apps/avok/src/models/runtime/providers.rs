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
