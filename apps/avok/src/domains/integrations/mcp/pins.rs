//! Workspace admin approval of exact hashes from the last successful listing.

use mcp_client::{PinnedSet, ToolDefinition};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::{
    domains::events::{Actor, ActorType, EventAudience, EventEnvelope, EventLog},
    models::{
        integrations::mcp::{self, McpServer},
        workspace_scope::WorkspaceScope,
    },
};

use super::{invalid, resource};

/// A full replacement also allows withdrawing approvals with an empty set.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct PinRequest {
    tools: PinnedSet,
}

/// Computed hashes validate the contents of stored listings. Pre-port entries
/// without a tool schema can still be displayed by settings, but cannot run.
pub(super) fn listed(row: &McpServer) -> Vec<ToolDefinition> {
    row.discovered_tools
        .as_ref()
        .and_then(|tools| tools.0.as_array())
        .into_iter()
        .flatten()
        .filter_map(|tool| serde_json::from_value(tool.clone()).ok())
        .collect()
}

/// All pre-port servers begin with an empty set. Invalid storage fails closed.
pub(super) fn pinned(row: &McpServer) -> laravel::Result<PinnedSet> {
    serde_json::from_value(row.tool_pins.0.clone())
        .map_err(|_| laravel::Error::msg("MCP tool approvals could not be decoded."))
}

/// Accept only reviewed hashes that still match the active scoped discovery.
/// Approval and its audit entry commit together.
pub(crate) async fn save_approvals(
    scope: &WorkspaceScope,
    id: &str,
    actor: &str,
    events: &EventLog,
    request: PinRequest,
) -> laravel::Result<Value> {
    if request.tools.len() > 1000 {
        return Err(invalid("tools", "Approve at most 1000 MCP tools."));
    }
    mcp::mutate(scope, async move || {
        let row = mcp::load_server(scope, id).await?;
        let tools = listed(&row);
        for (name, hash) in request.tools.iter() {
            if !tools
                .iter()
                .any(|tool| tool.name() == name && tool.hash() == hash)
            {
                return Err(laravel::abort(409));
            }
        }
        if pinned(&row)? == request.tools {
            return resource(&row);
        }
        let approved = serde_json::to_value(&request.tools)?;
        let row = mcp::save_pins(scope, id, approved.clone()).await?;
        let mut event = EventEnvelope::new(
            "mcp.tool_approvals_changed".parse()?,
            "integrations".parse()?,
            Actor {
                kind: ActorType::Human,
                id: Some(actor.parse()?),
            },
            EventAudience::Internal,
        );
        event.source_ref = Some(id.parse()?);
        event.payload = Some(json!({"server_id": id, "approved_hashes": approved}));
        events.append_current(scope, event).await?;
        resource(&row)
    })
    .await
}
