//! Read persisted tool rules through the workspace-owned agent.

use laravel::model::{Column, model};
use opencompany_authz::facts::{Permission, PermissionRule};

use crate::models::workspace_scope::{OwnedThrough, ScopedModel, Through, WorkspaceScope};

use super::runs::RuntimeAgent;

#[model(table = "agent_permissions")]
struct ToolPermission {
    id: String,
    agent_id: String,
    scope_type: String,
    scope_key: String,
    permission: String,
    requires_approval: bool,
}

impl ScopedModel for ToolPermission {
    type Owner = Through<RuntimeAgent>;
}

impl OwnedThrough<RuntimeAgent> for ToolPermission {
    const PARENT_KEY: Column<Self, String> = Self::agent_id;
}

/// Read the exact rule for a registered tool. Treat unrecognized stored
/// permission values as denies so a legacy value cannot grant authority.
pub(crate) async fn tool_permission(
    scope: &WorkspaceScope,
    agent_id: &str,
    name: &str,
) -> laravel::Result<Option<PermissionRule>> {
    Ok(scope
        .query::<ToolPermission>()
        .filter(ToolPermission::agent_id.eq(agent_id))
        .filter(ToolPermission::scope_type.eq("tool"))
        .filter(ToolPermission::scope_key.eq(name))
        .first()
        .await?
        .map(|row| PermissionRule {
            permission: match row.permission.as_str() {
                "allow" => Permission::Allow,
                _ => Permission::Deny,
            },
            requires_approval: row.requires_approval,
        }))
}
