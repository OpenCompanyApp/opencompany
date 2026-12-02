//! Workspace-scoped joins between an MCP server, its connection vault and pending grants.

use laravel::{
    model::{Column, model},
    str::Uuid,
    time::Timestamp,
};

use crate::models::workspace_scope::{
    Direct, ScopedChanges, ScopedModel, WorkspaceOwned, WorkspaceScope,
};

/// A shared connections record owns vault entries for exactly one server.
#[model(table = "connections")]
pub struct McpConnection {
    pub id: Uuid,
    pub workspace_id: Uuid,
    pub mcp_server_id: Option<String>,
    pub kind: String,
    pub name: String,
    pub ownership: String,
    pub created_by_id: Option<String>,
    pub created_at: Option<Timestamp>,
    pub updated_at: Option<Timestamp>,
}

impl ScopedModel for McpConnection {
    type Owner = Direct;
}
impl WorkspaceOwned for McpConnection {
    const WORKSPACE: Column<Self, Uuid> = Self::workspace_id;
}

/// One encrypted OAuth credential in the existing connection vault.
#[model(table = "vault_secrets")]
pub struct VaultSecret {
    pub id: Uuid,
    pub workspace_id: Uuid,
    pub connection_id: Uuid,
    pub name: String,
    pub ciphertext: String,
    pub version: i32,
    pub created_at: Option<Timestamp>,
    pub updated_at: Option<Timestamp>,
}

impl ScopedModel for VaultSecret {
    type Owner = Direct;
}
impl WorkspaceOwned for VaultSecret {
    const WORKSPACE: Column<Self, Uuid> = Self::workspace_id;
}

/// A pending exchange has opaque digests outside its encrypted OAuth payload.
#[model(table = "mcp_oauth_attempts")]
pub struct PendingGrant {
    pub id: String,
    pub workspace_id: Uuid,
    pub connection_id: Uuid,
    pub actor_id: String,
    pub session_digest: String,
    pub ciphertext: String,
    pub expires_at: Timestamp,
}

impl ScopedModel for PendingGrant {
    type Owner = Direct;
}
impl WorkspaceOwned for PendingGrant {
    const WORKSPACE: Column<Self, Uuid> = Self::workspace_id;
}

/// A pending grant before the workspace repository supplies its owner.
pub(crate) struct NewPendingGrant {
    pub id: String,
    pub connection_id: Uuid,
    pub actor_id: String,
    pub session_digest: String,
    pub ciphertext: String,
    pub expires_at: Timestamp,
}

const TOKEN: &str = "mcp_oauth_token";

/// Resolve the owning connection for an OAuth server in this workspace.
pub(crate) async fn connection(
    scope: &WorkspaceScope,
    server: &str,
) -> laravel::Result<Option<McpConnection>> {
    scope
        .query::<McpConnection>()
        .filter(McpConnection::mcp_server_id.eq(Some(server.to_owned())))
        .first()
        .await
}

/// Attach a connection once under the short workspace transaction. The database
/// foreign key also binds both rows to the same workspace.
pub(crate) async fn attach(
    scope: &WorkspaceScope,
    server: &str,
    name: &str,
    actor: &str,
) -> laravel::Result<Uuid> {
    if let Some(existing) = connection(scope, server).await? {
        return Ok(existing.id);
    }
    let id = Uuid::new_v4();
    let now = Timestamp::now();
    WorkspaceScope::create::<McpConnection>(
        scope,
        id,
        (),
        ScopedChanges::default()
            .set(McpConnection::mcp_server_id, Some(server.to_owned()))?
            .set(McpConnection::kind, "mcp")?
            .set(McpConnection::name, name)?
            .set(McpConnection::ownership, "shared")?
            .set(McpConnection::created_by_id, Some(actor.to_owned()))?
            .set(McpConnection::created_at, now)?
            .set(McpConnection::updated_at, now)?,
    )
    .await?;
    Ok(id)
}

/// Remove the old trust target and its credentials and attempts atomically.
pub(crate) async fn detach(scope: &WorkspaceScope, server: &str) -> laravel::Result<()> {
    if let Some(link) = connection(scope, server).await? {
        WorkspaceScope::delete::<McpConnection>(scope, link.id).await?;
    }
    Ok(())
}

/// Read the fixed OAuth secret slot for this authorized connection.
pub(crate) async fn token(
    scope: &WorkspaceScope,
    connection: Uuid,
) -> laravel::Result<Option<VaultSecret>> {
    scope
        .query::<VaultSecret>()
        .filter(VaultSecret::connection_id.eq(connection))
        .filter(VaultSecret::name.eq(TOKEN))
        .first()
        .await
}

/// Write encrypted data into the fixed slot while the workspace lock is held.
pub(crate) async fn store_token(
    scope: &WorkspaceScope,
    connection: Uuid,
    ciphertext: String,
) -> laravel::Result<()> {
    let now = Timestamp::now();
    let changes = ScopedChanges::default()
        .set(VaultSecret::ciphertext, ciphertext)?
        .set(VaultSecret::updated_at, now)?;
    if let Some(secret) = token(scope, connection).await? {
        WorkspaceScope::update::<VaultSecret>(
            scope,
            secret.id,
            changes.set(VaultSecret::version, secret.version.saturating_add(1))?,
        )
        .await?;
    } else {
        WorkspaceScope::create::<VaultSecret>(
            scope,
            Uuid::new_v4(),
            (),
            changes
                .set(VaultSecret::connection_id, connection)?
                .set(VaultSecret::name, TOKEN)?
                .set(VaultSecret::created_at, now)?,
        )
        .await?;
    }
    Ok(())
}

/// Forget the credential without removing the connection itself.
pub(crate) async fn forget_token(scope: &WorkspaceScope, connection: Uuid) -> laravel::Result<()> {
    if let Some(secret) = token(scope, connection).await? {
        WorkspaceScope::delete::<VaultSecret>(scope, secret.id).await?;
    }
    Ok(())
}

/// Store one encrypted PKCE exchange bound to an exact actor and session.
pub(crate) async fn store_pending(
    scope: &WorkspaceScope,
    pending: NewPendingGrant,
) -> laravel::Result<()> {
    WorkspaceScope::create::<PendingGrant>(
        scope,
        pending.id,
        (),
        ScopedChanges::default()
            .set(PendingGrant::connection_id, pending.connection_id)?
            .set(PendingGrant::actor_id, pending.actor_id)?
            .set(PendingGrant::session_digest, pending.session_digest)?
            .set(PendingGrant::ciphertext, pending.ciphertext)?
            .set(PendingGrant::expires_at, pending.expires_at)?,
    )
    .await?;
    Ok(())
}

/// Recheck ownership, session and the expiry immediately before decryption.
pub(crate) async fn pending(
    scope: &WorkspaceScope,
    id: &str,
    connection: Uuid,
    actor: &str,
    session: &str,
) -> laravel::Result<Option<PendingGrant>> {
    Ok(scope
        .find::<PendingGrant>(id.to_owned())
        .await?
        .filter(|row| {
            row.connection_id == connection
                && row.actor_id == actor
                && row.session_digest == session
                && row.expires_at > Timestamp::now()
        }))
}

/// Consume only the attempt this session and connection owns.
pub(crate) async fn forget_pending(
    scope: &WorkspaceScope,
    id: &str,
    connection: Uuid,
    actor: &str,
    session: &str,
) -> laravel::Result<()> {
    if pending(scope, id, connection, actor, session)
        .await?
        .is_some()
    {
        WorkspaceScope::delete::<PendingGrant>(scope, id.to_owned()).await?;
    }
    Ok(())
}

/// Remove expired ciphertexts after the scheduler scopes each workspace.
pub(crate) async fn purge_expired(scope: &WorkspaceScope) -> laravel::Result<()> {
    let rows = scope
        .query::<PendingGrant>()
        .filter(PendingGrant::expires_at.le(Timestamp::now()))
        .get()
        .await?;
    for row in rows {
        WorkspaceScope::delete::<PendingGrant>(scope, row.id).await?;
    }
    Ok(())
}
