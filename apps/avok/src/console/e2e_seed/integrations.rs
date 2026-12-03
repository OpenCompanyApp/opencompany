//! Stable MCP settings fixture shared with PHP's IntegrationsSeeder.

use crate::{domains::integrations::mcp::Mcp, http::auth::AuthorizedWorkspace};

/// Add the remote definition and cached tool without sending network traffic.
pub(super) async fn seed(workspace: &AuthorizedWorkspace) -> laravel::Result<()> {
    laravel::resolve::<Mcp>()
        .await?
        .seed(workspace.scope())
        .await
}
