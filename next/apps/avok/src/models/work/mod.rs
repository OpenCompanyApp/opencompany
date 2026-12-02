//! Repositories composing the runtime's Work records with tenant visibility.

use futures_util::future::BoxFuture;

use laravel::{db::Condition, model::Column, time::ToSpan};
use serde_json::Value;
use sha2::{Digest, Sha256};

use super::{api_replays, workspace_scope::WorkspaceScope};

pub(crate) mod activity;
pub(crate) mod approvals;
pub(crate) mod tasks;
pub(crate) mod usage;

/// Filter records by the results of the conversation authorization check.
fn visible<M>(channel: Column<M, Option<String>>, readable: &[String]) -> Condition {
    if readable.is_empty() {
        channel.is_null()
    } else {
        channel.is_null() | channel.is_in(readable.to_vec())
    }
}

/// Claim and commit a retryable mutation under the workspace's transaction
/// lock. The callback may only perform database work. The caller must renew
/// resource authorization before reading a receipt. Construct the boxed
/// operation only on a cache miss so transaction futures capture a small factory.
pub(crate) async fn replay<'a>(
    scope: &WorkspaceScope,
    actor: &str,
    operation: &str,
    key: &str,
    payload: &Value,
    status: u16,
    create: impl FnOnce() -> BoxFuture<'a, laravel::Result<Value>> + Send,
) -> laravel::Result<Value> {
    Ok(replay_response(scope, actor, operation, key, payload, || {
        let created = create();
        Box::pin(async move { Ok((status, created.await?)) })
    })
    .await?
    .1)
}

/// Replay a command whose successful outcome has more than one HTTP status.
pub(crate) async fn replay_response<'a>(
    scope: &WorkspaceScope,
    actor: &str,
    operation: &str,
    key: &str,
    payload: &Value,
    create: impl FnOnce() -> BoxFuture<'a, laravel::Result<(u16, Value)>> + Send,
) -> laravel::Result<(u16, Value)> {
    let identity = serde_json::to_vec(&(scope.id(), actor, operation, key))?;
    let id = hex::encode(Sha256::digest(identity));
    let mut payload = payload.clone();
    payload.sort_all_objects();
    let fingerprint = hex::encode(Sha256::digest(serde_json::to_vec(&payload)?));
    WorkspaceScope::transaction(|| {
        Box::pin(async {
            if !scope.claim_replay(&id).await? {
                return Err(crate::domains::work::conflict(
                    "A request with this idempotency key is in progress.",
                ));
            }
            let now = crate::domains::tables_lists::now();
            if let Some(record) = api_replays::receipt(scope, &id, now).await? {
                return if record.payload_hash == fingerprint {
                    Ok((u16::try_from(record.status)?, record.body))
                } else {
                    Err(crate::domains::work::conflict(
                        "This idempotency key already has a different request.",
                    ))
                };
            }
            let (status, body) = scope.serialize(async || create().await).await?;
            api_replays::store(
                scope,
                id,
                fingerprint,
                status,
                body.clone(),
                now.checked_add(24.hours())?,
            )
            .await?;
            Ok((status, body))
        })
    })
    .await
}
