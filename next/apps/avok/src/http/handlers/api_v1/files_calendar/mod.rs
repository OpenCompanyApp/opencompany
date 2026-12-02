//! OpenAPI transport and mutation semantics shared by Files and Calendar.

pub(crate) mod calendar;
pub(crate) mod files;
mod pagination;

use laravel::{
    http::{HeaderMap, StatusCode},
    str::Uuid,
    time::{SignedDuration, Timestamp, tz::Offset},
    validation::InvalidInput,
};
use serde::Serialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::{
    http::{
        api_v1::{ErrorCode, problem},
        auth::{AuthorizedWorkspace, Principal},
    },
    models::{api_replays, workspace_scope::WorkspaceScope, workspaces::Participant},
};

fn invalid(field: &str, message: &str) -> laravel::Error {
    InvalidInput::new().with(field, message).into()
}

fn read_query<T>(
    query: Result<axum::extract::Query<T>, axum::extract::rejection::QueryRejection>,
) -> laravel::Result<T> {
    query
        .map(|axum::extract::Query(value)| value)
        .map_err(|_| invalid("query", "The query parameters are invalid."))
}

fn uuid(id: &str) -> laravel::Result<Uuid> {
    Uuid::parse_str(id).map_err(|_| laravel::abort(404))
}

fn person(row: Participant) -> Value {
    json!({"id": row.id, "name": row.name, "avatar_url": row.avatar, "type": row.kind})
}

fn digest(bytes: impl AsRef<[u8]>) -> String {
    hex::encode(Sha256::digest(bytes))
}

/// Validate key and bind the receipt to the authenticated actor, workspace and path.
/// The supplied callback runs only once and commits with the receipt.
async fn replay<T>(
    headers: &HeaderMap,
    path: &axum::http::Uri,
    workspace: &AuthorizedWorkspace,
    actor: &Principal,
    status: StatusCode,
    payload: &impl Serialize,
    operation: impl std::future::Future<Output = laravel::Result<T>> + Send,
) -> laravel::Result<T>
where
    T: Serialize + serde::de::DeserializeOwned + Send,
{
    replay_response(headers, path, workspace, actor, payload, async {
        Ok((status, operation.await?))
    })
    .await
    .map(|(_, body)| body)
}

/// Store the command's actual status and body together, including for ensure-folder.
async fn replay_response<T>(
    headers: &HeaderMap,
    path: &axum::http::Uri,
    workspace: &AuthorizedWorkspace,
    actor: &Principal,
    payload: &impl Serialize,
    operation: impl std::future::Future<Output = laravel::Result<(StatusCode, T)>> + Send,
) -> laravel::Result<(StatusCode, T)>
where
    T: Serialize + serde::de::DeserializeOwned + Send,
{
    let key = headers
        .get("idempotency-key")
        .and_then(|value| value.to_str().ok())
        .filter(|key| {
            (1..=128).contains(&key.len())
                && key.bytes().all(|byte| {
                    byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'~' | b'-')
                })
        })
        .ok_or_else(|| {
            invalid(
                "idempotency_key",
                "A valid Idempotency-Key header is required.",
            )
        })?;
    let scope = workspace.scope();
    let id = digest(serde_json::to_vec(&(
        scope.id(),
        actor.id(),
        "POST",
        path.path(),
        key,
    ))?);
    let payload_hash = digest(serde_json::to_vec(payload)?);
    let conflict = || {
        problem(
            laravel::http::StatusCode::CONFLICT,
            ErrorCode::Conflict,
            "This idempotency key is in use for a different or in-progress request.",
        )
    };
    WorkspaceScope::transaction(|| {
        Box::pin(async move {
            if !scope.claim_replay(&id).await? {
                return Err(conflict());
            }
            let now = Timestamp::now();
            let at = Offset::UTC.to_datetime(now);
            if let Some(record) = api_replays::receipt(scope, &id, at).await? {
                if record.payload_hash != payload_hash {
                    return Err(conflict());
                }
                let ciphertext = record.body.as_str().ok_or_else(|| {
                    laravel::Error::msg("Invalid Files or Calendar replay receipt.")
                })?;
                let body = laravel::crypt::decrypt_string(ciphertext)?;
                let status = u16::try_from(record.status)
                    .ok()
                    .and_then(|code| StatusCode::from_u16(code).ok())
                    .ok_or_else(|| {
                        laravel::Error::msg("Invalid Files or Calendar replay status.")
                    })?;
                return Ok((status, serde_json::from_str(&body)?));
            }
            let (status, response) = operation.await?;
            let body = laravel::crypt::encrypt_string(&serde_json::to_string(&response)?)?;
            let expires =
                Offset::UTC.to_datetime(now.checked_add(SignedDuration::from_secs(86_400))?);
            api_replays::store(
                scope,
                id,
                payload_hash,
                status.as_u16(),
                Value::String(body),
                expires,
            )
            .await?;
            Ok((status, response))
        })
    })
    .await
}
