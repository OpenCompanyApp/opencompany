//! Resolve workspace provider configuration without process-global mutations.
//! Transport URLs are checked by the shared egress policy before receiving any
//! credentials. Codex refresh and token persistence are owned by its adapter.

use std::{collections::BTreeMap, time::Duration};

use async_trait::async_trait;
use laravel::{config::Env, crypt::Encrypter};
use net::{RedirectPolicy, SafeClient};
use opencompany_ai::{AuthMode, Catalog, ChatClient, Credentials, ModelInfo, Provider, Timeouts};
use serde::Deserialize;
use serde_json::Value;
use url::Url;

use crate::models::{integrations::settings::provider_settings, workspace_scope::WorkspaceScope};

/// Installation defaults. Environment keys are kept here with the PHP
/// configuration vocabulary so the catalog remains credential-free.
pub struct ProviderDefaults {
    brain: String,
    timeout: Duration,
    providers: BTreeMap<String, InstallProvider>,
}

struct InstallProvider {
    key: Option<String>,
    url: Option<String>,
}

impl ProviderDefaults {
    /// Capture the operator's settings once at process startup.
    pub fn from_env(env: &Env) -> Self {
        let providers = crate::config::runtime_ai::PROVIDER_ENVIRONMENT
            .into_iter()
            .map(|(id, key, url)| {
                (
                    id.to_owned(),
                    InstallProvider {
                        key: env.get(key),
                        url: env.get(url),
                    },
                )
            })
            .collect();
        Self {
            brain: env
                .get("AI_DEFAULT_FOR_AGENTS")
                .unwrap_or_else(|| crate::config::runtime_ai::DEFAULT_AGENT_PROVIDER.into()),
            timeout: Duration::from_secs(
                env.get::<u64>("AI_REQUEST_TIMEOUT").unwrap_or(300).max(1),
            ),
            providers,
        }
    }
    /// Check whether an installation fallback credential is present.
    pub(crate) fn has_key(&self, provider: &str) -> bool {
        self.providers
            .get(provider)
            .and_then(|entry| nonempty(entry.key.as_deref()))
            .is_some()
    }
}

/// Workspace-scoped request for a Codex access token and account identifier.
/// Return None when unlinked, expired without refresh, or disabled.
#[async_trait]
pub trait CodexCredentials: Send + Sync {
    async fn credentials(&self, scope: &WorkspaceScope) -> laravel::Result<Option<Credentials>>;
}

#[derive(Default, Deserialize)]
pub(crate) struct WorkspaceSettings {
    api_key: Option<String>,
    url: Option<String>,
    pub(crate) default_model: Option<String>,
    #[serde(default)]
    pub(crate) models: Value,
    #[serde(default, deserialize_with = "enabled_models")]
    pub(crate) enabled_models: Vec<String>,
}

/// Load the runtime's default workspace configuration. An absent row means
/// inherit installation defaults. A disabled row blocks that inheritance.
pub(crate) async fn workspace_settings(
    scope: &WorkspaceScope,
    provider: &str,
    encrypter: &Encrypter,
) -> laravel::Result<Option<WorkspaceSettings>> {
    match provider_settings(scope, provider).await? {
        Some(row) if !row.enabled => Ok(None),
        Some(row) => {
            let fields = crate::domains::integrations::decrypt_config(encrypter, &row.config)?;
            let config = serde_json::from_value(Value::Object(fields))
                .map_err(|_| laravel::Error::msg("Provider settings are invalid."))?;
            Ok(Some(config))
        }
        None => Ok(Some(WorkspaceSettings::default())),
    }
}

/// Check supported configuration modes for the model picker without resolving
/// remote endpoints, refreshing credentials or exposing their values.
pub(crate) fn configured(
    provider: &opencompany_ai::ProviderInfo,
    defaults: &ProviderDefaults,
    settings: &WorkspaceSettings,
) -> bool {
    let install = defaults.providers.get(&provider.id);
    let inherited_url = install
        .and_then(|config| nonempty(config.url.as_deref()))
        .or(provider.default_url.as_deref());
    let workspace_url = nonempty(settings.url.as_deref());
    match provider.auth {
        AuthMode::None => workspace_url.or(inherited_url).is_some(),
        AuthMode::Oauth => false,
        AuthMode::ApiKey => {
            nonempty(settings.api_key.as_deref()).is_some()
                || (workspace_url.is_none_or(|url| {
                    Some(url.trim_end_matches('/'))
                        == inherited_url.map(|url| url.trim_end_matches('/'))
                }) && install.is_some_and(|config| nonempty(config.key.as_deref()).is_some()))
        }
    }
}

fn enabled_models<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Vec<String>, D::Error> {
    Ok(Option::<Vec<String>>::deserialize(d)?.unwrap_or_default())
}

/// Resolved model and audit attribution. The transport owns its credentials.
pub struct ResolvedProvider {
    pub client: ChatClient,
    pub requested_provider: String,
    pub requested_model: String,
    pub model: String,
    pub model_info: ModelInfo,
    pub(crate) endpoint: Url,
}

/// Resolve a brain, workspace settings and secrets within one run. Catalog
/// metadata supplies defaults and preserves aliases and custom model handling.
pub struct ProviderResolver<'a> {
    pub catalog: &'a Catalog,
    pub defaults: &'a ProviderDefaults,
    pub encrypter: &'a Encrypter,
    pub network: &'a SafeClient,
    pub codex: &'a dyn CodexCredentials,
}

impl ProviderResolver<'_> {
    /// Read the PHP-compatible encrypted settings and build an isolated client
    /// for the active workspace. Errors do not include secret or URL values.
    pub async fn resolve(
        &self,
        scope: &WorkspaceScope,
        brain: Option<&str>,
    ) -> laravel::Result<ResolvedProvider> {
        self.resolve_model(scope, brain, true).await
    }

    /// Embedding and reranking models are explicitly selected in memory
    /// settings and may be absent from the workspace's chat model picker.
    /// The provider's enabled status, credential and endpoint rules still apply.
    pub(crate) async fn resolve_memory_model(
        &self,
        scope: &WorkspaceScope,
        brain: &str,
    ) -> laravel::Result<ResolvedProvider> {
        self.resolve_model(scope, Some(brain), false).await
    }

    async fn resolve_model(
        &self,
        scope: &WorkspaceScope,
        brain: Option<&str>,
        restrict_to_chat_models: bool,
    ) -> laravel::Result<ResolvedProvider> {
        let brain = brain
            .filter(|value| !value.trim().is_empty())
            .unwrap_or(&self.defaults.brain);
        let (provider_key, model_hint) = brain.split_once(':').unwrap_or((brain, ""));
        let provider = self
            .catalog
            .provider(provider_key)
            .ok_or_else(|| laravel::Error::msg("Agent provider is unknown."))?;
        let settings = workspace_settings(scope, &provider.id, self.encrypter)
            .await?
            .ok_or_else(|| laravel::Error::msg("Agent provider is disabled."))?;
        self.resolve_account(
            scope,
            provider_key,
            model_hint,
            settings,
            restrict_to_chat_models,
        )
        .await
    }

    /// Build a client for an authorized, already scoped account snapshot.
    /// Used for draft connection checks without persisting user input.
    pub(crate) async fn resolve_settings(
        &self,
        scope: &WorkspaceScope,
        provider_key: &str,
        model_hint: &str,
        settings: WorkspaceSettings,
    ) -> laravel::Result<ResolvedProvider> {
        self.resolve_account(scope, provider_key, model_hint, settings, true)
            .await
    }

    async fn resolve_account(
        &self,
        scope: &WorkspaceScope,
        provider_key: &str,
        model_hint: &str,
        settings: WorkspaceSettings,
        restrict_to_chat_models: bool,
    ) -> laravel::Result<ResolvedProvider> {
        let provider = self
            .catalog
            .provider(provider_key)
            .ok_or_else(|| laravel::Error::msg("Agent provider is unknown."))?;
        let requested_model = nonempty(Some(model_hint))
            .or_else(|| nonempty(settings.default_model.as_deref()))
            .or_else(|| settings.enabled_models.first().map(String::as_str))
            .or_else(|| {
                settings
                    .models
                    .as_object()?
                    .keys()
                    .next()
                    .map(String::as_str)
            })
            .or(provider.default_model.as_deref())
            .ok_or_else(|| laravel::Error::msg("Agent provider has no default model."))?;
        let (_, model_id, model_info) = self
            .catalog
            .resolve(provider_key, requested_model)
            .ok_or_else(|| laravel::Error::msg("Agent model could not be resolved."))?;
        if restrict_to_chat_models
            && !settings.enabled_models.is_empty()
            && !settings.enabled_models.contains(&model_id)
            && !settings
                .enabled_models
                .iter()
                .any(|id| id == requested_model)
        {
            return Err(laravel::Error::msg(
                "Agent model is disabled in this workspace.",
            ));
        }

        let (client, endpoint) = self.build_client(scope, provider, &settings).await?;
        Ok(ResolvedProvider {
            client,
            requested_provider: provider_key.to_owned(),
            requested_model: requested_model.to_owned(),
            model: model_id,
            model_info,
            endpoint,
        })
    }

    /// Build the same credential-bound client for management discovery,
    /// which does not require the provider to publish a default model.
    pub(crate) async fn client_for(
        &self,
        scope: &WorkspaceScope,
        provider: &opencompany_ai::ProviderInfo,
        settings: &WorkspaceSettings,
    ) -> laravel::Result<ChatClient> {
        self.build_client(scope, provider, settings)
            .await
            .map(|(client, _)| client)
    }

    async fn build_client(
        &self,
        scope: &WorkspaceScope,
        provider: &opencompany_ai::ProviderInfo,
        settings: &WorkspaceSettings,
    ) -> laravel::Result<(ChatClient, Url)> {
        if self.network.policy().redirect_policy() != RedirectPolicy::None {
            return Err(laravel::Error::msg(
                "Provider traffic requires a client with redirects disabled.",
            ));
        }
        let install = self.defaults.providers.get(&provider.id);
        let install_url = install
            .and_then(|config| nonempty(config.url.as_deref()))
            .or(provider.default_url.as_deref());
        let target = nonempty(settings.url.as_deref())
            .or(install_url)
            .ok_or_else(|| laravel::Error::msg("Agent provider has no configured endpoint."))?;
        let target_url = Url::parse(target)
            .map_err(|_| laravel::Error::msg("Agent provider endpoint is invalid."))?;
        self.network.policy().check_url(&target_url).map_err(|_| {
            laravel::Error::msg("Agent provider endpoint is blocked by network policy.")
        })?;
        let same_endpoint = install_url
            .is_some_and(|url| url.trim_end_matches('/') == target.trim_end_matches('/'));
        let workspace_key = nonempty(settings.api_key.as_deref());
        let credentials = match provider.auth {
            AuthMode::Oauth => {
                // A workspace-customized endpoint cannot receive an OAuth token.
                if !same_endpoint {
                    return Err(laravel::Error::msg(
                        "OAuth provider endpoint cannot be overridden.",
                    ));
                }
                self.codex
                    .credentials(scope)
                    .await?
                    .ok_or_else(|| laravel::Error::msg("Agent OAuth provider is not connected."))?
            }
            AuthMode::ApiKey | AuthMode::None => {
                // Never send an installation key to a workspace-selected host.
                let key = workspace_key.or_else(|| {
                    same_endpoint
                        .then_some(install)?
                        .and_then(|entry| nonempty(entry.key.as_deref()))
                });
                match key {
                    Some(key) => Credentials::ApiKey(key.to_owned()),
                    None if provider.auth == AuthMode::None => Credentials::None,
                    None => return Err(laravel::Error::msg("Agent provider key is unavailable.")),
                }
            }
        };
        let transport = Provider::new(provider.clone(), credentials, Some(target))
            .map_err(laravel::Error::from)?;
        let client = ChatClient::new(self.network.reqwest_client().clone(), transport)
            .with_timeouts(Timeouts {
                chat: self.defaults.timeout,
                ..Timeouts::default()
            });
        Ok((client, target_url))
    }
}

/// Blank PHP settings inherit their defaults.
fn nonempty(value: Option<&str>) -> Option<&str> {
    value.map(str::trim).filter(|text| !text.is_empty())
}
