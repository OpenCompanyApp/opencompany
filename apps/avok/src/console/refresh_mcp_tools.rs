//! Keep the discovered MCP tools current.

use laravel::console::{Console, command};

/// Dispatch stale MCP discoveries and purge expired OAuth grants each hour.
#[command("mcp:refresh-tools")]
async fn refresh_mcp_tools(console: &mut Console) -> u8 {
    if crate::domains::integrations::mcp::runtime::queue_refresh()
        .await
        .is_err()
    {
        console.error("MCP tool refresh jobs could not be dispatched.");
        return 1;
    }
    0
}
