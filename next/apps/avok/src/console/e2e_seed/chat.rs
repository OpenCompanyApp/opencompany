//! Coordinate Messenger fixtures for the backend-neutral browser suite.

use crate::models::{agents, chat, global_tables, workspace_scope::WorkspaceScope};

/// Fill the fixed Messenger dataset in the authorized testing workspace.
/// The peer account is installation-wide, so its membership is seeded before
/// the chat repository starts the workspace transaction.
pub(super) async fn seed(scope: &WorkspaceScope, owner: &str) -> laravel::Result<()> {
    let peer = global_tables::seed_chat_peer(scope).await?;
    let agent = agents::fixture_agent(scope, "Test Agent")
        .await?
        .ok_or_else(|| laravel::Error::msg("Chat fixtures require the base fixture agent."))?;
    chat::seed_browser_history(scope, owner, &peer, &agent.id).await
}
