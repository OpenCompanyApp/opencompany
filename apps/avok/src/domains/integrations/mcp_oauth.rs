//! Use Avok's scoped vault for the MCP client's tokens and browser exchanges.

use std::sync::Arc;

use async_trait::async_trait;
use laravel::{
    str::Uuid,
    time::{Timestamp, ToSpan},
};
use laravel_core::context::Context;
use mcp_client::{
    AuthorizationStateStore, Error, OAuthError, PendingAuthorization, StoredToken, TokenStore,
    oauth::CredentialRefreshGuard,
};
use serde::{Serialize, de::DeserializeOwned};
use serde_json::json;
use sha2::{Digest, Sha256};
use tokio::sync::oneshot;
use url::Url;

use crate::{
    config::vault::Vault,
    domains::events::{Actor, ActorType, EventAudience, EventEnvelope, EventLog},
    models::{
        integrations::{
            mcp,
            mcp_vault::{self, NewPendingGrant},
        },
        workspace_scope::WorkspaceScope,
    },
};

pub(crate) const CALLBACK: &str = "/api/v1/mcp/oauth/callback";

/// Bind a pending grant to the exact authenticated browser and human.
pub(crate) struct Browser {
    pub actor: String,
    pub session: String,
}

/// A separate instance is built for one authorized server and connection. The
/// crate supplies a URL to the trait, never an address to look up globally.
pub(super) struct OAuthVault {
    // rmcp's transport worker runs outside the caller's task-local context.
    // Restore it for token I/O so queries and refresh locks use the same app.
    pub context: Context,
    pub key: Arc<Vault>,
    pub scope: WorkspaceScope,
    pub server: String,
    pub connection: Uuid,
    pub endpoint: Url,
    pub browser: Option<Browser>,
}

pub(crate) fn digest(value: &str) -> String {
    hex::encode(Sha256::digest(value.as_bytes()))
}

fn failure() -> Error {
    Error::OAuth(OAuthError::StoreFailed)
}

impl OAuthVault {
    fn validate_url(&self, url: &Url) -> Result<(), Error> {
        if self.endpoint != *url {
            return Err(failure());
        }
        Ok(())
    }

    fn seal(&self, value: &impl Serialize) -> Result<String, Error> {
        self.key
            .encrypter()
            .map_err(|_| failure())?
            .encrypt_string(&serde_json::to_string(value).map_err(|_| failure())?)
            .map_err(|_| failure())
    }

    fn open<T: DeserializeOwned>(&self, ciphertext: &str) -> Result<T, Error> {
        let value = self
            .key
            .encrypter()
            .map_err(|_| failure())?
            .decrypt_string(ciphertext)
            .map_err(|_| failure())?;
        serde_json::from_str(&value).map_err(|_| failure())
    }
}

#[async_trait]
impl TokenStore for OAuthVault {
    async fn load(&self, server: &Url) -> Result<Option<StoredToken>, Error> {
        self.validate_url(server)?;
        self.context
            .clone()
            .scope(mcp_vault::token(&self.scope, self.connection))
            .await
            .map_err(|_| failure())?
            .map(|secret| self.open(&secret.ciphertext))
            .transpose()
    }

    async fn save(&self, server: &Url, token: &StoredToken) -> Result<(), Error> {
        self.validate_url(server)?;
        let ciphertext = self.seal(token)?;
        let connected = token.is_authorized();
        self.context
            .clone()
            .scope(self.scope.serialize(async || {
                // A reconfiguration retires the connection. A stale completion
                // cannot write to the new credential slot or mark the server linked.
                mcp_vault::store_token(&self.scope, self.connection, ciphertext).await?;
                if connected && let Some(browser) = &self.browser {
                    mcp::reset_trust(&self.scope, &self.server).await?;
                    let mut event = EventEnvelope::new(
                        "mcp.oauth_authorized".parse()?,
                        "integrations".parse()?,
                        Actor {
                            kind: ActorType::Human,
                            id: Some(browser.actor.parse()?),
                        },
                        EventAudience::Internal,
                    );
                    event.source_ref = Some(self.server.parse()?);
                    event.payload = Some(json!({"server_id": self.server}));
                    laravel::resolve::<EventLog>()
                        .await?
                        .append_current(&self.scope, event)
                        .await?;
                }
                mcp::mark_oauth(&self.scope, &self.server, connected).await
            }))
            .await
            .map_err(|_| failure())
    }

    async fn clear(&self, server: &Url) -> Result<(), Error> {
        self.validate_url(server)?;
        self.context
            .clone()
            .scope(self.scope.serialize(async || {
                if mcp_vault::connection(&self.scope, &self.server)
                    .await?
                    .is_some_and(|link| link.id == self.connection)
                {
                    mcp_vault::forget_token(&self.scope, self.connection).await?;
                    mcp::mark_oauth(&self.scope, &self.server, false).await?;
                }
                Ok(())
            }))
            .await
            .map_err(|_| failure())
    }

    async fn refresh_guard(&self, server: &Url) -> Result<Option<CredentialRefreshGuard>, Error> {
        self.validate_url(server)?;
        self.context
            .clone()
            .scope(async {
                let name = format!("mcp-oauth-refresh:{}:{}", self.scope.id(), self.connection);
                let lock = laravel::cache::lock(&name, 90.seconds()).map_err(|_| failure())?;
                let (ready, acquired) = oneshot::channel();
                let (release, released) = oneshot::channel::<()>();
                // The framework releases the distributed lock when its callback ends.
                // Dropping rmcp's owned guard closes the signal even on cancellation.
                laravel_core::task::spawn(async move {
                    let _ = lock
                        .block(15.seconds())
                        .get(|| async move {
                            if ready.send(()).is_ok() {
                                let _ = released.await;
                            }
                            Ok(())
                        })
                        .await;
                });
                acquired.await.map_err(|_| failure())?;
                Ok(Some(CredentialRefreshGuard::new(release)))
            })
            .await
    }
}

#[async_trait]
impl AuthorizationStateStore for OAuthVault {
    async fn save(&self, state: &str, pending: &PendingAuthorization) -> Result<(), Error> {
        let browser = self.browser.as_ref().ok_or_else(failure)?;
        let now = Timestamp::now();
        let expires_at = Timestamp::from_second(
            now.as_second() + PendingAuthorization::MAX_AGE.as_secs() as i64,
        )
        .map_err(|_| failure())?;
        mcp_vault::store_pending(
            &self.scope,
            NewPendingGrant {
                id: digest(state),
                connection_id: self.connection,
                actor_id: browser.actor.clone(),
                session_digest: browser.session.clone(),
                ciphertext: self.seal(pending)?,
                expires_at,
            },
        )
        .await
        .map_err(|_| failure())
    }

    async fn load(&self, state: &str) -> Result<Option<PendingAuthorization>, Error> {
        let browser = self.browser.as_ref().ok_or_else(failure)?;
        mcp_vault::pending(
            &self.scope,
            &digest(state),
            self.connection,
            &browser.actor,
            &browser.session,
        )
        .await
        .map_err(|_| failure())?
        .map(|row| self.open(&row.ciphertext))
        .transpose()
    }

    async fn delete(&self, state: &str) -> Result<(), Error> {
        let browser = self.browser.as_ref().ok_or_else(failure)?;
        mcp_vault::forget_pending(
            &self.scope,
            &digest(state),
            self.connection,
            &browser.actor,
            &browser.session,
        )
        .await
        .map_err(|_| failure())
    }
}
