//! Commit a retryable command and its response together. Reference checks
//! execute before replay so a retained receipt cannot bypass current access.

use futures_util::future::BoxFuture;
use laravel::{
    Result,
    crypt::Encrypter,
    http::{Json, Request, StatusCode},
    time::ToSpan,
};
use serde_json::Value;
use sha2::{Digest, Sha256};

type Body = (StatusCode, Json<Value>);
use crate::{
    http::api_v1::{ErrorCode, problem},
    models::{api_replays, workspace_scope::WorkspaceScope},
};

/// Retain sensitive responses as ciphertext inside the workspace receipt.
#[derive(Clone, Copy)]
pub(super) enum ReplayMode {
    Standard,
    Encrypted { seconds: i64 },
}

impl ReplayMode {
    fn seal(self, body: &Value) -> Result<Value> {
        match self {
            Self::Standard => Ok(body.clone()),
            Self::Encrypted { .. } => {
                let key = Encrypter::from_config(&laravel::config().app)?;
                let encoded = serde_json::to_string(body)?;
                Ok(Value::String(key.encrypt_string(&encoded).map_err(
                    |_| laravel::Error::msg("Could not encrypt the replay response."),
                )?))
            }
        }
    }

    fn open(self, body: Value) -> Result<Value> {
        match self {
            Self::Standard => Ok(body),
            Self::Encrypted { .. } => {
                let invalid = || laravel::Error::msg("Invalid encrypted replay response.");
                let ciphertext = body.as_str().ok_or_else(invalid)?;
                let key = Encrypter::from_config(&laravel::config().app)?;
                let plain = key.decrypt_string(ciphertext).map_err(|_| invalid())?;
                serde_json::from_str(&plain).map_err(|_| invalid())
            }
        }
    }

    fn lifetime(self) -> laravel::time::Span {
        match self {
            Self::Standard => 24.hours(),
            Self::Encrypted { seconds } => seconds.seconds(),
        }
    }
}

/// Public response replay with the ordinary 24-hour retention.
pub(super) async fn command<'a>(
    scope: &WorkspaceScope,
    actor: &str,
    request: &Request,
    payload: &Value,
    operation: impl FnOnce() -> BoxFuture<'a, Result<Body>> + Send + 'a,
) -> Result<Body> {
    command_with(
        scope,
        actor,
        request,
        payload,
        ReplayMode::Standard,
        operation,
    )
    .await
}

/// Commit one replayable command under the selected retention and storage policy.
pub(super) async fn command_with<'a>(
    scope: &WorkspaceScope,
    actor: &str,
    request: &Request,
    payload: &Value,
    mode: ReplayMode,
    operation: impl FnOnce() -> BoxFuture<'a, Result<Body>> + Send + 'a,
) -> Result<Body> {
    let key = fingerprint(scope, actor, request)?;
    let payload_hash = match mode {
        // Preserve the digest of ordinary receipts already stored by the API.
        ReplayMode::Standard => hash(&serde_json::to_vec(payload)?),
        ReplayMode::Encrypted { .. } => {
            let mut payload = payload.clone();
            payload.sort_all_objects();
            hash(&serde_json::to_vec(&payload)?)
        }
    };
    let conflict = |message| problem(StatusCode::CONFLICT, ErrorCode::Conflict, message);
    WorkspaceScope::transaction(|| {
        Box::pin(async move {
            if !scope.claim_replay(&key).await? {
                return Err(conflict(
                    "A request with this idempotency key is in progress.",
                ));
            }
            let at = laravel::time::tz::TimeZone::UTC.to_datetime(laravel::now().timestamp());
            if let Some(record) = api_replays::receipt(scope, &key, at).await? {
                if record.payload_hash != payload_hash {
                    return Err(conflict(
                        "This idempotency key was already used with a different payload.",
                    ));
                }
                let status = u16::try_from(record.status)
                    .ok()
                    .and_then(|code| StatusCode::from_u16(code).ok())
                    .ok_or_else(|| laravel::Error::msg("Invalid replay status."))?;
                return Ok((status, Json(mode.open(record.body)?)));
            }

            let (status, Json(body)) = operation().await?;
            api_replays::store(
                scope,
                key,
                payload_hash,
                status.as_u16(),
                mode.seal(&body)?,
                at.checked_add(mode.lifetime())?,
            )
            .await?;
            Ok((status, Json(body)))
        })
    })
    .await
}

/// Bind staged work to the same authenticated intent as the replay receipt.
pub(super) fn fingerprint(
    scope: &WorkspaceScope,
    actor: &str,
    request: &Request,
) -> Result<String> {
    let key = request
        .header("idempotency-key")
        .filter(|key| {
            (1..=128).contains(&key.len())
                && key
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b"._~-".contains(&c))
        })
        .ok_or_else(|| {
            laravel::validation::InvalidInput::new().with(
                "idempotency_key",
                "A valid Idempotency-Key header is required.",
            )
        })?;
    Ok(hash(&serde_json::to_vec(&(
        scope.id(),
        actor,
        request.method().as_str(),
        request.uri().path(),
        key,
    ))?))
}

fn hash(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}
