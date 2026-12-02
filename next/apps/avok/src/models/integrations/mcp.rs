//! Workspace MCP settings in the legacy table, including their cached tools.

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

/// The endpoint and authentication options contain Laravel ciphertext.
#[model(table = "mcp_servers")]
pub struct McpServer {
    pub id: String,
    pub workspace_id: Uuid,
    pub name: String,
    pub slug: String,
    pub url: String,
    pub auth_type: String,
    pub auth_config: Option<String>,
    pub headers: Option<Json<Value>>,
    pub enabled: bool,
    pub icon: String,
    pub description: Option<String>,
    pub timeout: i32,
    pub discovered_tools: Option<Json<Value>>,
    pub server_info: Option<Json<Value>>,
    pub tools_discovered_at: Option<Timestamp>,
    pub tool_pins: Json<Value>,
    pub trust_revision: Uuid,
    pub oauth_configured: bool,
    pub created_at: Option<Timestamp>,
    pub updated_at: Option<Timestamp>,
}

impl ScopedModel for McpServer {
    type Owner = Direct;
}

impl WorkspaceOwned for McpServer {
    const WORKSPACE: Column<Self, Uuid> = Self::workspace_id;
}

/// The editable definition, pre-encrypted before it enters the repository.
pub(crate) struct Definition {
    pub name: String,
    pub url: String,
    pub auth_type: String,
    pub auth_config: Option<String>,
    pub headers: Value,
    pub enabled: bool,
    pub icon: String,
    pub description: Option<String>,
    pub timeout: i32,
}

/// Read all visible definitions within the active workspace.
pub(crate) async fn list(scope: &WorkspaceScope) -> laravel::Result<Vec<McpServer>> {
    scope.query::<McpServer>().get().await
}

/// Read enabled definitions only from the active workspace.
pub(crate) async fn enabled_servers(scope: &WorkspaceScope) -> laravel::Result<Vec<McpServer>> {
    scope
        .query::<McpServer>()
        .filter(McpServer::enabled.eq(true))
        .get()
        .await
}

/// Return only a server from this workspace, with the same error for unknown IDs.
pub(crate) async fn load_server(scope: &WorkspaceScope, id: &str) -> laravel::Result<McpServer> {
    if Uuid::parse_str(id).is_err() {
        return Err(laravel::abort(404));
    }
    scope
        .find::<McpServer>(id.to_owned())
        .await?
        .ok_or_else(|| laravel::abort(404))
}

/// Serialize edits and slug allocation with the workspace write.
pub(crate) async fn mutate<T: Send>(
    scope: &WorkspaceScope,
    operation: impl AsyncFnOnce() -> laravel::Result<T> + Send,
) -> laravel::Result<T> {
    scope.serialize(operation).await
}

/// Assign a stable unique slug within the scoped insert transaction.
pub(crate) async fn add_server(
    scope: &WorkspaceScope,
    base_slug: &str,
    definition: Definition,
) -> laravel::Result<McpServer> {
    let slugs: std::collections::BTreeSet<_> =
        list(scope).await?.into_iter().map(|row| row.slug).collect();
    let mut slug = base_slug.to_owned();
    for suffix in 1..=slugs.len() {
        if !slugs.contains(&slug) {
            break;
        }
        slug = format!("{base_slug}_{suffix}");
    }
    WorkspaceScope::create::<McpServer>(
        scope,
        Uuid::new_v4().to_string(),
        (),
        changes(definition)?
            .set(McpServer::slug, slug)?
            .set(McpServer::created_at, Timestamp::now())?,
    )
    .await?
    .ok_or_else(|| laravel::Error::msg("MCP server creation failed."))
}

/// Replace only editable settings on the already resolved server.
pub(crate) async fn replace(
    scope: &WorkspaceScope,
    id: &str,
    definition: Definition,
) -> laravel::Result<McpServer> {
    WorkspaceScope::update::<McpServer>(scope, id.to_owned(), changes(definition)?).await?;
    load_server(scope, id).await
}

/// Replace the discovery cache in the active MCP definition.
pub(crate) async fn store_tools(
    scope: &WorkspaceScope,
    id: &str,
    tools: Value,
    server_info: Value,
    enable: bool,
) -> laravel::Result<McpServer> {
    let now = Timestamp::now();
    let changes = ScopedChanges::default()
        .set(McpServer::discovered_tools, Json(tools))?
        .set(McpServer::server_info, Json(server_info))?
        .set(McpServer::tools_discovered_at, now)?
        .set(McpServer::updated_at, now)?;
    let changes = if enable {
        changes.set(McpServer::enabled, true)?
    } else {
        changes
    };
    WorkspaceScope::update::<McpServer>(scope, id.to_owned(), changes).await?;
    load_server(scope, id).await
}

/// Remove a local definition from the active workspace.
pub(crate) async fn remove(scope: &WorkspaceScope, id: &str) -> laravel::Result<()> {
    WorkspaceScope::delete::<McpServer>(scope, id.to_owned()).await?;
    Ok(())
}

/// Save exact approved hashes under the authorized server.
pub(crate) async fn save_pins(
    scope: &WorkspaceScope,
    id: &str,
    pins: Value,
) -> laravel::Result<McpServer> {
    WorkspaceScope::update::<McpServer>(
        scope,
        id.to_owned(),
        ScopedChanges::default().set(McpServer::tool_pins, Json(pins))?,
    )
    .await?;
    load_server(scope, id).await
}

/// Invalidate discovered tools and pins when the trust target changes.
pub(crate) async fn reset_trust(scope: &WorkspaceScope, id: &str) -> laravel::Result<()> {
    WorkspaceScope::update::<McpServer>(
        scope,
        id.to_owned(),
        ScopedChanges::default()
            .set(McpServer::tool_pins, Json(serde_json::json!({})))?
            .set(McpServer::trust_revision, Uuid::new_v4())?
            .set(McpServer::discovered_tools, None::<Json<Value>>)?
            .set(McpServer::server_info, None::<Json<Value>>)?
            .set(McpServer::tools_discovered_at, None::<Timestamp>)?
            .set(McpServer::oauth_configured, false)?,
    )
    .await?;
    Ok(())
}

/// Record only whether the vault holds an authorized credential, never its value.
pub(crate) async fn mark_oauth(
    scope: &WorkspaceScope,
    id: &str,
    configured: bool,
) -> laravel::Result<()> {
    WorkspaceScope::update::<McpServer>(
        scope,
        id.to_owned(),
        ScopedChanges::default().set(McpServer::oauth_configured, configured)?,
    )
    .await?;
    Ok(())
}

fn changes(definition: Definition) -> laravel::Result<ScopedChanges<McpServer>> {
    ScopedChanges::default()
        .set(McpServer::name, definition.name)?
        .set(McpServer::url, definition.url)?
        .set(McpServer::auth_type, definition.auth_type)?
        .set(McpServer::auth_config, definition.auth_config)?
        .set(McpServer::headers, Json(definition.headers))?
        .set(McpServer::enabled, definition.enabled)?
        .set(McpServer::icon, definition.icon)?
        .set(McpServer::description, definition.description)?
        .set(McpServer::timeout, definition.timeout)?
        .set(McpServer::updated_at, Timestamp::now())
}
