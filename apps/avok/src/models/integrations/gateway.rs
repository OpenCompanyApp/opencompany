//! Workspace AI Gateway keys in the existing legacy hashed-key store.

use laravel::{
    db::Json,
    model::{Column, model},
    str::Uuid,
    time::Timestamp,
};
use serde_json::Value;

use crate::models::workspace_scope::{
    Direct, ScopedChanges, ScopedModel, WorkspaceOwned, WorkspaceScope,
};

/// The only secret-derived stored value is the one-way bearer hash.
#[model(table = "ai_gateway_api_keys")]
pub struct GatewayKey {
    pub id: Uuid,
    pub workspace_id: Uuid,
    pub name: String,
    pub key_hash: String,
    pub key_prefix: String,
    pub scopes: Option<Json<Value>>,
    pub created_by_user_id: Option<String>,
    pub expires_at: Option<Timestamp>,
    pub last_used_at: Option<Timestamp>,
    pub revoked_at: Option<Timestamp>,
    pub created_at: Option<Timestamp>,
    pub updated_at: Option<Timestamp>,
}

impl ScopedModel for GatewayKey {
    type Owner = Direct;
}

impl WorkspaceOwned for GatewayKey {
    const WORKSPACE: Column<Self, Uuid> = Self::workspace_id;
}

/// Prevalidated key material, with the bearer available only to the caller.
pub(crate) struct NewKey<'a> {
    pub actor: &'a str,
    pub name: &'a str,
    pub hash: String,
    pub prefix: &'a str,
    pub expires: Timestamp,
    pub scopes: Value,
}

/// Insert a workspace key in the caller's issuance transaction.
pub(crate) async fn add_key(
    scope: &WorkspaceScope,
    key: NewKey<'_>,
) -> laravel::Result<GatewayKey> {
    let now = Timestamp::now();
    WorkspaceScope::create::<GatewayKey>(
        scope,
        Uuid::new_v4(),
        (),
        ScopedChanges::default()
            .set(GatewayKey::name, key.name)?
            .set(GatewayKey::key_hash, key.hash)?
            .set(GatewayKey::key_prefix, key.prefix)?
            .set(GatewayKey::scopes, Json(key.scopes))?
            .set(GatewayKey::created_by_user_id, key.actor)?
            .set(GatewayKey::expires_at, key.expires)?
            .set(GatewayKey::created_at, now)?
            .set(GatewayKey::updated_at, now)?,
    )
    .await?
    .ok_or_else(|| laravel::Error::msg("Gateway key creation failed."))
}

/// Only the workspace capability can locate a key record after its hash
/// resolves to a tenant.
pub(crate) async fn load_key(
    scope: &WorkspaceScope,
    id: Uuid,
) -> laravel::Result<Option<GatewayKey>> {
    scope.find::<GatewayKey>(id).await
}

/// Return only keys from the active workspace, including revoked on request.
pub(crate) async fn list(
    scope: &WorkspaceScope,
    include_revoked: bool,
) -> laravel::Result<Vec<GatewayKey>> {
    let query = scope.query::<GatewayKey>();
    if include_revoked {
        query.get().await
    } else {
        query.filter(GatewayKey::revoked_at.is_null()).get().await
    }
}

/// Record a successful authentication with no change to revocation or expiry.
pub(crate) async fn touch(scope: &WorkspaceScope, id: Uuid) -> laravel::Result<()> {
    WorkspaceScope::update::<GatewayKey>(
        scope,
        id,
        ScopedChanges::default().set(GatewayKey::last_used_at, Timestamp::now())?,
    )
    .await?;
    Ok(())
}

/// Hold the key row lock until the revocation and its audit entries commit.
pub(crate) async fn revoke(scope: &WorkspaceScope, id: Uuid) -> laravel::Result<GatewayKey> {
    let row = scope
        .lock::<GatewayKey>(id)
        .await?
        .filter(|row| row.revoked_at.is_none())
        .ok_or_else(|| laravel::abort(404))?;
    let now = Timestamp::now();
    WorkspaceScope::update::<GatewayKey>(
        scope,
        id,
        ScopedChanges::default()
            .set(GatewayKey::revoked_at, now)?
            .set(GatewayKey::updated_at, now)?,
    )
    .await?;
    Ok(row)
}

/// Keep revocation, its audit evidence and exposure management serialized.
pub(crate) async fn mutate<T: Send>(
    scope: &WorkspaceScope,
    operation: impl AsyncFnOnce() -> laravel::Result<T> + Send,
) -> laravel::Result<T> {
    scope.serialize(operation).await
}
