//! Project the People heartbeat into the workspace's volatile chat roster.

use opencompany_authz::facts::Context;
use opencompany_stream::{Id, PresenceMember};

use crate::{
    domains::events::{EventAudience, Gateway, PresenceChange},
    http::auth::{AuthorizedWorkspace, Principal},
    models::workspaces::participant,
};

use super::{ChatAccess, not_found};

/// Refresh the caller's presence projection after People commits its heartbeat.
/// The workspace and identity come from the request and the status comes from
/// the directory, so callers cannot publish another member or supply a display
/// name. The gateway orders the roster update and broadcasts it to current
/// workspace members. Presence has no durable event cursor.
pub async fn publish_member_presence(
    gateway: &Gateway,
    workspace: &AuthorizedWorkspace,
    principal: &Principal,
) -> laravel::Result<()> {
    principal.require_workspace(workspace.scope().id())?;
    principal.require_scope("workspace.read")?;
    let access = ChatAccess::human(workspace, principal.id());
    access.authorize("workspace.read", None, Context::None)?;
    let person = participant(access.scope(), access.actor_id())
        .await?
        .ok_or_else(not_found)?;
    let user_id = realtime_id(&person.id)?;
    let change = if person.presence == "offline" {
        PresenceChange::Remove { user_id }
    } else {
        PresenceChange::Upsert {
            member: PresenceMember {
                user_id,
                name: person.name,
                presence: realtime_id(&person.presence)?,
            },
            audience: EventAudience::Workspace,
        }
    };
    gateway
        .presence(access.scope(), change)
        .map_err(|_| laravel::Error::msg("Could not publish the member presence update."))
}

/// Adapt a persisted directory identifier to the realtime wire format.
fn realtime_id(value: &str) -> laravel::Result<Id> {
    value
        .parse()
        .map_err(|_| laravel::Error::msg("Invalid realtime presence identifier."))
}
