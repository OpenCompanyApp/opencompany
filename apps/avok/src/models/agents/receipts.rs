//! Durable response snapshots for retryable agent provisioning.

use laravel::{
    model::{Column, model},
    str::Uuid,
    time::{Span, Timestamp},
};
use serde_json::Value;

use super::super::workspace_scope::{
    Direct, ScopedChanges, ScopedModel, WorkspaceOwned, WorkspaceScope,
};

#[model(table = "agent_creation_receipts")]
pub(crate) struct CreationReceipt {
    id: Uuid,
    workspace_id: Uuid,
    actor_id: String,
    replay_key: String,
    pub fingerprint: String,
    pub response: Value,
    expires_at: Timestamp,
}

impl ScopedModel for CreationReceipt {
    type Owner = Direct;
}
impl WorkspaceOwned for CreationReceipt {
    const WORKSPACE: Column<Self, Uuid> = Self::workspace_id;
}

/// Retrieve a still-valid receipt. Remove expired receipts for this actor so
/// stale keys can be used again and active writers keep storage bounded.
pub(crate) async fn receipt(
    scope: &WorkspaceScope,
    actor: &str,
    key: &str,
) -> laravel::Result<Option<CreationReceipt>> {
    let receipts = scope
        .query::<CreationReceipt>()
        .filter(CreationReceipt::actor_id.eq(actor));
    for stale in scope
        .query::<CreationReceipt>()
        .filter(CreationReceipt::actor_id.eq(actor))
        .filter(CreationReceipt::expires_at.le(Timestamp::now()))
        .get()
        .await?
    {
        WorkspaceScope::delete::<CreationReceipt>(scope, stale.id).await?;
    }
    receipts
        .filter(CreationReceipt::replay_key.eq(key))
        .first()
        .await
}

/// Save the exact response in the same transaction as agent, identity and DM.
pub(crate) async fn save(
    scope: &WorkspaceScope,
    actor: &str,
    key: &str,
    fingerprint: &str,
    response: Value,
) -> laravel::Result<()> {
    let expires = Timestamp::now().checked_add(Span::new().hours(24))?;
    WorkspaceScope::create::<CreationReceipt>(
        scope,
        Uuid::new_v4(),
        (),
        ScopedChanges::default()
            .set(CreationReceipt::actor_id, actor)?
            .set(CreationReceipt::replay_key, key)?
            .set(CreationReceipt::fingerprint, fingerprint)?
            .set(CreationReceipt::response, response)?
            .set(CreationReceipt::expires_at, expires)?,
    )
    .await?
    .ok_or_else(|| laravel::Error::msg("Agent receipt insert returned no row."))?;
    Ok(())
}
