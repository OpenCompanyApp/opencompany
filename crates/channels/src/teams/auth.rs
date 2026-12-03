//! Teams' two independent trust paths: Microsoft signs inbound webhooks, and
//! Entra issues client-credentials tokens for outbound Connector calls.

use std::time::{Duration, Instant};

use async_trait::async_trait;
use serde::Deserialize;
use tokio::sync::Mutex;

use crate::{
    Error, connector_http,
    connector_jwt::{CachedKeys, Discovery, fetch_keys},
};

use super::{KeySource, SigningKey};

pub(super) const ISSUER: &str = "https://api.botframework.com";
const METADATA: &str = "https://login.botframework.com/v1/.well-known/openidconfiguration";
const SCOPE: &str = "https://api.botframework.com/.default";

/// The public-cloud Bot Framework metadata and rotating signing key cache.
pub struct OpenIdKeys(CachedKeys);

impl OpenIdKeys {
    /// Build a cache scoped to trusted Microsoft endpoints. No I/O until used.
    pub fn new() -> Result<Self, Error> {
        Ok(Self(CachedKeys::new(OpenIdDiscovery(
            connector_http::client()?,
        ))))
    }
}

#[async_trait]
impl KeySource for OpenIdKeys {
    async fn key(&self, kid: &str) -> Result<Option<SigningKey>, Error> {
        self.0.key(kid).await
    }
}

struct OpenIdDiscovery(reqwest::Client);

#[async_trait]
impl Discovery for OpenIdDiscovery {
    async fn fetch(&self) -> Result<Vec<SigningKey>, Error> {
        #[derive(Deserialize)]
        struct Metadata {
            issuer: String,
            jwks_uri: String,
        }

        let metadata: Metadata = connector_http::send(self.0.get(METADATA))
            .await?
            .json()
            .await
            .map_err(|_| Error::InvalidResponse)?;
        let jwks = url::Url::parse(&metadata.jwks_uri).map_err(|_| Error::InvalidResponse)?;
        // A metadata change may rotate the path, but must keep authority with
        // the pinned public-cloud issuer and key-discovery origin.
        if metadata.issuer != ISSUER
            || jwks.scheme() != "https"
            || jwks.host_str() != Some("login.botframework.com")
            || jwks.port().is_some()
            || !jwks.username().is_empty()
            || jwks.password().is_some()
        {
            return Err(Error::InvalidResponse);
        }
        fetch_keys(&self.0, jwks.as_str()).await
    }
}

/// A secret bearer credential and its lifetime as reported by the token issuer.
pub struct AccessToken {
    pub value: String,
    pub expires_in: Duration,
}

/// Fetch a fresh token with the Bot Framework Connector audience. The adapter
/// wraps each source in a connection-local expiration cache.
#[async_trait]
pub trait TokenSource: Send + Sync {
    async fn fetch(&self) -> Result<AccessToken, Error>;
}

/// Public-cloud Entra client credentials for a tenant or botframework.com.
/// Secret values are held in memory and excluded from errors.
pub struct ClientCredentials {
    client: reqwest::Client,
    endpoint: String,
    app_id: String,
    app_secret: String,
}

impl ClientCredentials {
    /// Construct a token source from trusted connection configuration.
    pub fn new(tenant: &str, app_id: String, app_secret: String) -> Result<Self, Error> {
        if app_id.is_empty()
            || app_secret.is_empty()
            || tenant.is_empty()
            || matches!(tenant, "." | "..")
            || !tenant
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.'))
        {
            return Err(Error::Invalid("Teams credentials"));
        }
        Ok(Self {
            client: connector_http::client()?,
            endpoint: format!("https://login.microsoftonline.com/{tenant}/oauth2/v2.0/token"),
            app_id,
            app_secret,
        })
    }
}

#[async_trait]
impl TokenSource for ClientCredentials {
    async fn fetch(&self) -> Result<AccessToken, Error> {
        #[derive(Deserialize)]
        struct Token {
            access_token: String,
            token_type: String,
            expires_in: u64,
        }
        let body = form_urlencoded::Serializer::new(String::new())
            .extend_pairs([
                ("grant_type", "client_credentials"),
                ("scope", SCOPE),
                ("client_id", &self.app_id),
                ("client_secret", &self.app_secret),
            ])
            .finish();
        let token: Token = connector_http::send(
            self.client
                .post(&self.endpoint)
                .header(
                    http::header::CONTENT_TYPE,
                    "application/x-www-form-urlencoded",
                )
                .body(body),
        )
        .await?
        .json()
        .await
        .map_err(|_| Error::InvalidResponse)?;
        if !token.token_type.eq_ignore_ascii_case("bearer") {
            return Err(Error::InvalidResponse);
        }
        Ok(AccessToken {
            value: token.access_token,
            expires_in: Duration::from_secs(token.expires_in),
        })
    }
}

#[derive(Default)]
pub(super) struct TokenCache(Mutex<Option<(String, Instant)>>);

impl TokenCache {
    /// Serialize refreshes. Start the lifetime clock before the request to
    /// avoid caching a token past the provider's deadline during slow refreshes.
    pub(super) async fn get(&self, source: &dyn TokenSource) -> Result<String, Error> {
        let mut state = self.0.lock().await;
        let now = Instant::now();
        if let Some((token, until)) = state.as_ref()
            && now < *until
        {
            return Ok(token.clone());
        }
        let token = source.fetch().await?;
        let expires_at = now
            .checked_add(token.expires_in)
            .ok_or(Error::InvalidResponse)?;
        if token.value.is_empty() || expires_at <= Instant::now() {
            return Err(Error::InvalidResponse);
        }
        *state = Some((token.value.clone(), expires_at));
        Ok(token.value)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[derive(Default)]
    struct CountingSource(AtomicUsize);

    #[async_trait]
    impl TokenSource for CountingSource {
        async fn fetch(&self) -> Result<AccessToken, Error> {
            let count = self.0.fetch_add(1, Ordering::Relaxed);
            Ok(AccessToken {
                value: format!("fixture-{count}"),
                expires_in: Duration::from_secs(60),
            })
        }
    }

    #[tokio::test]
    async fn reuses_credentials_until_expiry_and_coalesces_initial_fetch() {
        let source = CountingSource::default();
        let cache = TokenCache::default();
        let (first, second) = tokio::join!(cache.get(&source), cache.get(&source));
        assert_eq!(first.unwrap(), "fixture-0");
        assert_eq!(second.unwrap(), "fixture-0");
        *cache.0.lock().await = Some(("expired-fixture".into(), Instant::now()));
        assert_eq!(cache.get(&source).await.unwrap(), "fixture-1");
    }
}
