//! Resolve a verified request identity without exposing credential material.

use axum::{extract::FromRequestParts, http::request::Parts};
use laravel::{http::StatusCode, session::Session};

use crate::{
    http::api_v1::{ApiError, ErrorCode, ErrorEnvelope},
    models::global_tables,
};

/// Laravel's web session identity slot, also read by the database session driver.
pub(crate) const SESSION_USER_KEY: &str = "_auth.web.id";

/// The authenticated actor. IDs are opaque and belong to their respective tables.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Identity {
    Human(String),
    Agent(String),
    ApiKey(String),
}

/// The credential that established the identity. Token scopes are metadata;
/// bearer secrets themselves must never enter a principal.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Authentication {
    Session,
    PersonalToken { id: String, scopes: Vec<String> },
    HostToken { id: String, scopes: Vec<String> },
}

/// An authenticated request actor. Only the guard constructs this value.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Principal {
    identity: Identity,
    authentication: Authentication,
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
}

impl<S: Send + Sync> FromRequestParts<S> for Principal {
    type Rejection = laravel::Error;

    async fn from_request_parts(parts: &mut Parts, _state: &S) -> laravel::Result<Self> {
        if let Some(principal) = parts.extensions.get::<Self>() {
            return Ok(principal.clone());
        }

        // An explicit credential never falls back to ambient browser authority.
        if parts
            .headers
            .contains_key(axum::http::header::AUTHORIZATION)
        {
            return Err(unauthenticated());
        }

        let id = parts
            .extensions
            .get::<Session>()
            .and_then(|session| session.get::<String>(SESSION_USER_KEY))
            .ok_or_else(unauthenticated)?;
        if !global_tables::human_exists(&id).await? {
            return Err(unauthenticated());
        }
        let principal = Self {
            identity: Identity::Human(id),
            authentication: Authentication::Session,
        };
        parts.extensions.insert(principal.clone());
        Ok(principal)
    }
}

/// Render absent and invalid credentials with the same API response.
fn unauthenticated() -> laravel::Error {
    ApiError {
        status: StatusCode::UNAUTHORIZED,
        body: ErrorEnvelope::new(ErrorCode::Unauthenticated, "Unauthenticated."),
    }
    .into_laravel_error()
}
