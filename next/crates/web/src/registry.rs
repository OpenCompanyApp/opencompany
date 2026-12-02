//! Provider catalog, workspace credential resolution and adapter selection.

use serde::Serialize;

use crate::{
    JsonMap, WebCapability, WebError, php_compat::trim, value_objects::normalize_provider,
};

/// One workspace's default integration account. Credentials are excluded from Debug.
pub struct IntegrationAccount {
    /// Whether this account can be used.
    pub enabled: bool,
    /// App-decrypted integration configuration.
    pub config: JsonMap,
}

/// Reads default integration accounts within the specified workspace boundary.
/// Applications using async persistence supply an account snapshot for the operation.
pub trait CredentialStore: Send + Sync {
    /// The default account for this workspace and integration ID, if present.
    fn account(
        &self,
        workspace_id: Option<&str>,
        integration_id: &str,
    ) -> Option<IntegrationAccount>;
}

/// How a provider reports readiness.
#[derive(Clone, Copy)]
enum Readiness {
    Always,
    BaseUrl,
    Key,
}

/// App-owned provider catalog entry. Wire protocol selection uses its ID.
#[derive(Clone)]
pub struct ProviderConfig {
    /// Stable provider identifier.
    pub id: String,
    /// Display name.
    pub label: String,
    /// Capabilities exposed by the catalog.
    pub capabilities: Vec<WebCapability>,
    /// Whether this provider is enabled.
    pub enabled: bool,
    /// Primary integration identifier.
    pub integration_id: Option<String>,
    /// Link for users to obtain an API key.
    pub api_key_url: Option<String>,
    /// Endpoint/model defaults and optional application-provided credentials.
    pub options: JsonMap,
    readiness: Readiness,
}

/// Status of a catalog entry, without credentials.
#[derive(Debug, Serialize)]
pub struct ProviderStatus {
    /// Provider ID.
    pub id: String,
    /// Provider display name.
    pub label: String,
    /// Whether the catalog enables it.
    pub enabled: bool,
    /// Whether configuration is sufficient to call it.
    pub configured: bool,
    /// Catalog capabilities.
    pub capabilities: Vec<WebCapability>,
    /// Primary integration ID.
    pub integration_id: Option<String>,
    /// Link to obtain a provider credential.
    pub api_key_url: Option<String>,
}

/// Ordered app-owned provider configuration. Credentials are resolved per call.
pub struct WebProviderRegistry {
    entries: Vec<ProviderConfig>,
}

impl WebProviderRegistry {
    /// Load the bundled defaults. The application supplies deployment overrides and credentials.
    pub fn bundled() -> Result<Self, serde_json::Error> {
        let catalog: JsonMap = serde_json::from_str(include_str!("catalog.json"))?;
        let entries = catalog
            .into_iter()
            .map(|(id, entry)| {
                let readiness = match id.as_str() {
                    "direct" | "jina" => Readiness::Always,
                    "searxng" => Readiness::BaseUrl,
                    _ => Readiness::Key,
                };
                ProviderConfig {
                    id,
                    label: entry["label"].as_str().unwrap_or_default().to_owned(),
                    capabilities: serde_json::from_value(entry["capabilities"].clone())
                        .unwrap_or_default(),
                    enabled: entry["enabled"].as_bool().unwrap_or_default(),
                    integration_id: entry["integration_id"].as_str().map(str::to_owned),
                    api_key_url: entry["api_key_url"].as_str().map(str::to_owned),
                    options: entry.as_object().cloned().unwrap_or_default(),
                    readiness,
                }
            })
            .collect();
        Ok(Self { entries })
    }

    /// Enumerate canonical entries when presenting installation settings.
    pub fn entries(&self) -> impl Iterator<Item = &ProviderConfig> {
        self.entries.iter()
    }

    /// Edit a bundled entry, for example to set a deployment's configured endpoint.
    pub fn get_mut(&mut self, id: &str) -> Option<&mut ProviderConfig> {
        self.entries.iter_mut().find(|entry| entry.id == id)
    }

    /// Resolve a provider and verify that the requested adapter exists.
    pub fn get(&self, id: &str, capability: WebCapability) -> Result<&ProviderConfig, WebError> {
        let id = normalize_provider(id);
        let entry = self
            .entries
            .iter()
            .find(|entry| entry.id == id)
            .ok_or_else(|| WebError::provider(format!("Unknown web provider [{id}].")))?;
        if !entry.capabilities.contains(&capability) {
            return Err(WebError::provider(format!(
                "{} does not support {}.",
                entry.label,
                capability.as_str()
            )));
        }
        Ok(entry)
    }

    /// List enabled, configured providers in catalog order.
    pub fn available(
        &self,
        capability: WebCapability,
        store: &dyn CredentialStore,
        workspace_id: Option<&str>,
    ) -> Vec<String> {
        self.entries
            .iter()
            .filter(|entry| {
                entry.capabilities.contains(&capability) && entry.available(store, workspace_id)
            })
            .map(|entry| entry.id.clone())
            .collect()
    }

    /// List every catalog entry and its workspace-specific status.
    pub fn statuses(
        &self,
        store: &dyn CredentialStore,
        workspace_id: Option<&str>,
    ) -> Vec<ProviderStatus> {
        self.entries
            .iter()
            .map(|entry| ProviderStatus {
                id: entry.id.clone(),
                label: entry.label.clone(),
                enabled: entry.enabled,
                configured: entry.is_configured(store, workspace_id),
                capabilities: entry.capabilities.clone(),
                integration_id: entry.integration_id.clone(),
                api_key_url: entry.api_key_url.clone(),
            })
            .collect()
    }
}

impl ProviderConfig {
    /// Whether setup asks the user for a key or a custom endpoint.
    pub fn requires_api_key(&self) -> bool {
        matches!(self.readiness, Readiness::Key)
    }

    /// Whether setup requires a base URL from the operator.
    pub fn requires_base_url(&self) -> bool {
        matches!(self.readiness, Readiness::BaseUrl)
    }

    /// Whether the provider is both enabled and configured.
    pub fn available(&self, store: &dyn CredentialStore, workspace_id: Option<&str>) -> bool {
        self.enabled && self.is_configured(store, workspace_id)
    }

    /// Readiness is evaluated for the workspace making the call.
    pub fn is_configured(&self, store: &dyn CredentialStore, workspace_id: Option<&str>) -> bool {
        match self.readiness {
            Readiness::Always => true,
            Readiness::BaseUrl => self.base_url(store, workspace_id, "base_url").is_some(),
            Readiness::Key => !self.api_key(store, workspace_id).is_empty(),
        }
    }

    /// Resolve a workspace key before the application-provided fallback.
    pub fn api_key(&self, store: &dyn CredentialStore, workspace_id: Option<&str>) -> String {
        self.resolve(
            store,
            workspace_id,
            &["api_key", "apiKey", "token", "bearer_token"],
        )
        .unwrap_or_default()
    }

    /// Resolve a workspace endpoint override before the bundled endpoint.
    pub fn base_url(
        &self,
        store: &dyn CredentialStore,
        workspace_id: Option<&str>,
        key: &str,
    ) -> Option<String> {
        let aliases: &[&str] = if key == "base_url" {
            &[key, "url"]
        } else {
            &[key]
        };
        self.resolve(store, workspace_id, aliases)
            .map(|url| url.trim_end_matches('/').to_owned())
    }

    /// A disabled account stops fallback. Within an account, the first non-null alias wins.
    fn resolve(
        &self,
        store: &dyn CredentialStore,
        workspace_id: Option<&str>,
        aliases: &[&str],
    ) -> Option<String> {
        let default_id = format!("web.{}", self.id);
        for id in [
            self.integration_id.as_deref().unwrap_or(&default_id),
            &self.id,
        ] {
            if let Some(account) = store.account(workspace_id, id) {
                if !account.enabled {
                    return None;
                }
                if let Some(value) = aliases
                    .iter()
                    .filter_map(|key| account.config.get(*key))
                    .find(|value| !value.is_null())
                    .and_then(|value| value.as_str())
                    .map(trim)
                    .filter(|value| !value.is_empty())
                {
                    return Some(value.to_owned());
                }
            }
        }
        self.options
            .get(aliases[0])
            .and_then(|value| value.as_str())
            .map(trim)
            .filter(|value| !value.is_empty())
            .map(str::to_owned)
    }
}
