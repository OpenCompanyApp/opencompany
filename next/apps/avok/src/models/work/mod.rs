//! Repositories composing the runtime's Work records with tenant visibility.

use laravel::{db::Condition, str::Uuid, time::Timestamp};
use serde_json::Value;
use sha2::{Digest, Sha256};

use super::workspace_scope::{Direct, ScopedChanges, ScopedModel, WorkspaceOwned, WorkspaceScope};

pub(crate) mod approvals;

use laravel::model::{Column, model};

/// Replay receipts contain only the public response and a hash of the input.
#[model(table = "avok_work_replays")]
struct WorkReplay {
    id: String,
    workspace_id: Uuid,
    fingerprint: String,
    body: Value,
    expires_at: Timestamp,
}

impl ScopedModel for WorkReplay {
    type Owner = Direct;
}
impl WorkspaceOwned for WorkReplay {
    const WORKSPACE: Column<Self, Uuid> = Self::workspace_id;
}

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
/// resource authorization before reading a receipt.
pub(crate) async fn replay(
    scope: &WorkspaceScope,
    actor: &str,
    operation: &str,
    key: &str,
    payload: &Value,
    create: impl AsyncFnOnce() -> laravel::Result<Value>,
) -> laravel::Result<Value> {
    let identity = serde_json::to_vec(&(scope.id(), actor, operation, key))?;
    let id = hex::encode(Sha256::digest(identity));
    let fingerprint = hex::encode(Sha256::digest(serde_json::to_vec(payload)?));
    scope
        .serialize(async || {
            let now = Timestamp::now();
            if let Some(record) = scope.find::<WorkReplay>(id.clone()).await? {
                if record.expires_at > now {
                    return if record.fingerprint == fingerprint {
                        Ok(record.body)
                    } else {
                        Err(crate::domains::work::conflict(
                            "This idempotency key already has a different request.",
                        ))
                    };
                }
                WorkspaceScope::delete::<WorkReplay>(scope, id.clone()).await?;
            }
            let body = create().await?;
            let expires_at = Timestamp::from_second(now.as_second() + 86_400)?;
            WorkspaceScope::create::<WorkReplay>(
                scope,
                id,
                (),
                ScopedChanges::default()
                    .set(WorkReplay::fingerprint, fingerprint)?
                    .set(WorkReplay::body, body.clone())?
                    .set(WorkReplay::expires_at, expires_at)?,
            )
            .await?;
            Ok(body)
        })
        .await
}
pub(crate) mod activity;
pub(crate) mod tasks;

pub(crate) mod changes;
pub(crate) mod usage;
