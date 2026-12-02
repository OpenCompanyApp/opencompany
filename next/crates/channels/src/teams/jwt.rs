//! RS256 and rotating JWKS support shared by the Teams and Google Chat adapters.
//! Provider modules own issuer, audience and any provider-specific claims.

use std::{
    sync::Arc,
    time::{Duration, Instant},
};

use async_trait::async_trait;
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use ring::signature::{RSA_PKCS1_2048_8192_SHA256, RsaPublicKeyComponents};
use serde::Deserialize;
use tokio::sync::Mutex;

use crate::{Error, Webhook};

/// A provider-published RSA verification key with optional channel endorsements.
#[derive(Clone, Debug, Deserialize)]
pub struct SigningKey {
    pub kid: String,
    pub kty: String,
    pub n: String,
    pub e: String,
    pub alg: Option<String>,
    #[serde(rename = "use")]
    pub usage: Option<String>,
    #[serde(default)]
    pub endorsements: Vec<String>,
}

/// Looks up a key from the configured provider's trust domain. A source must
/// never follow token-supplied key hints or mix unrelated providers' keys.
#[async_trait]
pub trait KeySource: Send + Sync {
    async fn key(&self, kid: &str) -> Result<Option<SigningKey>, Error>;
}

/// Trusted discovery fetcher behind the shared rotation cache.
#[async_trait]
pub(crate) trait Discovery: Send + Sync {
    async fn fetch(&self) -> Result<Vec<SigningKey>, Error>;
}

/// Keeps one provider key set and coalesces refreshes. An unknown key can
/// trigger an early refresh at most once per 30 seconds across all requests.
pub(crate) struct CachedKeys {
    discovery: Box<dyn Discovery>,
    state: Mutex<KeyCache>,
}

#[derive(Default)]
struct KeyCache {
    keys: Vec<SigningKey>,
    expires: Option<Instant>,
    last_attempt: Option<Instant>,
}

impl CachedKeys {
    pub(crate) fn new(discovery: impl Discovery + 'static) -> Self {
        Self {
            discovery: Box::new(discovery),
            state: Mutex::default(),
        }
    }
}

#[async_trait]
impl KeySource for CachedKeys {
    async fn key(&self, kid: &str) -> Result<Option<SigningKey>, Error> {
        let mut state = self.state.lock().await;
        let now = Instant::now();
        let fresh = state.expires.is_some_and(|until| now < until);
        let matching = state.keys.iter().find(|key| key.kid == kid);
        if fresh && matching.is_some() {
            return Ok(matching.cloned());
        }
        if state
            .last_attempt
            .is_some_and(|last| last.elapsed() < Duration::from_secs(30))
        {
            return if fresh {
                Ok(None)
            } else {
                Err(Error::Transport)
            };
        }
        state.last_attempt = Some(now);
        // An expired key set cannot authorize a request after a failed refresh.
        let keys = self.discovery.fetch().await?;
        if keys.is_empty() {
            return Err(Error::InvalidResponse);
        }
        state.expires = Some(Instant::now() + Duration::from_secs(3600));
        state.keys = keys;
        Ok(state.keys.iter().find(|key| key.kid == kid).cloned())
    }
}

/// Claims common to the providers. Field types reject ambiguous JWT inputs.
#[derive(Deserialize)]
pub(crate) struct Claims {
    pub aud: String,
    pub iss: String,
    exp: i64,
    nbf: Option<i64>,
    iat: Option<i64>,
    #[cfg(feature = "teams")]
    #[serde(rename = "serviceUrl")]
    pub service_url: Option<String>,
    #[cfg(feature = "google-chat")]
    pub email: Option<String>,
    #[cfg(feature = "google-chat")]
    pub email_verified: Option<bool>,
}

#[derive(Deserialize)]
struct Header {
    alg: String,
    kid: String,
    crit: Option<serde_json::Value>,
}

/// Validate the bearer token against locally configured trust and receipt time.
/// Tokens can select a key ID within that trust domain, never a URL or algorithm.
pub(crate) async fn verify(
    request: &Webhook<'_>,
    keys: &Arc<dyn KeySource>,
    issuers: &[&str],
    audience: &str,
) -> Result<(Claims, SigningKey), Error> {
    if request.method != http::Method::POST {
        return Err(Error::Invalid("webhook method"));
    }
    let mut headers = request.headers.get_all(http::header::AUTHORIZATION).iter();
    let value = headers
        .next()
        .and_then(|value| value.to_str().ok())
        .ok_or(Error::Unauthorized)?;
    let (scheme, token) = value.split_once(' ').ok_or(Error::Unauthorized)?;
    if headers.next().is_some() || !scheme.eq_ignore_ascii_case("bearer") || token.len() > 16_384 {
        return Err(Error::Unauthorized);
    }
    let (signed, sig) = token.rsplit_once('.').ok_or(Error::Unauthorized)?;
    let (header, payload) = signed.split_once('.').ok_or(Error::Unauthorized)?;
    let header: Header = decode_json(header)?;
    if header.alg != "RS256" || header.kid.is_empty() || header.crit.is_some() {
        return Err(Error::Unauthorized);
    }
    let claims: Claims = decode_json(payload)?;
    let now = request.received_at;
    let skew = 300;
    if audience.is_empty()
        || claims.aud != audience
        || !issuers.contains(&claims.iss.as_str())
        || claims.exp <= now.saturating_sub(skew)
        || claims
            .nbf
            .is_some_and(|nbf| nbf > now.saturating_add(skew) || nbf >= claims.exp)
        || claims
            .iat
            .is_some_and(|iat| iat > now.saturating_add(skew) || iat >= claims.exp)
    {
        return Err(Error::Unauthorized);
    }
    let key = keys.key(&header.kid).await?.ok_or(Error::Unauthorized)?;
    if key.kid != header.kid
        || key.kty != "RSA"
        || key.alg.as_deref().is_some_and(|alg| alg != "RS256")
        || key.usage.as_deref().is_some_and(|usage| usage != "sig")
    {
        return Err(Error::Unauthorized);
    }
    RsaPublicKeyComponents {
        n: decode(&key.n)?,
        e: decode(&key.e)?,
    }
    .verify(
        &RSA_PKCS1_2048_8192_SHA256,
        signed.as_bytes(),
        &decode(sig)?,
    )
    .map_err(|_| Error::Unauthorized)?;
    Ok((claims, key))
}

/// Decode a base64url JWT segment, rejecting invalid encodings and shapes.
fn decode_json<T: serde::de::DeserializeOwned>(value: &str) -> Result<T, Error> {
    serde_json::from_slice(&decode(value)?).map_err(|_| Error::Unauthorized)
}

fn decode(value: &str) -> Result<Vec<u8>, Error> {
    URL_SAFE_NO_PAD
        .decode(value)
        .map_err(|_| Error::Unauthorized)
}

/// Fetch a trusted JWKS document. Unsupported public keys are ignored.
pub(crate) async fn fetch_keys(
    client: &reqwest::Client,
    url: &str,
) -> Result<Vec<SigningKey>, Error> {
    #[derive(Deserialize)]
    struct Set {
        keys: Vec<serde_json::Value>,
    }
    let set = super::connector_http::send(client.get(url))
        .await?
        .json::<Set>()
        .await
        .map_err(|_| Error::InvalidResponse)?;
    Ok(set
        .keys
        .into_iter()
        .filter_map(|value| serde_json::from_value(value).ok())
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct Rotating(Arc<AtomicUsize>);

    #[async_trait]
    impl Discovery for Rotating {
        async fn fetch(&self) -> Result<Vec<SigningKey>, Error> {
            let round = self.0.fetch_add(1, Ordering::Relaxed);
            Ok(vec![SigningKey {
                kid: format!("key-{round}"),
                kty: "RSA".into(),
                n: String::new(),
                e: String::new(),
                alg: None,
                usage: None,
                endorsements: vec![],
            }])
        }
    }

    #[tokio::test]
    async fn refreshes_rotated_keys_and_bounds_missing_key_requests() {
        let calls = Arc::new(AtomicUsize::new(0));
        let cache = CachedKeys::new(Rotating(calls.clone()));
        assert!(cache.key("key-0").await.unwrap().is_some());
        assert!(cache.key("unknown").await.unwrap().is_none());
        assert_eq!(calls.load(Ordering::Relaxed), 1);
        cache.state.lock().await.last_attempt = Some(Instant::now() - Duration::from_secs(31));
        assert!(cache.key("key-1").await.unwrap().is_some());
        assert!(cache.key("key-0").await.unwrap().is_none());
        assert_eq!(calls.load(Ordering::Relaxed), 2);
    }
}
