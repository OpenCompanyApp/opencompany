//! Workspace-owned receipts for retryable API v1 mutations.

use laravel::{
    Result,
    model::{Column, model},
    str::Uuid,
    time::civil::DateTime,
};
use serde_json::Value;

use super::workspace_scope::{Direct, ScopedChanges, ScopedModel, WorkspaceOwned, WorkspaceScope};

/// The response to a committed intent. IDs are hashes of scoped request keys.
#[model(table = "api_request_replays")]
pub struct RequestReceipt {
    pub id: String,
    pub workspace_id: Uuid,
    pub payload_hash: String,
    pub status: i32,
    pub body: Value,
    pub expires_at: DateTime,
}

impl ScopedModel for RequestReceipt {
    type Owner = Direct;
}

impl WorkspaceOwned for RequestReceipt {
    const WORKSPACE: Column<Self, Uuid> = Self::workspace_id;
}

/// Fetch one receipt under the caller's claim. Expired keys can be reused.
pub(crate) async fn receipt(
    scope: &WorkspaceScope,
    key: &str,
    now: DateTime,
) -> Result<Option<RequestReceipt>> {
    let found = scope.find::<RequestReceipt>(key.to_owned()).await?;
    if found
        .as_ref()
        .is_some_and(|receipt| receipt.expires_at <= now)
    {
        WorkspaceScope::delete::<RequestReceipt>(scope, key.to_owned()).await?;
        return Ok(None);
    }
    Ok(found)
}

/// Save the exact result in the same commit as the command.
pub(crate) async fn store(
    scope: &WorkspaceScope,
    key: String,
    payload_hash: String,
    status: u16,
    body: Value,
    expires: DateTime,
) -> Result<()> {
    WorkspaceScope::create(
        scope,
        key,
        (),
        ScopedChanges::default()
            .set(RequestReceipt::payload_hash, payload_hash)?
            .set(RequestReceipt::status, i32::from(status))?
            .set(RequestReceipt::body, body)?
            .set(RequestReceipt::expires_at, expires)?,
    )
    .await?;
    Ok(())
}

/// Retire committed receipts once their replay window elapses.
pub(crate) async fn prune_expired() -> Result<()> {
    super::global_tables::prune_api_replays(laravel::time::Timestamp::now()).await
}
