//! Agent policy grants and the scoped resource facts needed to manage them.

use laravel::{
    Result,
    model::{Column, model},
    str::Uuid,
    time::Timestamp,
};

use crate::models::{
    runtime::{AgentRun, RunTask},
    tables_lists_page::Page,
    workspace_scope::{Direct, ScopedChanges, ScopedModel, WorkspaceOwned, WorkspaceScope},
};

/// Administrative projection of a resident agent. Humans cannot be grant targets.
#[model(table = "users")]
pub struct Agent {
    pub id: String,
    pub workspace_id: Uuid,
    #[column("type")]
    pub kind: String,
    pub manager_id: Option<String>,
    pub name: String,
    pub status: Option<String>,
    pub sleeping_until: Option<Timestamp>,
    pub sleeping_reason: Option<String>,
    pub awaiting_approval_id: Option<String>,
    pub awaiting_delegation_ids: Option<serde_json::Value>,
    pub updated_at: Option<Timestamp>,
}

impl ScopedModel for Agent {
    type Owner = Direct;
}
impl WorkspaceOwned for Agent {
    const WORKSPACE: Column<Self, Uuid> = Self::workspace_id;
}

/// A human-issued, exact-match exception. Revocation preserves the row.
#[model(table = "policy_grants")]
pub struct PolicyGrant {
    pub id: Uuid,
    #[serde(skip)]
    pub workspace_id: Uuid,
    pub agent_id: String,
    pub tool_slug: String,
    pub scope: String,
    pub run_id: Option<Uuid>,
    pub task_id: Option<Uuid>,
    pub expires_at: Option<Timestamp>,
    pub consumed_at: Option<Timestamp>,
    pub revoked_at: Option<Timestamp>,
    pub granted_by_id: Option<String>,
    pub reason: Option<String>,
    pub created_at: Timestamp,
}

/// Input validated by HTTP. Scope-specific IDs are absent for unrelated scopes.
pub(crate) struct GrantInput {
    pub tool_slug: String,
    pub scope: String,
    pub run_id: Option<Uuid>,
    pub task_id: Option<Uuid>,
    pub expires_at: Option<Timestamp>,
    pub reason: Option<String>,
}

impl ScopedModel for PolicyGrant {
    type Owner = Direct;
}
impl WorkspaceOwned for PolicyGrant {
    const WORKSPACE: Column<Self, Uuid> = Self::workspace_id;
}

/// Discover resident agents using both ownership and actor type.
pub(crate) fn agents(scope: &WorkspaceScope) -> crate::models::workspace_scope::ScopedQuery<Agent> {
    scope.query::<Agent>().filter(Agent::kind.eq("agent"))
}

/// Look up the agent before exposing any grant facts.
pub(crate) async fn agent(scope: &WorkspaceScope, id: &str) -> Result<Agent> {
    agents(scope)
        .filter(Agent::id.eq(id))
        .first()
        .await?
        .ok_or_else(|| laravel::abort(404))
}

/// Resolve one grant under both tenant and agent.
pub(crate) async fn grant_for_agent(
    scope: &WorkspaceScope,
    agent: &str,
    id: Uuid,
) -> Result<PolicyGrant> {
    scope
        .query::<PolicyGrant>()
        .filter(PolicyGrant::agent_id.eq(agent))
        .filter(PolicyGrant::id.eq(id))
        .first()
        .await?
        .ok_or_else(|| laravel::abort(404))
}

/// Page through active, consumed and revoked grants for the same agent.
pub(crate) async fn list(
    scope: &WorkspaceScope,
    agent: &str,
    limit: u32,
    cursor: Option<&str>,
) -> Result<Page<PolicyGrant>> {
    super::page(
        scope
            .query::<PolicyGrant>()
            .filter(PolicyGrant::agent_id.eq(agent)),
        limit,
        cursor,
        PolicyGrant::id.expr(),
        true,
        |row| (row.id, row.id),
    )
    .await
}

/// Validate that task and run references are visible in this scope and the run
/// is assigned to the named agent. Call before consulting a replay receipt.
pub(crate) async fn check_references(
    scope: &WorkspaceScope,
    agent: &str,
    input: &GrantInput,
) -> Result<()> {
    if let Some(run) = input.run_id
        && !scope
            .query::<AgentRun>()
            .filter(AgentRun::id.eq(run))
            .filter(AgentRun::agent_id.eq(agent))
            .exists()
            .await?
    {
        return Err(laravel::abort(404));
    }
    if let Some(task) = input.task_id
        && scope.find::<RunTask>(task).await?.is_none()
    {
        return Err(laravel::abort(404));
    }
    Ok(())
}

/// Persist a grant following the policy check and reference validation.
pub(crate) async fn issue(
    scope: &WorkspaceScope,
    agent: &str,
    actor: &str,
    input: GrantInput,
) -> Result<PolicyGrant> {
    let changes = ScopedChanges::default()
        .set(PolicyGrant::agent_id, agent)?
        .set(PolicyGrant::tool_slug, input.tool_slug)?
        .set(PolicyGrant::scope, input.scope)?
        .set(PolicyGrant::run_id, input.run_id)?
        .set(PolicyGrant::task_id, input.task_id)?
        .set(PolicyGrant::expires_at, input.expires_at)?
        .set(PolicyGrant::granted_by_id, Some(actor.to_owned()))?
        .set(PolicyGrant::reason, input.reason)?
        .set(PolicyGrant::created_at, laravel::now().timestamp())?;
    WorkspaceScope::create(scope, Uuid::new_v4(), (), changes)
        .await?
        .ok_or_else(|| laravel::abort(404))
}

/// Record the first revocation time while holding the workspace transition lock.
pub(crate) async fn revoke(scope: &WorkspaceScope, agent: &str, id: Uuid) -> Result<bool> {
    if grant_for_agent(scope, agent, id)
        .await?
        .revoked_at
        .is_some()
    {
        return Ok(false);
    }
    WorkspaceScope::update(
        scope,
        id,
        ScopedChanges::default().set(PolicyGrant::revoked_at, Some(laravel::now().timestamp()))?,
    )
    .await?;
    Ok(true)
}
