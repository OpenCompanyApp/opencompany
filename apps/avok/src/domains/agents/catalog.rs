//! Model choices and validation from the application-owned AI catalog.

use std::{collections::BTreeMap, sync::Arc};

use laravel::crypt::Encrypter;
use opencompany_ai::{AuthMode, Catalog, ProviderInfo};
use serde::Serialize;

use crate::{
    domains::{
        chat::invalid,
        integrations::codex::Codex,
        runtime::providers::{ProviderDefaults, WorkspaceSettings, configured, workspace_settings},
    },
    models::workspace_scope::WorkspaceScope,
};

/// Shared process snapshot of provider metadata and operator defaults.
pub(crate) struct AgentCatalog {
    pub catalog: Catalog,
    pub defaults: ProviderDefaults,
    pub codex: Arc<Codex>,
}

/// Safe public picker metadata. Provider credential and URL settings stay private.
#[derive(Serialize)]
pub(crate) struct ModelOption {
    id: String,
    provider: String,
    provider_name: String,
    #[serde(rename = "model")]
    model_id: String,
    name: String,
    icon: String,
}

impl AgentCatalog {
    /// Resolve importer aliases and enforce both the catalog and any workspace model list.
    /// No outgoing request or token refresh occurs during provisioning.
    pub async fn validate(&self, scope: &WorkspaceScope, brain: &str) -> laravel::Result<()> {
        let model_error = || {
            invalid(
                "brain",
                "Choose a provider and model from the workspace catalog.",
            )
        };
        let (key, hint) = brain.split_once(':').ok_or_else(model_error)?;
        let (provider, id, _) = self.catalog.resolve(key, hint).ok_or_else(model_error)?;
        let settings = workspace_settings(scope, &provider.id, &encrypter()?)
            .await?
            .ok_or_else(model_error)?;
        let models = effective_models(provider, &settings);
        if !models.contains_key(&id) && !models.contains_key(hint) {
            return Err(model_error());
        }
        Ok(())
    }

    /// List models with configured endpoints or credentials in the selected workspace.
    pub async fn options(&self, scope: &WorkspaceScope) -> laravel::Result<Vec<ModelOption>> {
        let mut options = Vec::new();
        let encrypter = encrypter()?;
        for provider in self.catalog.providers() {
            let Some(settings) = workspace_settings(scope, &provider.id, &encrypter).await? else {
                continue;
            };
            let available = if provider.auth == AuthMode::Oauth {
                self.codex.presence().await?.1
            } else {
                configured(provider, &self.defaults, &settings)
            };
            if !available {
                continue;
            }
            for (model_id, name) in effective_models(provider, &settings) {
                options.push(ModelOption {
                    id: format!("{}:{model_id}", provider.id),
                    provider: provider.id.clone(),
                    provider_name: provider.name.clone(),
                    model_id,
                    name,
                    icon: provider
                        .icon
                        .clone()
                        .unwrap_or_else(|| "ph:brain".to_owned()),
                });
            }
        }
        Ok(options)
    }
}

fn encrypter() -> laravel::Result<Encrypter> {
    Ok(Encrypter::from_config(&laravel::config().app)?)
}

/// Configured replacements may name local models missing from the shipped metadata.
fn effective_models(
    provider: &ProviderInfo,
    settings: &WorkspaceSettings,
) -> BTreeMap<String, String> {
    let overlays = settings
        .models
        .as_object()
        .filter(|models| !models.is_empty());
    let mut models: BTreeMap<_, _> = match overlays {
        Some(overlays) => overlays
            .iter()
            .filter_map(|(id, label)| label.as_str().map(|name| (id.clone(), name.to_owned())))
            .collect(),
        None => provider
            .models
            .iter()
            .map(|(id, metadata)| (id.clone(), metadata.label.clone()))
            .collect(),
    };
    if overlays.is_none() {
        for id in provider
            .default_model
            .iter()
            .chain(settings.default_model.iter())
            .chain(&settings.enabled_models)
        {
            models.entry(id.clone()).or_insert_with(|| id.clone());
        }
    }
    if !settings.enabled_models.is_empty() {
        models.retain(|id, _| settings.enabled_models.contains(id));
    }
    models
}
