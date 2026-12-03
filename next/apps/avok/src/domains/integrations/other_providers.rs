//! Map the app-owned chat adapter settings and the web registry to v1.

use std::{collections::BTreeMap, time::Duration};

use laravel::config::Env;
use opencompany_channels::{slack, telegram};
use serde::Deserialize;
use serde_json::{Map, Value};
use url::Url;
use web::registry::ProviderConfig;

use super::{
    invalid,
    providers::{Definition, Field, filled},
};

/// Chat adapter settings copied from the PHP integration catalog. These
/// declarations have no credentials or runtime-specific values.
pub(crate) struct ChatCatalog {
    entries: BTreeMap<String, ChatEntry>,
    telegram_origin: Option<Url>,
}

#[derive(Deserialize)]
struct ChatEntry {
    name: String,
    description: String,
    icon: String,
    config_fields: Map<String, Value>,
}

impl ChatCatalog {
    /// Read static input definitions and the operator-controlled Telegram origin.
    pub fn from_env(env: &Env) -> Result<Self, serde_json::Error> {
        let telegram_origin = env
            .get::<String>("TELEGRAM_BOT_API_BASE_URL")
            .as_deref()
            .and_then(super::providers::endpoint);
        Ok(Self {
            entries: serde_json::from_str(include_str!("catalog/chat.json"))?,
            telegram_origin,
        })
    }

    /// Produce a public definition for each supported settings record.
    pub fn definitions(&self) -> impl Iterator<Item = Definition<'_>> {
        self.entries.iter().map(|(id, entry)| Definition {
            id,
            name: &entry.name,
            description: &entry.description,
            icon: &entry.icon,
            api_format: None,
            api_key_url: None,
            models: Map::new(),
            fields: entry
                .config_fields
                .iter()
                .map(|(key, value)| Field {
                    key,
                    kind: match value["type"].as_str() {
                        Some("secret") => "secret",
                        Some("array") => "string_list",
                        _ => "text",
                    },
                    label: value["label"].as_str().unwrap_or(key),
                    default: Value::Null,
                    required: value["required"].as_bool().unwrap_or(false),
                    placeholder: None,
                    hint: value["hint"].as_str(),
                })
                .collect(),
        })
    }

    /// Verify the live token for merged Telegram and Slack adapters. For
    /// settings of unported adapters, apply their declared input requirements.
    pub async fn check(
        &self,
        definition: &Definition<'_>,
        config: &Map<String, Value>,
    ) -> laravel::Result<()> {
        required(definition, config)?;
        let failure = || invalid("config", "Could not connect to the chat provider.");
        let token = config
            .get("api_key")
            .and_then(Value::as_str)
            .unwrap_or_default();
        match definition.id {
            "telegram" => {
                self.telegram(config)?
                    .identity()
                    .await
                    .map_err(|_| failure())?;
            }
            "slack" if filled(config.get("signing_secret")) => {
                let secret = config
                    .get("signing_secret")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                let adapter =
                    slack::Slack::new(slack::Config::new(secret, token)).map_err(|_| failure())?;
                tokio::time::timeout(Duration::from_secs(15), adapter.bot_user_id())
                    .await
                    .map_err(|_| failure())?
                    .map_err(|_| failure())?;
            }
            _ => {}
        }
        Ok(())
    }

    /// Build the native Bot API client from the current account snapshot.
    pub fn telegram(&self, config: &Map<String, Value>) -> laravel::Result<telegram::Telegram> {
        let failure = || invalid("config", "Could not connect to the chat provider.");
        let token = config
            .get("api_key")
            .or_else(|| config.get("access_token"))
            .and_then(Value::as_str)
            .ok_or_else(failure)?;
        let secret = config
            .get("webhook_secret")
            .and_then(Value::as_str)
            .unwrap_or("connection-check");
        let mut settings =
            telegram::Config::hosted(token.into(), secret.into()).map_err(|_| failure())?;
        if let Some(origin) = &self.telegram_origin {
            settings.api_base = origin.clone();
        }
        telegram::Telegram::new(settings).map_err(|_| failure())
    }
}

/// Derive web settings from the merged catalog and its readiness requirements.
pub(crate) fn web_definition(provider: &ProviderConfig) -> Option<Definition<'_>> {
    let id = provider.integration_id.as_deref()?;
    let mut fields = Vec::new();
    if provider.requires_api_key() || provider.options.contains_key("api_key") {
        let mut api_key = Field::new("api_key", "secret", "API Key", Value::Null);
        api_key.required = provider.requires_api_key();
        fields.push(api_key);
    }
    for (key, label) in [
        ("base_url", "API URL"),
        ("remote_url", "Remote MCP URL"),
        ("search_url", "Search URL"),
        ("reader_url", "Reader URL"),
    ] {
        if let Some(value) = provider.options.get(key) {
            let mut field = Field::new(key, "url", label, Value::Null);
            field.required = key == "base_url" && provider.requires_base_url();
            field.placeholder = value.as_str();
            fields.push(field);
        }
    }
    Some(Definition {
        id,
        name: provider
            .options
            .get("integration_name")
            .and_then(Value::as_str)
            .unwrap_or(&provider.label),
        description: "Search the web or retrieve pages through this provider.",
        icon: "ph:globe",
        api_format: None,
        api_key_url: provider.api_key_url.as_deref(),
        models: Map::new(),
        fields,
    })
}

/// The PHP web check tests credential presence without a live billable request.
pub(crate) fn required(
    definition: &Definition<'_>,
    config: &Map<String, Value>,
) -> laravel::Result<()> {
    for field in definition.fields.iter().filter(|field| field.required) {
        if !filled(config.get(field.key)) {
            return Err(invalid("config", &format!("{} is required.", field.label)));
        }
    }
    Ok(())
}
