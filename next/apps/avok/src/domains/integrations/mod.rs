//! Workspace integration administration and credential handling.

pub(crate) mod codex;
pub(crate) mod gateway;
pub(crate) mod mcp;
pub(crate) mod memory;
pub(crate) mod other_providers;
pub(crate) mod providers;
pub(crate) mod telegram;

use laravel::{crypt::Encrypter, http::StatusCode, validation::InvalidInput};
use opencompany_authz::{Effect, Request};
use serde::Serialize;
use serde_json::Value;

use crate::http::{
    api_v1::{ApiError, ErrorCode, ErrorEnvelope},
    auth::{AuthorizedWorkspace, Principal},
};

/// Evaluate the area capability after the authenticated workspace gate.
pub(crate) fn authorize(
    workspace: &AuthorizedWorkspace,
    principal: &Principal,
    action: &str,
) -> laravel::Result<()> {
    authorize_facts(workspace.facts(), principal, action)
}

/// Evaluate an area action with server-derived resource or installation facts.
fn authorize_facts(
    facts: &opencompany_authz::Facts,
    principal: &Principal,
    action: &str,
) -> laravel::Result<()> {
    let decision = opencompany_authz::decide(
        &Request {
            actor: Some(principal.id().into()),
            workspace: Some(facts.workspace.id.clone()),
            action: action.into(),
            ..Request::default()
        },
        facts,
    );
    if decision.effect == Effect::Allow {
        return Ok(());
    }
    Err(ApiError {
        status: StatusCode::FORBIDDEN,
        body: ErrorEnvelope::new(
            ErrorCode::AuthorizationReason(decision.reason_code.into()),
            decision.reason,
        ),
    }
    .into_laravel_error())
}

/// Parse the existing Laravel app key, including PHP's encrypted casts.
pub(crate) fn encrypter() -> laravel::Result<Encrypter> {
    Encrypter::from_config(&laravel::config().app)
        .map_err(|_| laravel::Error::msg("Integration encryption is unavailable."))
}

/// Store only framework-encrypted values and keep plaintext out of errors.
pub(crate) fn encrypt(value: &impl Serialize) -> laravel::Result<String> {
    encrypter()?
        .encrypt_string(&serde_json::to_string(value)?)
        .map_err(|_| laravel::Error::msg("Integration value could not be encrypted."))
}

/// Read a PHP encrypted array. Laravel stores an empty array as JSON `[]`.
pub(crate) fn config(ciphertext: &str) -> laravel::Result<serde_json::Map<String, Value>> {
    decrypt_config(&encrypter()?, ciphertext)
}

/// Framework-compatible config decoding shared by settings and inference.
pub(crate) fn decrypt_config(
    key: &Encrypter,
    ciphertext: &str,
) -> laravel::Result<serde_json::Map<String, Value>> {
    let plain = key
        .decrypt_string(ciphertext)
        .map_err(|_| laravel::Error::msg("Integration settings could not be decrypted."))?;
    match serde_json::from_str::<Value>(&plain) {
        Ok(Value::Object(fields)) => Ok(fields),
        Ok(Value::Array(items)) if items.is_empty() => Ok(Default::default()),
        _ => Err(laravel::Error::msg("Integration settings are invalid.")),
    }
}

/// Return a field validation error without exposing upstream details.
pub(crate) fn invalid(field: &str, message: &str) -> laravel::Error {
    InvalidInput::new().with(field, message).into()
}
