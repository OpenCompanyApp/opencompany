//! Separate trust roots for project-number JWTs and Google OIDC ID tokens.

use async_trait::async_trait;
use std::sync::Arc;

use super::{KeySource, SigningKey};
use crate::{
    Error, Webhook, connector_http,
    connector_jwt::{self, CachedKeys, Discovery, fetch_keys},
};

const CHAT_IDENTITY: &str = "chat@system.gserviceaccount.com";
const CHAT_JWKS: &str =
    "https://www.googleapis.com/service_accounts/v1/jwk/chat@system.gserviceaccount.com";
const GOOGLE_JWKS: &str = "https://www.googleapis.com/oauth2/v3/certs";

/// OAuth scope for app-authenticated messages and cards.
pub const CHAT_BOT_SCOPE: &str = "https://www.googleapis.com/auth/chat.bot";

/// Identity and audience selected in the Chat app's authentication settings.
#[derive(Clone, Debug)]
pub enum Audience {
    /// JWTs signed directly by the Chat system service account.
    ProjectNumber(String),
    /// Google OIDC tokens with the verified Chat system service account email.
    EndpointUrl(String),
}

impl Audience {
    /// Validate trusted configuration without changing the exact JWT audience.
    pub(super) fn validate(&self) -> Result<(), Error> {
        match self {
            Self::ProjectNumber(number)
                if !number.is_empty() && number.bytes().all(|byte| byte.is_ascii_digit()) =>
            {
                Ok(())
            }
            Self::EndpointUrl(endpoint)
                if endpoint.starts_with("https://") && connector_http::safe_web_url(endpoint) =>
            {
                Ok(())
            }
            _ => Err(Error::Invalid("Google Chat audience")),
        }
    }

    /// Check the signature against the selected trust root and bind the token to
    /// the configured audience and Chat system identity.
    pub(super) async fn verify(
        &self,
        request: &Webhook<'_>,
        keys: &Arc<dyn KeySource>,
    ) -> Result<(), Error> {
        match self {
            Self::ProjectNumber(number) => {
                connector_jwt::verify(request, keys, &[CHAT_IDENTITY], number).await?;
            }
            Self::EndpointUrl(url) => {
                let (claims, _) = connector_jwt::verify(
                    request,
                    keys,
                    &["https://accounts.google.com", "accounts.google.com"],
                    url,
                )
                .await?;
                if claims.email.as_deref() != Some(CHAT_IDENTITY)
                    || claims.email_verified != Some(true)
                {
                    return Err(Error::Unauthorized);
                }
            }
        }
        Ok(())
    }
}

/// Google JWKS for exactly one configured authentication mode.
pub struct GoogleKeys(CachedKeys);

impl GoogleKeys {
    /// Create a rotating key cache. Project JWTs use the Chat service
    /// account's keys. Endpoint ID tokens use the Google Accounts keys.
    pub fn new(audience: &Audience) -> Result<Self, Error> {
        let endpoint = match audience {
            Audience::ProjectNumber(_) => CHAT_JWKS,
            Audience::EndpointUrl(_) => GOOGLE_JWKS,
        };
        Ok(Self(CachedKeys::new(GoogleDiscovery {
            endpoint,
            client: connector_http::client()?,
        })))
    }
}

#[async_trait]
impl KeySource for GoogleKeys {
    async fn key(&self, kid: &str) -> Result<Option<SigningKey>, Error> {
        self.0.key(kid).await
    }
}

struct GoogleDiscovery {
    client: reqwest::Client,
    endpoint: &'static str,
}

#[async_trait]
impl Discovery for GoogleDiscovery {
    async fn fetch(&self) -> Result<Vec<SigningKey>, Error> {
        fetch_keys(&self.client, self.endpoint).await
    }
}

/// An app-supplied service-account token provider, such as a workload identity
/// or a credential-backed OAuth source. Return a current token for the
/// supplied scope on each call. Caching belongs to the provider.
#[async_trait]
pub trait TokenSource: Send + Sync {
    async fn access_token(&self, scope: &str) -> Result<String, Error>;
}
