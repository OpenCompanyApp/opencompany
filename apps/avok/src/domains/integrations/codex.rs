//! Installation Codex device authorization, refresh and runtime credentials.
//! Only outbound responses from the fixed, TLS-verified issuer supply claims.
//! Decoded JWT claims are account metadata, never app authentication evidence.

use std::{collections::BTreeSet, time::Duration};

use async_trait::async_trait;
use base64::{
    Engine,
    engine::general_purpose::{URL_SAFE, URL_SAFE_NO_PAD},
};
use laravel::{config::Env, crypt::Encrypter, str::Uuid, time::Timestamp};
use net::{CappedResponse, NetPolicy, SafeClient};
use opencompany_ai::Credentials;
use opencompany_authz::facts::Actor;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::{Value, json};

use crate::{
    domains::runtime::providers::CodexCredentials,
    http::auth::{AuthorizedWorkspace, Principal},
    models::{
        global_tables,
        integrations::codex::{self, CodexToken},
        workspace_scope::WorkspaceScope,
    },
};

use super::{authorize_facts, encrypt, encrypter, invalid};

const ISSUER: &str = "https://auth.openai.com";
const CLIENT_ID: &str = "app_EMoamEEZ73f0CkXaXp7hrann";
pub(crate) const DEVICE_TTL: i64 = 900;

#[derive(Deserialize, Serialize)]
struct Challenge {
    device_auth_id: String,
    #[serde(alias = "usercode")]
    user_code: String,
    #[serde(default)]
    interval: Value,
    #[serde(default)]
    expires_in: Value,
}

#[derive(Deserialize)]
struct Granted {
    access_token: String,
    refresh_token: Option<String>,
    id_token: Option<String>,
    #[serde(default)]
    expires_in: Value,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Poll {
    Code {
        authorization_code: String,
        code_verifier: String,
    },
    Granted(Granted),
}

/// Shared Codex service. The network never follows issuer redirects.
pub(crate) struct Codex {
    network: SafeClient,
    user_agent: String,
    operators: BTreeSet<String>,
}

impl Codex {
    /// Capture the installation's operator allowlist once at boot.
    pub fn from_env(env: &Env) -> Result<Self, net::Error> {
        Ok(Self {
            network: SafeClient::new(NetPolicy::new())?,
            user_agent: env.get("CODEX_USER_AGENT").unwrap_or_else(|| "opencompany".into()),
            operators: env
                .get::<String>("PLATFORM_OPERATOR_EMAILS")
                .unwrap_or_default()
                .split(',')
                .map(|email| email.trim().to_ascii_lowercase())
                .filter(|email| !email.is_empty())
                .collect(),
        })
    }

    /// The installation token is global. A workspace admin still needs the
    /// separate operator capability before reading or mutating it.
    pub async fn authorize(&self, workspace: &AuthorizedWorkspace, principal: &Principal) -> laravel::Result<()> {
        let operator = global_tables::account(principal.id())
            .await?
            .and_then(|account| account.email)
            .is_some_and(|email| self.operators.contains(&email.trim().to_ascii_lowercase()));
        let mut facts = workspace.facts().clone();
        if let Some(Actor::Human(human)) = facts.actors.get_mut(principal.id()) {
            human.platform_operator = operator;
        }
        authorize_facts(&facts, principal, "settings.diagnostics.platform")
    }

    /// Issue and persist one device challenge, returning only browser-facing fields.
    pub async fn start(&self, scope: &WorkspaceScope, actor: &str) -> laravel::Result<Value> {
        let failure = || invalid("codex", "Codex could not start device authorization.");
        let response = self
            .post(
                "/api/accounts/deviceauth/usercode",
                "application/json",
                json!({"client_id": CLIENT_ID}).to_string(),
            )
            .await
            .map_err(|()| failure())?;
        let challenge: Challenge = decode(response).await.map_err(|()| failure())?;
        if challenge.device_auth_id.is_empty() || challenge.user_code.is_empty() {
            return Err(failure());
        }
        let id = Uuid::new_v4();
        let ttl = seconds(&challenge.expires_in)
            .unwrap_or(DEVICE_TTL)
            .clamp(1, DEVICE_TTL);
        let expires_at = Timestamp::from_second(Timestamp::now().as_second() + ttl)?;
        let interval = poll_interval(&challenge);
        codex::start_attempt(scope, id, actor, encrypt(&challenge)?, expires_at).await?;
        Ok(json!({
            "id": id, "user_code": challenge.user_code, "verification_url": format!("{ISSUER}/codex/device"),
            "poll_interval_seconds": interval
        }))
    }

    /// Poll one active attempt within its tenant and actor. Completing the
    /// challenge and persisting the encrypted tokens is one transaction.
    pub async fn poll(&self, scope: &WorkspaceScope, actor: &str, id: Uuid) -> laravel::Result<Value> {
        global_tables::codex_transition(async || {
            let attempt = codex::active(scope, id, actor).await?;
            let now = Timestamp::now();
            if attempt.next_poll_at > now {
                return Ok(json!({"status": "pending"}));
            }
            let key = encrypter()?;
            let challenge: Challenge = serde_json::from_str(&decrypt(&key, &attempt.challenge)?)
                .map_err(|_| laravel::Error::msg("Codex device challenge is invalid."))?;
            let failure = || invalid("codex", "Codex rejected the device authorization attempt.");
            let response = self
                .post(
                    "/api/accounts/deviceauth/token",
                    "application/json",
                    json!({"device_auth_id": challenge.device_auth_id, "user_code": challenge.user_code}).to_string(),
                )
                .await
                .map_err(|()| failure())?;
            if matches!(response.status().as_u16(), 403 | 404) {
                let next = Timestamp::from_second(now.as_second() + poll_interval(&challenge))?;
                codex::defer(scope, id, next).await?;
                return Ok(json!({"status": "pending"}));
            }
            let tokens = match decode(response).await.map_err(|()| failure())? {
                Poll::Code {
                    authorization_code,
                    code_verifier,
                } => self
                    .token(&[
                        ("grant_type", "authorization_code"),
                        ("code", &authorization_code),
                        ("code_verifier", &code_verifier),
                        ("redirect_uri", "https://auth.openai.com/deviceauth/callback"),
                    ])
                    .await
                    .map_err(|()| failure())?,
                Poll::Granted(tokens) => tokens,
            };
            let current = global_tables::codex_token().await?;
            let mut stored = token_row(tokens, None, &key)?;
            stored.id = current.map_or(0, |row| row.id);
            global_tables::save_codex_token(stored).await?;
            codex::remove(scope, id).await?;
            Ok(json!({"status": "complete"}))
        })
        .await
    }

    /// Link state without decryption, suitable for the workspace provider directory.
    pub async fn presence(&self) -> laravel::Result<(bool, bool)> {
        let row = global_tables::codex_token().await?;
        Ok((row.is_some(), row.is_some_and(|row| row.expires_at > Timestamp::now())))
    }

    async fn post(&self, path: &str, content_type: &str, body: String) -> Result<CappedResponse, ()> {
        self.network
            .post(format!("{ISSUER}{path}"))
            .map_err(|_| ())?
            .header("content-type", content_type)
            .header("user-agent", &self.user_agent)
            .timeout(Duration::from_secs(15))
            .body(body)
            .send_capped(128 * 1024)
            .await
            .map_err(|_| ())
    }

    async fn token(&self, fields: &[(&str, &str)]) -> Result<Granted, ()> {
        let body = url::form_urlencoded::Serializer::new(String::new())
            .append_pair("client_id", CLIENT_ID)
            .extend_pairs(fields.iter().copied())
            .finish();
        decode(
            self.post("/oauth/token", "application/x-www-form-urlencoded", body)
                .await?,
        )
        .await
    }
}

#[async_trait]
impl CodexCredentials for Codex {
    /// Return the current usable credential, serializing access-token rotation
    /// against a competing refresh, connection or logout.
    async fn credentials(&self, _scope: &WorkspaceScope) -> laravel::Result<Option<Credentials>> {
        global_tables::codex_transition(async || {
            let Some(mut row) = global_tables::codex_token().await? else {
                return Ok(None);
            };
            let key = encrypter()?;
            if row.expires_at.as_second() <= Timestamp::now().as_second() + 60 {
                let refresh = decrypt(&key, &row.refresh_token)?;
                if refresh.is_empty() {
                    return Ok(None);
                }
                let Ok(updated) = self
                    .token(&[("grant_type", "refresh_token"), ("refresh_token", &refresh)])
                    .await
                else {
                    return Ok(None);
                };
                row = token_row(updated, Some((&row, &refresh)), &key)?;
                let result = credentials(&key, &row)?;
                global_tables::save_codex_token(row).await?;
                return Ok(result);
            }
            credentials(&key, &row)
        })
        .await
    }
}

async fn decode<T: DeserializeOwned>(response: CappedResponse) -> Result<T, ()> {
    if !response.status().is_success() {
        return Err(());
    }
    let bytes = response.bytes().await.map_err(|_| ())?;
    serde_json::from_slice(&bytes).map_err(|_| ())
}

fn seconds(value: &Value) -> Option<i64> {
    value.as_i64().or_else(|| value.as_str()?.parse().ok())
}

fn poll_interval(challenge: &Challenge) -> i64 {
    seconds(&challenge.interval)
        .unwrap_or_default()
        .saturating_add(3)
        .clamp(1, DEVICE_TTL)
}

/// Convert verified-transport token metadata to the legacy encrypted row shape.
fn token_row(grant: Granted, previous: Option<(&CodexToken, &str)>, key: &Encrypter) -> laravel::Result<CodexToken> {
    if grant.access_token.is_empty() {
        return Err(invalid("codex", "Codex returned an invalid token."));
    }
    let access = claims(&grant.access_token);
    let id = grant.id_token.as_deref().map_or(Value::Null, claims);
    let prior = previous.map(|(row, _)| row);
    let email = id["email"]
        .as_str()
        .or_else(|| access["email"].as_str())
        .filter(|value| value.chars().count() <= 255)
        .map(str::to_owned)
        .or_else(|| prior.and_then(|row| row.email.clone()));
    let account_id = account_id(&access)
        .or_else(|| account_id(&id))
        .filter(|value| value.chars().count() <= 255)
        .map(str::to_owned)
        .or_else(|| prior.and_then(|row| row.account_id.clone()));
    let expires_at = Timestamp::from_second(
        Timestamp::now().as_second() + seconds(&grant.expires_in).unwrap_or(3600).clamp(1, 365 * 86400),
    )?;
    let token_data = match grant.id_token {
        Some(id) => Some(encrypt(&json!({"id_token": id}))?),
        None => prior.and_then(|row| row.token_data.clone()),
    };
    Ok(CodexToken {
        id: prior.map_or(0, |row| row.id),
        access_token: seal(key, &grant.access_token)?,
        refresh_token: seal(
            key,
            grant
                .refresh_token
                .as_deref()
                .filter(|s| !s.is_empty())
                .or_else(|| previous.map(|(_, refresh)| refresh))
                .unwrap_or_default(),
        )?,
        expires_at,
        account_id,
        email,
        token_data,
        updated_at: None,
    })
}

fn credentials(key: &Encrypter, row: &CodexToken) -> laravel::Result<Option<Credentials>> {
    let Some(account_id) = row.account_id.as_ref().filter(|value| !value.is_empty()) else {
        return Ok(None);
    };
    Ok(Some(Credentials::Codex {
        bearer: decrypt(key, &row.access_token)?,
        account_id: account_id.clone(),
    }))
}

fn seal(key: &Encrypter, value: &str) -> laravel::Result<String> {
    key.encrypt_string(value)
        .map_err(|_| laravel::Error::msg("Codex credential could not be encrypted."))
}

fn decrypt(key: &Encrypter, value: &str) -> laravel::Result<String> {
    key.decrypt_string(value)
        .map_err(|_| laravel::Error::msg("Codex credential could not be decrypted."))
}

fn claims(jwt: &str) -> Value {
    let mut parts = jwt.split('.');
    match (parts.next(), parts.next(), parts.next(), parts.next()) {
        (Some(_), Some(body), Some(_), None) => URL_SAFE_NO_PAD
            .decode(body)
            .or_else(|_| URL_SAFE.decode(body))
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default(),
        _ => Value::Null,
    }
}

fn account_id(claims: &Value) -> Option<&str> {
    [
        &claims["chatgpt_account_id"],
        &claims["https://api.openai.com/auth"]["chatgpt_account_id"],
        &claims["organizations"][0]["id"],
    ]
    .into_iter()
    .filter_map(Value::as_str)
    .find(|id| !id.is_empty())
}
