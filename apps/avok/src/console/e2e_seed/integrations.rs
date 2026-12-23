//! Provider and MCP settings fixtures for the browser suite.

use crate::{
    domains::integrations::{encrypt, mcp::Mcp},
    http::auth::AuthorizedWorkspace,
    models::integrations::settings,
};

/// Add an AI provider that needs no key, so tests can create agents, and a
/// remote server with its cached tool. Neither step sends network traffic.
pub(super) async fn seed(workspace: &AuthorizedWorkspace) -> laravel::Result<()> {
    let scope = workspace.scope();
    if settings::provider_settings(scope, "ollama")
        .await?
        .is_none()
    {
        let empty = encrypt(&serde_json::json!({}))?;
        settings::add_account(scope, "ollama", "", empty, true, true).await?;
    }
    laravel::resolve::<Mcp>().await?.seed(scope).await
}
