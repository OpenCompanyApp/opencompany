//! Workspace-owned Codex device attempts and the installation token row shape.

use laravel::{
    model::{Column, model},
    str::Uuid,
    time::Timestamp,
};

use crate::models::workspace_scope::{
    Direct, ScopedChanges, ScopedModel, WorkspaceOwned, WorkspaceScope,
};

/// The global store's token row. Only the OAuth service decrypts its ciphertexts.
#[derive(laravel::db::FromRow)]
pub(crate) struct CodexToken {
    pub id: i64,
    pub access_token: String,
    pub refresh_token: String,
    pub expires_at: Timestamp,
    pub account_id: Option<String>,
    pub email: Option<String>,
    pub token_data: Option<String>,
    pub updated_at: Option<Timestamp>,
}

/// A provider challenge that only its initiating operator can use.
#[model(table = "codex_device_attempts")]
pub struct DeviceAttempt {
    pub id: Uuid,
    pub workspace_id: Uuid,
    pub issuer_id: String,
    pub challenge: String,
    pub expires_at: Timestamp,
    pub next_poll_at: Timestamp,
}

impl ScopedModel for DeviceAttempt {
    type Owner = Direct;
}

impl WorkspaceOwned for DeviceAttempt {
    const WORKSPACE: Column<Self, Uuid> = Self::workspace_id;
}

/// Persist a receipt-bound challenge using the owning workspace capability.
pub(crate) async fn start_attempt(
    scope: &WorkspaceScope,
    id: Uuid,
    issuer: &str,
    challenge: String,
    expires_at: Timestamp,
) -> laravel::Result<()> {
    WorkspaceScope::create::<DeviceAttempt>(
        scope,
        id,
        (),
        ScopedChanges::default()
            .set(DeviceAttempt::issuer_id, issuer)?
            .set(DeviceAttempt::challenge, challenge)?
            .set(DeviceAttempt::expires_at, expires_at)?
            .set(DeviceAttempt::next_poll_at, Timestamp::now())?,
    )
    .await?;
    Ok(())
}

/// Lock and resolve an active attempt under the owner and issuer checks.
pub(crate) async fn active(
    scope: &WorkspaceScope,
    id: Uuid,
    issuer: &str,
) -> laravel::Result<DeviceAttempt> {
    scope
        .lock::<DeviceAttempt>(id)
        .await?
        .filter(|row| row.issuer_id == issuer && row.expires_at > Timestamp::now())
        .ok_or_else(|| laravel::abort(404))
}

/// Save the earliest time for the next provider poll.
pub(crate) async fn defer(
    scope: &WorkspaceScope,
    id: Uuid,
    next: Timestamp,
) -> laravel::Result<()> {
    WorkspaceScope::update::<DeviceAttempt>(
        scope,
        id,
        ScopedChanges::default().set(DeviceAttempt::next_poll_at, next)?,
    )
    .await?;
    Ok(())
}

/// Consume the attempt once the installation token is written.
pub(crate) async fn remove(scope: &WorkspaceScope, id: Uuid) -> laravel::Result<()> {
    WorkspaceScope::delete::<DeviceAttempt>(scope, id).await?;
    Ok(())
}
