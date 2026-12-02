//! Stable MCP settings fixture shared with PHP's IntegrationsSeeder.

use crate::{domains::integrations::mcp::Mcp, http::auth::AuthorizedWorkspace};

/// Add the remote definition and cached tool without sending network traffic.
pub(super) async fn seed(workspace: &AuthorizedWorkspace) -> laravel::Result<()> {
    Mcp::from_env(&laravel::config::Env::from_process())
        .map_err(|_| laravel::Error::msg("MCP network configuration is invalid."))?
        .seed(workspace.scope())
        .await
}
