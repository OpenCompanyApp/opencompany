//! Catalog-backed provider settings and named account lifecycle.

use laravel::{config::Env, http::StatusCode};
use net::{NetPolicy, SafeClient};
use opencompany_ai::{ApiFormat, AuthMode, Catalog, ChatRequest, Message, ProviderInfo};
use serde::Deserialize;
use serde_json::{Map, Value, json};
use url::Url;

use crate::{
    domains::runtime::providers::{
        CodexCredentials, ProviderDefaults, ProviderResolver, WorkspaceSettings,
        configured as usable, workspace_settings,
    },
    http::api_v1::{ApiError, ErrorCode, ErrorEnvelope},
    models::{
        integrations::settings::{self, ProviderSettings},
        workspace_scope::WorkspaceScope,
    },
};

use super::{config, encrypt, encrypter, invalid};

/// Installation catalog and outbound network shared by provider operations.
pub(crate) struct AiSettings {
    pub catalog: Catalog,
    pub defaults: ProviderDefaults,
    pub network: SafeClient,
    pub web: web::registry::WebProviderRegistry,
    pub chat: super::other_providers::ChatCatalog,
}

impl AiSettings {
    /// Load the embedded provider metadata and construct the no-redirect client.
    pub fn from_env(env: &Env) -> Result<Self, Box<dyn std::error::Error>> {
        Ok(Self {
            catalog: Catalog::bundled()?,
            defaults: ProviderDefaults::from_env(env),
            network: SafeClient::new(provider_policy(env)?)?,
            web: web::registry::WebProviderRegistry::bundled()?,
            chat: super::other_providers::ChatCatalog::from_env(env)?,
        })
    }

    /// Use the same credential and model selection as the runtime.
    pub fn resolver<'a>(
        &'a self,
        key: &'a laravel::crypt::Encrypter,
        codex: &'a dyn CodexCredentials,
    ) -> ProviderResolver<'a> {
        ProviderResolver {
            catalog: &self.catalog,
            defaults: &self.defaults,
            encrypter: key,
            network: &self.network,
            codex,
        }
    }

    /// Describe what the operator's environment gives this account. Only the
    /// presence of a key leaves this method.
    pub fn installation(
        &self,
        provider: &ProviderInfo,
        row: Option<&ProviderSettings>,
    ) -> laravel::Result<Installation> {
        let saved = match row {
            Some(row) => serde_json::from_value(Value::Object(config(&row.config)?))
                .map_err(|_| laravel::Error::msg("Provider settings are invalid."))?,
            None => WorkspaceSettings::default(),
        };
        Ok(Installation {
            key: self.defaults.lends_key(provider, &saved),
            enabled: usable(provider, &self.defaults, &WorkspaceSettings::default()),
        })
    }

    /// Probe the selected model through the AI crate. Draft changes stay in
    /// memory and provider errors are replaced with a fixed validation error.
    pub async fn check(
        &self,
        scope: &WorkspaceScope,
        provider: &ProviderInfo,
        alias: Option<&str>,
        patch: Patch,
        codex: &dyn CodexCredentials,
    ) -> laravel::Result<()> {
        let row = selected(scope, &provider.id, alias).await?;
        let fields = merge(&definition(provider), row.as_ref(), patch.config)?;
        let failure = || invalid("config", "Could not connect to the AI provider.");
        let workspace_settings =
            serde_json::from_value(Value::Object(fields)).map_err(|_| failure())?;
        let key = encrypter()?;
        let resolved = self
            .resolver(&key, codex)
            .resolve_settings(scope, &provider.id, "", workspace_settings)
            .await
            .map_err(|_| failure())?;
        let mut turn = ChatRequest::new(resolved.model, vec![Message::user("Reply with OK.")]);
        turn.options.max_output_tokens = Some(16);
        // Keep the diagnostic bounded independently of runtime turn timeouts.
        tokio::time::timeout(
            std::time::Duration::from_secs(20),
            resolved.client.generate(&turn),
        )
        .await
        .map_err(|_| failure())?
        .map_err(|_| failure())?;
        Ok(())
    }
}

/// Defaults from the operator's environment for one provider account.
#[derive(Clone, Copy, Default)]
pub(crate) struct Installation {
    /// The account can use the installation's key.
    key: bool,
    /// The provider works in a workspace that saved no settings for it.
    enabled: bool,
}

/// Public metadata and input schema for a catalog entry.
pub(crate) struct Definition<'a> {
    pub id: &'a str,
    pub name: &'a str,
    pub description: &'a str,
    pub icon: &'a str,
    pub api_format: Option<&'a str>,
    pub api_key_url: Option<&'a str>,
    pub models: Map<String, Value>,
    pub fields: Vec<Field<'a>>,
}

/// A settings field. Only non-secret fields are eligible for projection.
pub(crate) struct Field<'a> {
    pub key: &'a str,
    pub kind: &'a str,
    pub label: &'a str,
    pub default: Value,
    pub required: bool,
    pub placeholder: Option<&'a str>,
    pub hint: Option<&'a str>,
}

impl<'a> Field<'a> {
    pub fn new(key: &'a str, kind: &'a str, label: &'a str, default: Value) -> Self {
        Self {
            key,
            kind,
            label,
            default,
            required: false,
            placeholder: None,
            hint: None,
        }
    }
}

/// Derive the available fields and model labels from the AI catalog.
pub(crate) fn definition(provider: &ProviderInfo) -> Definition<'_> {
    let format = match provider.api_format {
        ApiFormat::ChatCompletions => "openai_compat",
        ApiFormat::Responses => "codex",
        ApiFormat::Anthropic => "anthropic",
        ApiFormat::Gemini => "gemini",
        ApiFormat::Ollama => "ollama",
        ApiFormat::Cohere => "cohere",
    };
    let fields = if provider.auth == AuthMode::Oauth {
        vec![Field::new(
            "oauth",
            "oauth_connect",
            "Connect account",
            Value::Null,
        )]
    } else {
        vec![
            Field::new("api_key", "secret", "API Key", Value::Null),
            Field::new("url", "url", "API URL", json!(provider.default_url)),
            Field::new(
                "default_model",
                "text",
                "Default Model",
                json!(provider.default_model),
            ),
        ]
    };
    Definition {
        id: &provider.id,
        name: &provider.name,
        description: provider.description.as_deref().unwrap_or_default(),
        icon: provider.icon.as_deref().unwrap_or("ph:gear"),
        api_format: Some(format),
        api_key_url: provider.api_key_url.as_deref(),
        models: provider
            .models
            .iter()
            .map(|(id, info)| {
                let label = if info.label.is_empty() {
                    id.as_str()
                } else {
                    &info.label
                };
                (id.clone(), json!(label))
            })
            .collect(),
        fields,
    }
}

/// Parse and validate an optional workspace alias.
pub(crate) fn valid_alias(value: &str, allow_legacy: bool) -> bool {
    (allow_legacy || !value.is_empty())
        && value.len() <= 32
        && value
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_')
}

/// Resolve the requested account. Unknown named credentials cannot silently
/// fall back to the installation or to another account.
pub(crate) async fn selected(
    scope: &WorkspaceScope,
    id: &str,
    alias: Option<&str>,
) -> laravel::Result<Option<ProviderSettings>> {
    let row = settings::account(scope, id, alias).await?;
    if alias.is_some() && row.is_none() {
        return Err(laravel::abort(404));
    }
    Ok(row)
}

/// An omitted setting inherits its stored value. A null config member removes
/// the override. Enabled, when present, must be a boolean.
#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Patch {
    #[serde(default, deserialize_with = "present")]
    pub enabled: Option<bool>,
    #[serde(default)]
    pub config: Map<String, Value>,
}

fn present<'de, D: serde::Deserializer<'de>, T: Deserialize<'de>>(
    d: D,
) -> Result<Option<T>, D::Error> {
    T::deserialize(d).map(Some)
}

/// Apply only provider-defined settings. Require an explicit credential when
/// changing the endpoint that would otherwise receive a saved secret.
pub(crate) fn merge(
    definition: &Definition<'_>,
    row: Option<&ProviderSettings>,
    patch: Map<String, Value>,
) -> laravel::Result<Map<String, Value>> {
    let mut previous = row
        .map(|row| config(&row.config))
        .transpose()?
        .unwrap_or_default();
    for (name, value) in &patch {
        let Some(field) = definition.fields.iter().find(|field| field.key == name) else {
            return Err(invalid(
                "config",
                "Use the fields declared by this provider.",
            ));
        };
        let valid = field.kind != "oauth_connect"
            && (value.is_null()
                || match field.kind {
                    "url" => value
                        .as_str()
                        .is_some_and(|text| text.len() <= 2048 && endpoint(text).is_some()),
                    "boolean" => value.is_boolean(),
                    "number" => value.is_number(),
                    "string_list" => value.as_array().is_some_and(|values| {
                        values.len() <= 100
                            && values.iter().all(|v| {
                                v.as_str().is_some_and(|v| !v.is_empty() && v.len() <= 2048)
                            })
                    }),
                    _ => value
                        .as_str()
                        .is_some_and(|text| text.chars().count() <= 8192),
                });
        if !valid {
            return Err(invalid(
                &format!("config.{name}"),
                "Enter a valid provider setting.",
            ));
        }
        if field.kind == "url" {
            let origin = |v: &Value| v.as_str().and_then(endpoint).map(|url| url.origin());
            let saved = previous
                .get(name)
                .filter(|v| !v.is_null())
                .unwrap_or(&field.default);
            let target = if value.is_null() {
                &field.default
            } else {
                value
            };
            if origin(saved) != origin(target)
                && definition.fields.iter().any(|field| {
                    field.kind == "secret"
                        && filled(previous.get(field.key))
                        && !patch.contains_key(field.key)
                })
            {
                return Err(invalid(
                    "config",
                    "Replace or clear saved credentials when changing the endpoint host.",
                ));
            }
        }
    }
    for (key, value) in patch {
        if value.is_null() {
            previous.remove(&key);
        } else {
            previous.insert(key, value);
        }
    }
    Ok(previous)
}

/// Write merged settings under the account lock to avoid concurrent lost edits.
pub(crate) async fn save(
    scope: &WorkspaceScope,
    definition: &Definition<'_>,
    alias: Option<&str>,
    patch: Patch,
) -> laravel::Result<ProviderSettings> {
    settings::mutate(scope, async move || {
        let mut row = selected(scope, definition.id, alias).await?;
        let config = merge(definition, row.as_ref(), patch.config)?;
        if let Some(agent) = config.get("default_agent_id").and_then(Value::as_str)
            && (laravel::str::Uuid::parse_str(agent).is_err()
                || crate::models::agents::find_agent(scope, agent)
                    .await?
                    .is_none())
        {
            return Err(laravel::abort(404));
        }
        let ciphertext = encrypt(&config)?;
        if let Some(mut row) = row.take() {
            let enabled = patch.enabled.unwrap_or(row.enabled);
            settings::replace(scope, &mut row, ciphertext, enabled).await?;
            return Ok(row);
        }
        let first = settings::accounts(scope, definition.id).await?.is_empty();
        settings::add_account(
            scope,
            definition.id,
            "",
            ciphertext,
            patch.enabled.unwrap_or(true),
            first,
        )
        .await
    })
    .await
}

/// Return only public catalog metadata, credential presence, and safe endpoints.
/// Without a saved row the account runs on the installation's defaults.
pub(crate) fn resource(
    definition: &Definition<'_>,
    row: Option<&ProviderSettings>,
    installation: Installation,
) -> laravel::Result<Value> {
    let value = row
        .map(|row| config(&row.config))
        .transpose()?
        .unwrap_or_default();
    let mut visible = Map::new();
    let mut credentials = Map::new();
    let mut fields = Vec::new();
    for field in &definition.fields {
        fields.push(json!({
            "key": field.key, "type": field.kind, "label": field.label,
            "required": field.required, "placeholder": field.placeholder, "hint": field.hint,
        }));
        let saved = value.get(field.key).filter(|value| !value.is_null());
        match field.kind {
            "secret" | "oauth_connect" => {
                credentials.insert(field.key.into(), json!(filled(saved)));
            }
            "url" => {
                let url = saved
                    .unwrap_or(&field.default)
                    .as_str()
                    .filter(|url| public_url(url));
                visible.insert(field.key.into(), json!(url));
            }
            _ => {
                visible.insert(field.key.into(), saved.unwrap_or(&field.default).clone());
            }
        }
    }
    let models = value
        .get("models")
        .and_then(Value::as_object)
        .unwrap_or(&definition.models);
    let models = models
        .iter()
        .filter(|(_, label)| label.is_string())
        .map(|(id, label)| (id.clone(), label.clone()))
        .collect::<Map<_, _>>();
    Ok(json!({
        "id": definition.id, "name": definition.name, "description": definition.description,
        "icon": definition.icon, "api_format": definition.api_format, "api_key_url": definition.api_key_url,
        "models": models, "enabled": row.map_or(installation.enabled, |row| row.enabled),
        "configured": has_secret(&value) || installation.key, "installation_key": installation.key,
        "fields": fields, "config": visible, "credentials": credentials
    }))
}

/// PHP's common secret presence check for legacy provider records.
fn has_secret(value: &Map<String, Value>) -> bool {
    [
        "api_key",
        "api_token",
        "access_token",
        "refresh_token",
        "token",
        "bearer_token",
        "client_secret",
        "password",
    ]
    .iter()
    .any(|key| filled(value.get(*key)))
}

pub(crate) fn filled(value: Option<&Value>) -> bool {
    value
        .and_then(Value::as_str)
        .is_some_and(|text| !text.trim().is_empty())
}

pub(super) fn endpoint(value: &str) -> Option<Url> {
    Url::parse(value)
        .ok()
        .filter(|url| matches!(url.scheme(), "http" | "https") && url.host().is_some())
}

pub(super) fn public_url(value: &str) -> bool {
    endpoint(value).is_some_and(|url| {
        url.username().is_empty()
            && url.password().is_none()
            && url.query().is_none()
            && url.fragment().is_none()
    })
}

/// Project a legacy or named account without decrypting credentials to the caller.
pub(crate) fn account_resource(row: &ProviderSettings) -> laravel::Result<Value> {
    Ok(json!({
        "id": row.id, "alias": row.account_alias, "enabled": row.enabled,
        "configured": has_secret(&config(&row.config)?), "is_default": row.is_default,
    }))
}

/// Create the first account as default, keeping later aliases opt-in.
pub(crate) async fn create_account(
    scope: &WorkspaceScope,
    id: &str,
    alias: &str,
) -> laravel::Result<Value> {
    settings::mutate(scope, async || {
        let rows = settings::accounts(scope, id).await?;
        if rows.iter().any(|row| row.account_alias == alias) {
            return Err(ApiError {
                status: StatusCode::CONFLICT,
                body: ErrorEnvelope::new(
                    ErrorCode::Conflict,
                    "This account alias is already in use.",
                ),
            }
            .into_laravel_error());
        }
        let row = settings::add_account(
            scope,
            id,
            alias,
            encrypt(&json!({}))?,
            true,
            rows.is_empty(),
        )
        .await?;
        account_resource(&row)
    })
    .await
}

/// Switch the default or remove a named account, restoring the legacy
/// account first when promoting a replacement.
pub(crate) async fn change_account(
    scope: &WorkspaceScope,
    id: &str,
    alias: &str,
    remove: bool,
) -> laravel::Result<()> {
    if !valid_alias(alias, false) {
        return Err(laravel::abort(404));
    }
    settings::mutate(scope, async || {
        let mut rows = settings::accounts(scope, id).await?;
        let index = rows
            .iter()
            .position(|row| row.account_alias == alias)
            .ok_or_else(|| laravel::abort(404))?;
        let row = rows.remove(index);
        if remove {
            settings::remove(scope, &row).await?;
            if row.is_default
                && let Some(replacement) = rows.first()
            {
                settings::set_default(scope, replacement, true).await?;
            }
        } else {
            for other in rows.iter().filter(|other| other.is_default) {
                settings::set_default(scope, other, false).await?;
            }
            settings::set_default(scope, &row, true).await?;
        }
        Ok(())
    })
    .await
}

/// Provider connections permit administrator-approved private origin exceptions
/// for on-premises deployments while keeping redirects disabled.
pub(crate) fn provider_policy(env: &Env) -> Result<NetPolicy, net::ConfigError> {
    let mut policy = NetPolicy::new();
    let allowed = env
        .get::<String>("AI_ALLOWED_PRIVATE_HOSTS")
        .unwrap_or_default();
    policy.allow_private_hosts(allowed.split(',').map(str::trim).filter(|s| !s.is_empty()))?;
    policy.any_port();
    Ok(policy)
}

/// Refresh the saved account's model directory. Empty responses preserve the
/// prior catalog. Store results only if the account did not change in flight.
pub(crate) async fn discover(
    ai: &AiSettings,
    codex: &dyn CodexCredentials,
    scope: &WorkspaceScope,
    provider: &ProviderInfo,
) -> laravel::Result<Value> {
    let row = selected(scope, &provider.id, None).await?;
    let fields = row
        .as_ref()
        .map(|row| config(&row.config))
        .transpose()?
        .unwrap_or_default();
    let failure = || invalid("provider", "Could not discover models for this provider.");
    let input = serde_json::from_value(Value::Object(fields)).map_err(|_| failure())?;
    let key = encrypter()?;
    let client = ai
        .resolver(&key, codex)
        .client_for(scope, provider, &input)
        .await
        .map_err(|_| failure())?;
    let models = client.discover_models().await.map_err(|_| failure())?;
    let installation = ai.installation(provider, row.as_ref())?;
    let mut definition = definition(provider);
    if models.is_empty() {
        return resource(&definition, row.as_ref(), installation);
    }
    definition.models = models
        .iter()
        .map(|(id, name)| (id.clone(), json!(name)))
        .collect();
    if let Some(original) = row {
        return settings::mutate(scope, async || {
            let mut row = selected(scope, &provider.id, None)
                .await?
                .filter(|row| row.id == original.id && row.config == original.config)
                .ok_or_else(|| laravel::abort(409))?;
            let mut fields = config(&row.config)?;
            fields.insert("models".into(), Value::Object(definition.models.clone()));
            let enabled = row.enabled;
            settings::replace(scope, &mut row, encrypt(&fields)?, enabled).await?;
            resource(&definition, Some(&row), installation)
        })
        .await;
    }
    resource(&definition, None, installation)
}

/// Report credential presence without opening the provider connection.
pub(crate) async fn configured(
    ai: &AiSettings,
    codex: &super::codex::Codex,
    scope: &WorkspaceScope,
    id: &str,
) -> laravel::Result<bool> {
    let Some(provider) = ai.catalog.provider(id) else {
        return Ok(ai.defaults.has_key(id));
    };
    if provider.auth == AuthMode::Oauth {
        return codex.presence().await.map(|(_, live)| live);
    }
    let settings = workspace_settings(scope, id, &encrypter()?).await?;
    Ok(settings.is_some_and(|settings| usable(provider, &ai.defaults, &settings)))
}
