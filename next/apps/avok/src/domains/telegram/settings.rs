//! Narrow integrations seam for Telegram. The interim implementation reads
//! the existing encrypted PHP settings until Integrations supplies the same
//! scoped projection. Bot tokens and webhook secrets never enter jobs.

use laravel::{config::Env, crypt::Encrypter, str::Uuid};
use opencompany_channels::telegram::{Config, Telegram};
use serde::Deserialize;
use url::Url;

use crate::models::{global_tables, telegram::Setting, workspace_scope::WorkspaceScope};

/// Operator-controlled Bot API origins and feature switches.
pub(crate) struct TelegramSettings {
    api_base: Option<Url>,
    file_base: Option<Url>,
    pub batch_seconds: i64,
    pub mini_app: bool,
    pub drafts: bool,
    pub media_ingestion: bool,
    pub description_brain: Option<String>,
    pub transcription_brain: Option<String>,
}

impl TelegramSettings {
    /// Alternate API hosts are installation configuration, never tenant input.
    pub fn from_env(env: &Env) -> Result<Self, url::ParseError> {
        Ok(Self {
            api_base: env
                .get::<String>("TELEGRAM_BOT_API_BASE_URL")
                .filter(|value| !value.is_empty())
                .map(|value| Url::parse(&value))
                .transpose()?,
            file_base: env
                .get::<String>("TELEGRAM_BOT_API_FILE_BASE_URL")
                .filter(|value| !value.is_empty())
                .map(|value| Url::parse(&value))
                .transpose()?,
            batch_seconds: if env.get("TELEGRAM_TEXT_BATCHING_ENABLED").unwrap_or(true) {
                env.get::<i64>("TELEGRAM_TEXT_BATCH_WINDOW_SECONDS")
                    .unwrap_or(3)
                    .clamp(0, 30)
            } else {
                0
            },
            mini_app: env.get("TELEGRAM_MINI_APP_ENABLED").unwrap_or(true),
            drafts: env.get("TELEGRAM_DRAFT_STREAMING_ENABLED").unwrap_or(false),
            media_ingestion: env.get("TELEGRAM_MEDIA_INGESTION_ENABLED").unwrap_or(true),
            description_brain: enrichment_brain(
                env,
                "TELEGRAM_MEDIA_DESCRIPTION_PROVIDER",
                "TELEGRAM_MEDIA_DESCRIPTION_MODEL",
            ),
            transcription_brain: enrichment_brain(
                env,
                "TELEGRAM_MEDIA_TRANSCRIPTION_PROVIDER",
                "TELEGRAM_MEDIA_TRANSCRIPTION_MODEL",
            ),
        })
    }

    /// Build a wire adapter from a currently enabled connection.
    pub fn adapter(
        &self,
        connection: &Connection,
    ) -> Result<Telegram, opencompany_channels::Error> {
        self.adapter_with_secret(connection, &connection.config.webhook_secret)
    }

    /// Construct the adapter with a credential already selected by the
    /// verified ingress header or the staged registration command.
    pub fn adapter_with_secret(
        &self,
        connection: &Connection,
        secret: &str,
    ) -> Result<Telegram, opencompany_channels::Error> {
        let mut config = Config::hosted(connection.config.api_key.clone(), secret.to_owned())?;
        if let Some(base) = &self.api_base {
            config.api_base = base.clone();
        }
        config.file_base = self.file_base.clone();
        Telegram::new(config)
    }
}

/// Enrichment can send media to an AI provider. Only an explicit provider
/// and model select this side effect, without defaulting to unrelated models.
fn enrichment_brain(env: &Env, provider: &str, model_var: &str) -> Option<String> {
    if !env.get("TELEGRAM_MEDIA_ENRICHMENT_ENABLED").unwrap_or(true) {
        return None;
    }
    let provider = env
        .get::<String>(provider)
        .filter(|provider| !provider.trim().is_empty())?;
    let model_id = env
        .get::<String>(model_var)
        .filter(|name| !name.trim().is_empty())?;
    Some(format!("{provider}:{model_id}"))
}

/// Decrypted settings, intentionally without Debug or Serialize.
#[derive(Deserialize)]
pub(crate) struct ConnectionConfig {
    pub api_key: String,
    pub webhook_secret: String,
    pub pending_webhook_rotation: Option<WebhookRotation>,
    #[serde(default)]
    pub bot_username: Option<String>,
    #[serde(default)]
    pub default_agent_id: Option<String>,
    #[serde(default)]
    pub free_response: bool,
    #[serde(default)]
    allowed_users: serde_json::Value,
    #[serde(default)]
    allowed_telegram_users: serde_json::Value,
}

/// An encrypted replacement accepted during a potentially ambiguous Bot API update.
#[derive(Deserialize, serde::Serialize)]
pub(crate) struct WebhookRotation {
    pub intent: String,
    pub secret: String,
}

impl ConnectionConfig {
    /// Legacy configuration accepts a comma-delimited list or an array.
    /// Empty allows linked workspace members. Malformed restrictions fail closed.
    pub fn permits(&self, actor: &str) -> bool {
        let rules = match &self.allowed_users {
            serde_json::Value::Null => &self.allowed_telegram_users,
            serde_json::Value::Array(values) if values.is_empty() => &self.allowed_telegram_users,
            serde_json::Value::String(value) if value.trim().is_empty() => {
                &self.allowed_telegram_users
            }
            configured => configured,
        };
        match rules {
            serde_json::Value::Null => true,
            serde_json::Value::String(value) => {
                value.trim().is_empty() || value.split(',').any(|value| value.trim() == actor)
            }
            serde_json::Value::Array(values) => {
                values.is_empty()
                    || values.iter().any(|value| {
                        value.as_str() == Some(actor)
                            || value.as_i64().is_some_and(|id| id.to_string() == actor)
                    })
            }
            _ => false,
        }
    }
}

/// Enabled connection with its database-assigned workspace namespace.
pub(crate) struct Connection {
    pub id: String,
    pub workspace: Uuid,
    pub config: ConnectionConfig,
    pub default_account: bool,
}

/// Read settings by established workspace or enumerate pre-scope credential
/// candidates. Callers must verify the provider proof before exposing any row.
#[async_trait::async_trait]
pub(crate) trait ChatAdapterSettings: Send + Sync {
    async fn candidates(&self) -> laravel::Result<Vec<Connection>>;
    async fn connection(
        &self,
        scope: &WorkspaceScope,
        id: &str,
    ) -> laravel::Result<Option<Connection>>;
}

/// App-local compatibility adapter for existing Telegram configuration.
pub(crate) struct StoredSettings;

fn decode(encrypter: &Encrypter, row: Setting) -> Option<Connection> {
    let plain = encrypter.decrypt_string(&row.config).ok()?;
    Some(Connection {
        id: row.id,
        workspace: row.workspace_id,
        default_account: row.is_default || row.account_alias.is_empty(),
        config: serde_json::from_str(&plain).ok()?,
    })
}

#[async_trait::async_trait]
impl ChatAdapterSettings for StoredSettings {
    async fn candidates(&self) -> laravel::Result<Vec<Connection>> {
        let encrypter = Encrypter::from_config(&laravel::config().app)?;
        Ok(global_tables::telegram_connections()
            .await?
            .into_iter()
            .filter_map(|row| decode(&encrypter, row))
            .collect())
    }

    async fn connection(
        &self,
        scope: &WorkspaceScope,
        id: &str,
    ) -> laravel::Result<Option<Connection>> {
        let encrypter = Encrypter::from_config(&laravel::config().app)?;
        Ok(crate::models::telegram::enabled_setting(scope, id)
            .await?
            .and_then(|row| decode(&encrypter, row)))
    }
}

/// Assign one candidate to an authorized intent. The caller commits this
/// before contacting Telegram so both credentials can authenticate ingress.
pub(crate) async fn stage_rotation(
    scope: &WorkspaceScope,
    id: &str,
    intent: &str,
) -> laravel::Result<()> {
    change_rotation(scope, id, intent, false).await
}

/// Promote the registered credential after Telegram confirms the update.
pub(crate) async fn finish_rotation(
    scope: &WorkspaceScope,
    id: &str,
    intent: &str,
) -> laravel::Result<()> {
    change_rotation(scope, id, intent, true).await
}

async fn change_rotation(
    scope: &WorkspaceScope,
    id: &str,
    intent: &str,
    finish: bool,
) -> laravel::Result<()> {
    use crate::models::telegram;
    let row = telegram::lock_setting(scope, id)
        .await?
        .ok_or_else(|| laravel::abort(404))?;
    let encrypter = Encrypter::from_config(&laravel::config().app)?;
    let plain = encrypter
        .decrypt_string(&row.config)
        .map_err(|_| laravel::Error::msg("Unable to read Telegram settings."))?;
    let mut fields: serde_json::Map<String, serde_json::Value> = serde_json::from_str(&plain)
        .map_err(|_| laravel::Error::msg("Unable to read Telegram settings."))?;
    let pending = fields.get("pending_webhook_rotation");
    let existing = pending.and_then(|value| value["intent"].as_str());
    if finish {
        let secret = pending
            .filter(|_| existing == Some(intent))
            .and_then(|value| value["secret"].as_str())
            .ok_or_else(|| laravel::abort(409))?
            .to_owned();
        fields.insert("webhook_secret".into(), secret.into());
        fields.remove("pending_webhook_rotation");
    } else if let Some(existing) = existing {
        return if existing == intent {
            Ok(())
        } else {
            Err(laravel::abort(409))
        };
    } else {
        let rotation = WebhookRotation {
            intent: intent.to_owned(),
            secret: format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple()),
        };
        fields.insert(
            "pending_webhook_rotation".into(),
            serde_json::to_value(rotation)?,
        );
    }
    telegram::save_setting(
        scope,
        id,
        encrypter.encrypt_string(&serde_json::to_string(&fields)?)?,
    )
    .await
}
