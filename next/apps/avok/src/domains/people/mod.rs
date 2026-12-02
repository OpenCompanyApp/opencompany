//! Refresh the authenticated human's persisted heartbeat and volatile roster.

use crate::{
    domains::{
        chat::{invalid, not_found, publish_member_presence},
        events::Gateway,
    },
    http::auth::{AuthorizedWorkspace, Principal},
    models::people,
};

/// Publish every heartbeat after its write. Even unchanged status refreshes
/// the ephemeral roster after a gateway restart.
pub(crate) async fn heartbeat(
    gateway: &Gateway,
    workspace: &AuthorizedWorkspace,
    actor: &Principal,
    presence: &str,
) -> laravel::Result<()> {
    if !matches!(presence, "online" | "away" | "busy" | "offline") {
        return Err(invalid("presence", "Choose online, away, busy or offline."));
    }
    let changed = people::heartbeat(workspace.scope(), actor.id(), presence)
        .await?
        .ok_or_else(not_found)?;
    publish_member_presence(gateway, workspace, actor).await?;

    // A standard human account shares its badge across memberships. A
    // workspace-bound credential may only publish in its authorized tenant.
    if changed && actor.token_workspace().is_none() {
        for id in people::presence_workspaces(workspace.scope(), actor.id()).await? {
            if let Ok(other) = AuthorizedWorkspace::read(actor, id).await {
                publish_member_presence(gateway, &other, actor).await?;
            }
        }
    }
    Ok(())
}
