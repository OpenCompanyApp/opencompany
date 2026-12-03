//! Persist runtime agent rules through their workspace-owned parent.

use laravel::{
    model::{Column, model},
    str::Uuid,
    time::Timestamp,
};
use opencompany_authz::facts::{Permission, PermissionRule};

use super::{
    super::workspace_scope::{OwnedThrough, ScopedChanges, ScopedModel, Through, WorkspaceScope},
    Agent,
};

/// A sparse rule. Integration replacement writes explicit allows and denies
/// for every registered integration app.
#[model(table = "agent_permissions")]
pub(crate) struct AgentGrant {
    id: String,
    agent_id: String,
    pub scope_type: String,
    pub scope_key: String,
    pub permission: String,
    pub requires_approval: bool,
    created_at: Option<Timestamp>,
    updated_at: Option<Timestamp>,
}

impl ScopedModel for AgentGrant {
    type Owner = Through<Agent>;
}
impl OwnedThrough<Agent> for AgentGrant {
    const PARENT_KEY: Column<Self, String> = Self::agent_id;
}

/// Validated input for one replacement entry.
pub(crate) struct GrantInput {
    pub key: String,
    pub allow: bool,
    pub requires_approval: bool,
}

impl AgentGrant {
    /// Unknown legacy permission values never create a new allow.
    pub fn rule(&self) -> PermissionRule {
        PermissionRule {
            permission: if self.permission == "allow" {
                Permission::Allow
            } else {
                Permission::Deny
            },
            requires_approval: self.requires_approval,
        }
    }
}

/// List the agent's grants in stable order for the ledger and settings view.
pub(crate) async fn grants(
    scope: &WorkspaceScope,
    agent_id: &str,
) -> laravel::Result<Vec<AgentGrant>> {
    scope
        .query::<AgentGrant>()
        .filter(AgentGrant::agent_id.eq(agent_id))
        .order_by(AgentGrant::scope_type.asc())
        .order_by(AgentGrant::scope_key.asc())
        .get()
        .await
}

/// Read the exact rule for a registered tool.
pub(crate) async fn tool_permission(
    scope: &WorkspaceScope,
    agent_id: &str,
    name: &str,
) -> laravel::Result<Option<PermissionRule>> {
    Ok(scope
        .query::<AgentGrant>()
        .filter(AgentGrant::agent_id.eq(agent_id))
        .filter(AgentGrant::scope_type.eq("tool"))
        .filter(AgentGrant::scope_key.eq(name))
        .first()
        .await?
        .map(|row| row.rule()))
}

/// Replace one scope under the locked agent and return both audit snapshots.
pub(crate) async fn replace(
    scope: &WorkspaceScope,
    agent: &Agent,
    kind: &str,
    values: Vec<GrantInput>,
) -> laravel::Result<(Vec<String>, Vec<String>)> {
    let mut before = Vec::new();
    for row in grants(scope, &agent.id)
        .await?
        .into_iter()
        .filter(|row| row.scope_type == kind)
    {
        before.push(snapshot(
            &row.scope_key,
            &row.permission,
            row.requires_approval,
        ));
        WorkspaceScope::delete::<AgentGrant>(scope, row.id).await?;
    }
    let now = Timestamp::now();
    let mut after = Vec::new();
    for value in values {
        let permission = if value.allow { "allow" } else { "deny" };
        after.push(snapshot(&value.key, permission, value.requires_approval));
        WorkspaceScope::create::<AgentGrant>(
            scope,
            Uuid::new_v4().to_string(),
            agent.id.clone(),
            ScopedChanges::default()
                .set(AgentGrant::scope_type, kind)?
                .set(AgentGrant::scope_key, value.key)?
                .set(AgentGrant::permission, permission)?
                .set(AgentGrant::requires_approval, value.requires_approval)?
                .set(AgentGrant::created_at, now)?
                .set(AgentGrant::updated_at, now)?,
        )
        .await?
        .ok_or_else(|| laravel::abort(404))?;
    }
    before.sort_unstable();
    after.sort_unstable();
    Ok((before, after))
}

fn snapshot(key: &str, permission: &str, approval: bool) -> String {
    let suffix = if approval { ":approval" } else { "" };
    format!("{key}:{permission}{suffix}")
}

/// Remove integration and tool rules whose MCP definition is being removed.
/// Tool and integration keys come from the already workspace-scoped record.
pub(crate) async fn remove_mcp_rules(
    scope: &WorkspaceScope,
    integration: &str,
    tools: &[String],
) -> laravel::Result<()> {
    let rules = scope
        .query::<AgentGrant>()
        .filter(
            (AgentGrant::scope_type.eq("integration") & AgentGrant::scope_key.eq(integration))
                | (AgentGrant::scope_type.eq("tool") & AgentGrant::scope_key.is_in(tools.to_vec())),
        )
        .get()
        .await?;
    for rule in rules {
        WorkspaceScope::delete::<AgentGrant>(scope, rule.id).await?;
    }
    Ok(())
}
