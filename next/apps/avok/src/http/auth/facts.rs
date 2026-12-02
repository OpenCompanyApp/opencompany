//! Compose policy inputs for trusted server work scoped to a tenant.

use std::collections::BTreeMap;

use opencompany_authz::{
    Facts, Request,
    facts::{Actor, Human},
};

use crate::models::{global_tables, workspace_scope::WorkspaceScope};

/// Load the runtime agent and optional on-behalf-of human in one scope.
/// Missing principals remain absent, so the engine's on-behalf-of check fails
/// closed. Callers must also pass the principal ID in the engine request.
pub async fn runtime_facts(
    scope: &WorkspaceScope,
    agent_id: &str,
    on_behalf_of: Option<&str>,
) -> laravel::Result<Facts> {
    let workspace = global_tables::scoped_workspace_policy(scope).await?;
    let agent = global_tables::agent_facts(scope, agent_id)
        .await?
        .ok_or_else(|| laravel::abort(404))?;
    let mut actors = BTreeMap::from([(agent_id.into(), Actor::Agent(agent))]);
    if let Some(id) = on_behalf_of
        && let Some((_, role)) = global_tables::workspace_facts(id, scope.id()).await?
    {
        actors.insert(
            id.into(),
            Actor::Human(Human {
                workspace_role: Some(role),
                ..Human::default()
            }),
        );
    }
    Ok(Facts {
        now: Some(laravel::now().timestamp().to_string()),
        workspace,
        actors,
        resource: None,
        context: Default::default(),
    })
}

/// Intersect list/search candidates with the same pure rules used for point
/// lookups. The repository must enumerate candidates inside its WorkspaceScope
/// and provide the complete policy relationships for each resource.
pub struct AuthorizationScopes;

impl AuthorizationScopes {
    /// Return candidate IDs that pass a specified read action. The scope
    /// consumer applies this filter before building counts or pagination.
    pub fn readable_resources(
        request: &Request,
        base: &Facts,
        candidates: impl IntoIterator<Item = opencompany_authz::facts::Resource>,
    ) -> Vec<String> {
        let mut facts = base.clone();
        let mut allowed = Vec::new();
        for resource in candidates {
            let id = resource.id.clone();
            facts.resource = Some(resource);
            if opencompany_authz::decide(request, &facts).effect == opencompany_authz::Effect::Allow
            {
                allowed.push(id);
            }
        }
        allowed
    }
}
