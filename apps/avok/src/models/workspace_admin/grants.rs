//! Agent policy grants and the scoped resource facts needed to manage them.

use laravel::{
    Result,
    model::{Column, model},
    str::Uuid,
    time::Timestamp,
};

use opencompany_authz::{facts::Grant, policy::ActionClass};

use crate::models::{
    agents::{Agent, find_agent},
    runtime::{AgentRun, RunTask},
    tables_lists_page::Page,
    workspace_scope::{Direct, ScopedChanges, ScopedModel, WorkspaceOwned, WorkspaceScope},
};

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
    #[serde(skip)]
    exact_call: Option<String>,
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

/// Look up the agent before exposing any grant facts.
pub(crate) async fn agent(scope: &WorkspaceScope, id: &str) -> Result<Agent> {
    find_agent(scope, id)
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
    issue_with_pin(scope, agent, actor, input, None).await
}

/// Persist an approval-derived grant whose authority is limited to the exact call.
pub(crate) async fn issue_with_pin(
    scope: &WorkspaceScope,
    agent: &str,
    actor: &str,
    input: GrantInput,
    exact_call: Option<String>,
) -> Result<PolicyGrant> {
    let changes = ScopedChanges::default()
        .set(PolicyGrant::exact_call, exact_call)?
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

/// Runtime facts and the single-use grant to claim if it is the only one that
/// can waive the approval. Selection and consumption share the workspace lock
/// with the fresh execution claim. Neither discovery nor replay spends one.
#[derive(Default)]
pub(crate) struct LiveGrants {
    pub facts: Grant,
    pub once: Option<Uuid>,
}

/// Match the agent and tool inside the tenant. Slug-only rows are explicit
/// admin rules from the legacy grant API. Approval-derived rows additionally
/// pin the definition, arguments and implicit execution target.
pub(crate) async fn live_for_call(
    scope: &WorkspaceScope,
    run: &AgentRun,
    agent: &str,
    tool: &str,
    pin: &str,
    class: ActionClass,
) -> Result<LiveGrants> {
    let now = Timestamp::now();
    let mut matched = LiveGrants::default();
    let rows = scope
        .query::<PolicyGrant>()
        .filter(PolicyGrant::agent_id.eq(agent))
        .filter(PolicyGrant::tool_slug.eq(tool))
        .filter(PolicyGrant::revoked_at.is_null())
        .filter(PolicyGrant::consumed_at.is_null())
        .order_by(PolicyGrant::created_at.asc())
        .order_by(PolicyGrant::id.asc())
        .get()
        .await?;
    for grant in rows {
        if grant
            .exact_call
            .as_deref()
            .is_some_and(|digest| digest != pin)
            || grant
                .expires_at
                .is_some_and(|expiry| expiry.as_second() <= now.as_second())
        {
            continue;
        }
        match grant.scope.as_str() {
            "once" => {
                matched.once.get_or_insert(grant.id);
            }
            "always" => matched.facts.always = true,
            "run" if grant.run_id == Some(run.id) => matched.facts.scoped = true,
            "task" if grant.task_id == Some(run.task_id) => matched.facts.scoped = true,
            "until" if grant.expires_at.is_some() => matched.facts.scoped = true,
            _ => {}
        }
    }
    if matched.facts.scoped || (matched.facts.always && class.permits_always_exception()) {
        matched.once = None;
    }
    matched.facts.scoped |= matched.once.is_some();
    Ok(matched)
}

/// The caller must own the workspace lock and have just selected this grant.
pub(crate) async fn consume_once(scope: &WorkspaceScope, id: Uuid) -> Result<()> {
    WorkspaceScope::update::<PolicyGrant>(
        scope,
        id,
        ScopedChanges::default().set(PolicyGrant::consumed_at, Some(Timestamp::now()))?,
    )
    .await?;
    Ok(())
}
