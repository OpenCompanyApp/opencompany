//! Resolve a verified request identity without exposing credential material.

use std::{fmt, time::Duration};

use axum::{
    extract::FromRequestParts,
    http::{header, request::Parts},
};
use laravel::{
    auth::{Auth, Authenticatable},
    http::StatusCode,
    session::Session,
    str::Uuid,
};
use opencompany_authz::facts::ActorKind;

use super::tokens::{self, TokenRecord};
use crate::{
    http::api_v1::{ErrorCode, problem},
    models::{accounts::Account, global_tables},
};

/// Laravel's web session identity slot.
pub(crate) const SESSION_KEY: &str = "_auth.web";

/// The authenticated actor. IDs are opaque and belong to their respective tables.
/// Host tokens have a machine identity, never an impersonated user.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Identity {
    Human(String),
    Agent(String),
    ApiKey(String),
}

impl Identity {
    /// Actor kind as expected by the policy engine and audit chain.
    pub fn kind(&self) -> ActorKind {
        match self {
            Self::Human(_) => ActorKind::Human,
            Self::Agent(_) => ActorKind::Agent,
            Self::ApiKey(_) => ActorKind::ApiKey,
        }
    }
}

/// The credential that established the identity. Token scopes are metadata;
/// bearer secrets themselves must never enter a principal.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Authentication {
    Session,
    PersonalToken { id: String, scopes: Vec<String> },
    HostToken { id: String, scopes: Vec<String> },
}

/// A non-secret comparable handle for binding protocol controls to the same
/// credential that opened a realtime stream.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct CredentialBinding(String);

/// Server-private revalidation input. The debug output must never include it.
#[derive(Clone, Eq, PartialEq)]
enum Credential {
    Session { id: String, password_stamp: String },
    Token { workspace: Uuid, digest: String },
}

/// An authenticated request actor. Only the guard constructs this value.
#[derive(Clone, Eq, PartialEq)]
pub struct Principal {
    identity: Identity,
    authentication: Authentication,
    credential: Credential,
}

impl fmt::Debug for Principal {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.debug_struct("Principal")
            .field("identity", &self.identity)
            .field("authentication", &self.authentication)
            .finish_non_exhaustive()
    }
}

impl Principal {
    /// Stable identifier of the authenticated actor.
    pub fn id(&self) -> &str {
        match &self.identity {
            Identity::Human(id) | Identity::Agent(id) | Identity::ApiKey(id) => id,
        }
    }

    /// Actor kind and ID, independent of the credential used.
    pub fn identity(&self) -> &Identity {
        &self.identity
    }

    /// The kind of credential and its resolved restrictions.
    pub fn authentication(&self) -> &Authentication {
        &self.authentication
    }

    /// A browser session may exercise the human's policy rights. Bearer scopes
    /// further restrict those rights and never override the policy decision.
    pub fn require_scope(&self, action: &str) -> laravel::Result<()> {
        let scopes = match &self.authentication {
            Authentication::Session => return Ok(()),
            Authentication::PersonalToken { scopes, .. }
            | Authentication::HostToken { scopes, .. } => scopes,
        };
        if scopes.iter().any(|scope| scope == action) {
            return Ok(());
        }
        Err(problem(
            StatusCode::FORBIDDEN,
            ErrorCode::Forbidden,
            "The credential does not allow this action.",
        ))
    }

    /// Carry the token's tenant restriction to downstream services.
    pub fn token_workspace(&self) -> Option<Uuid> {
        match self.credential {
            Credential::Session { .. } => None,
            Credential::Token { workspace, .. } => Some(workspace),
        }
    }

    /// Conceal tenants outside the token's restriction.
    pub fn require_workspace(&self, workspace: Uuid) -> laravel::Result<()> {
        if self
            .token_workspace()
            .is_some_and(|allowed| allowed != workspace)
        {
            return Err(laravel::abort(404));
        }
        Ok(())
    }

    /// Return a stable protocol binding without exposing a session or bearer secret.
    pub fn credential_binding(&self) -> CredentialBinding {
        let binding = match &self.credential {
            Credential::Session { id, .. } => format!("session:{}", tokens::digest(id)),
            Credential::Token { digest, .. } => format!("token:{}", tokens::digest(digest)),
        };
        CredentialBinding(binding)
    }

    /// Revalidate the exact credential that opened a long-lived request.
    /// The caller rechecks tenant membership and resource policy separately.
    pub async fn refresh_credential(&self) -> laravel::Result<Self> {
        match &self.credential {
            Credential::Token { digest, .. } => {
                let record = global_tables::token_by_digest(digest)
                    .await?
                    .ok_or_else(unauthenticated)?;
                let updated = Self::from_token(record, digest.clone()).await?;
                if updated.credential_binding() == self.credential_binding() {
                    Ok(updated)
                } else {
                    Err(unauthenticated())
                }
            }
            Credential::Session { id, password_stamp } => {
                let config = &laravel::config().session;
                use laravel::config::session::Driver;
                let lifetime = Duration::from(config.lifetime);
                let alive = match &config.driver {
                    Driver::Database if config.connection.is_none() => {
                        let seconds = i64::try_from(lifetime.as_secs())?;
                        global_tables::live_session(id, self.id(), seconds).await?
                    }
                    Driver::Memory => {
                        use laravel::session::{MemoryStore, SessionStore};
                        laravel::resolve::<MemoryStore>()
                            .await?
                            .read(id, lifetime)
                            .await?
                            .is_some()
                    }
                    // Alternate drivers cannot attest the original credential
                    // outside its request through the public framework API.
                    _ => return Err(unauthenticated()),
                };
                let account = global_tables::account(self.id())
                    .await?
                    .ok_or_else(unauthenticated)?;
                if alive && *password_stamp == stamp(&account) {
                    Ok(self.clone())
                } else {
                    Err(unauthenticated())
                }
            }
        }
    }

    /// Resolve an explicit token separately from browser credentials.
    pub(super) async fn bearer(header: &str) -> laravel::Result<Self> {
        let (scheme, secret) = header.split_once(' ').ok_or_else(unauthenticated)?;
        if !scheme.eq_ignore_ascii_case("bearer") {
            return Err(unauthenticated());
        }
        let (record, digest) = tokens::resolve(secret).await?.ok_or_else(unauthenticated)?;
        Self::from_token(record, digest).await
    }

    /// Recheck that a personal token still belongs to a current member before
    /// exposing its actor, including if role or memberships changed since issue.
    async fn from_token(record: TokenRecord, digest: String) -> laravel::Result<Self> {
        let scopes = serde_json::from_str(&record.scopes)?;
        let id = record.id.to_string();
        let (identity, authentication) =
            match (record.kind.as_str(), record.user_id, record.host_id) {
                ("personal", Some(user), None) => {
                    if global_tables::workspace_facts(&user, record.workspace_id)
                        .await?
                        .is_none()
                    {
                        return Err(unauthenticated());
                    }
                    (
                        Identity::Human(user),
                        Authentication::PersonalToken { id, scopes },
                    )
                }
                ("host", None, Some(host)) => (
                    Identity::ApiKey(host.to_string()),
                    Authentication::HostToken { id, scopes },
                ),
                _ => return Err(unauthenticated()),
            };
        Ok(Self {
            identity,
            authentication,
            credential: Credential::Token {
                workspace: record.workspace_id,
                digest,
            },
        })
    }
}

/// Retain only a password-change stamp for out-of-request session checks.
fn stamp(account: &Account) -> String {
    tokens::digest(
        account
            .auth_password()
            .map_or("", |password| password.as_str()),
    )
}

impl<S: Send + Sync> FromRequestParts<S> for Principal {
    type Rejection = laravel::Error;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> laravel::Result<Self> {
        if let Some(principal) = parts.extensions.get::<Self>() {
            return Ok(principal.clone());
        }

        // An explicit credential never falls back to ambient browser authority.
        let principal = if let Some(header) = parts.headers.get(header::AUTHORIZATION) {
            Self::bearer(header.to_str().map_err(|_| unauthenticated())?).await?
        } else {
            let session = parts
                .extensions
                .get::<Session>()
                .cloned()
                .ok_or_else(unauthenticated)?;
            let account = Auth::<Account>::from_request_parts(parts, state)
                .await?
                .user()
                .await?
                .ok_or_else(unauthenticated)?;
            let password_stamp = stamp(&account);
            Self {
                identity: Identity::Human(account.id),
                authentication: Authentication::Session,
                credential: Credential::Session {
                    id: session.id(),
                    password_stamp,
                },
            }
        };
        parts.extensions.insert(principal.clone());
        Ok(principal)
    }
}

/// Render absent and invalid credentials with the same API response.
fn unauthenticated() -> laravel::Error {
    problem(
        StatusCode::UNAUTHORIZED,
        ErrorCode::Unauthenticated,
        "Unauthenticated.",
    )
}
