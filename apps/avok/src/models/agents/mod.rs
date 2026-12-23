//! Own agent profile persistence shared by the API and queued runtime.

pub(crate) mod grants;
pub(crate) mod identity;
pub(crate) mod receipts;
pub(crate) use super::runtime::{integration_keys, seed_model_settings};

use std::collections::BTreeMap;

use laravel::{
    model::{Column, model},
    str::Uuid,
    time::Timestamp,
};

use super::{
    directory_page::DirectoryCursor,
    workspace_scope::{Direct, ScopedChanges, ScopedModel, WorkspaceOwned, WorkspaceScope},
};

/// Agents use a direct workspace owner. Installation accounts remain in the
/// same legacy table but are excluded by the agent discriminator.
#[model(table = "users")]
pub(crate) struct Agent {
    pub id: String,
    pub workspace_id: Uuid,
    pub name: String,
    #[column("type")]
    kind: String,
    pub avatar: Option<String>,
    pub agent_type: Option<String>,
    pub brain: Option<String>,
    pub status: String,
    pub presence: String,
    pub current_task: Option<String>,
    pub manager_id: Option<String>,
    pub docs_folder_id: Option<String>,
    pub is_ephemeral: bool,
    pub awaiting_approval_id: Option<String>,
    pub awaiting_delegation_ids: Option<serde_json::Value>,
    pub must_wait_for_approval: bool,
    pub last_seen_at: Option<Timestamp>,
    pub sleeping_until: Option<Timestamp>,
    pub sleeping_reason: Option<String>,
    pub bootstrapped_at: Option<Timestamp>,
    pub created_at: Option<Timestamp>,
    pub(crate) updated_at: Option<Timestamp>,
}

impl ScopedModel for Agent {
    type Owner = Direct;
}

impl WorkspaceOwned for Agent {
    const WORKSPACE: Column<Self, Uuid> = Self::workspace_id;
}

/// Return agent records ordered by name and ID on the requested side of the cursor.
pub(crate) async fn page(
    scope: &WorkspaceScope,
    cursor: Option<&DirectoryCursor>,
    limit: u32,
) -> laravel::Result<Vec<Agent>> {
    let mut query = scope.query::<Agent>().filter(Agent::kind.eq("agent"));
    if let Some(edge) = cursor {
        let tie = Agent::name.eq(edge.name.as_str());
        query = query.filter(if edge.next {
            Agent::name.gt(edge.name.as_str()) | (tie & Agent::id.gt(edge.id.as_str()))
        } else {
            Agent::name.lt(edge.name.as_str()) | (tie & Agent::id.lt(edge.id.as_str()))
        });
    }
    if cursor.is_none_or(|edge| edge.next) {
        query.order_by(Agent::name.asc()).order_by(Agent::id.asc())
    } else {
        query
            .order_by(Agent::name.desc())
            .order_by(Agent::id.desc())
    }
    .limit(u64::from(limit))
    .get()
    .await
}

/// Return only an agent owned by the path or run workspace.
pub(crate) async fn find_agent(scope: &WorkspaceScope, id: &str) -> laravel::Result<Option<Agent>> {
    scope
        .query::<Agent>()
        .filter(Agent::id.eq(id))
        .filter(Agent::kind.eq("agent"))
        .first()
        .await
}

/// Serialize manager checks and lifecycle changes on the target row.
pub(crate) async fn lock_agent(scope: &WorkspaceScope, id: &str) -> laravel::Result<Option<Agent>> {
    Ok(WorkspaceScope::lock::<Agent>(scope, id.to_owned())
        .await?
        .filter(|row| row.kind == "agent"))
}

/// Values needed to provision the agent account. Identity and chat are created
/// by the domain in the same outer transaction.
pub(crate) struct NewAgent<'a> {
    pub name: &'a str,
    pub agent_type: &'a str,
    pub brain: &'a str,
    pub current_task: Option<&'a str>,
    pub manager_id: &'a str,
    pub is_ephemeral: bool,
    pub avatar: Option<&'a str>,
}

/// Insert a provisioned account owned by this workspace.
pub(crate) async fn insert_agent(
    scope: &WorkspaceScope,
    data: NewAgent<'_>,
) -> laravel::Result<Agent> {
    let now = Timestamp::now();
    WorkspaceScope::create::<Agent>(
        scope,
        Uuid::new_v4().to_string(),
        (),
        ScopedChanges::default()
            .set(Agent::kind, "agent")?
            .set(Agent::name, data.name)?
            .set(Agent::agent_type, data.agent_type)?
            .set(Agent::brain, data.brain)?
            .set(Agent::current_task, data.current_task.map(str::to_owned))?
            .set(Agent::manager_id, data.manager_id)?
            .set(Agent::is_ephemeral, data.is_ephemeral)?
            .set(Agent::avatar, data.avatar.map(str::to_owned))?
            .set(Agent::status, "idle")?
            .set(Agent::presence, "online")?
            .set(Agent::created_at, now)?
            .set(Agent::updated_at, now)?,
    )
    .await?
    .ok_or_else(|| laravel::Error::msg("Agent insert returned no row."))
}

/// Omission preserves values. Explicit null clears nullable settings.
#[derive(Default)]
pub(crate) struct ProfileChanges {
    pub name: Option<String>,
    pub brain: Option<String>,
    pub status: Option<String>,
    pub current_task: Option<Option<String>>,
    pub must_wait_for_approval: Option<bool>,
    pub manager_id: Option<Option<String>>,
    pub sleeping_until: Option<Option<Timestamp>>,
    pub sleeping_reason: Option<Option<String>>,
}

/// Update the locked agent's profile, without rewriting concurrent runtime settings.
pub(crate) async fn write_profile(
    scope: &WorkspaceScope,
    agent: &Agent,
    input: ProfileChanges,
) -> laravel::Result<Agent> {
    let mut changes = ScopedChanges::default().set(Agent::updated_at, Timestamp::now())?;
    macro_rules! fields {
        ($($field:ident),+) => {
            $(if let Some(value) = input.$field { changes = changes.set(Agent::$field, value)?; })+
        }
    }
    fields!(
        name,
        brain,
        status,
        current_task,
        must_wait_for_approval,
        manager_id,
        sleeping_until,
        sleeping_reason
    );
    WorkspaceScope::update(scope, agent.id.clone(), changes).await?;
    find_agent(scope, &agent.id)
        .await?
        .ok_or_else(|| laravel::abort(404))
}

/// Attach the freshly created identity tree and reload the canonical profile.
pub(crate) async fn attach_identity(
    scope: &WorkspaceScope,
    agent: &Agent,
    folder: &str,
) -> laravel::Result<Agent> {
    WorkspaceScope::update(
        scope,
        agent.id.clone(),
        ScopedChanges::default().set(Agent::docs_folder_id, folder)?,
    )
    .await?;
    find_agent(scope, &agent.id)
        .await?
        .ok_or_else(|| laravel::abort(404))
}

/// Remove the account only after the domain has removed its identity and chat lookup.
pub(crate) async fn remove_agent(scope: &WorkspaceScope, agent: &Agent) -> laravel::Result<()> {
    WorkspaceScope::delete::<Agent>(scope, agent.id.clone())
        .await
        .map_err(super::global_tables::agent_removal_error)?;
    Ok(())
}

/// Resolve direct reports inside the same workspace as their manager.
pub(crate) async fn reports(scope: &WorkspaceScope, manager: &str) -> laravel::Result<Vec<Agent>> {
    scope
        .query::<Agent>()
        .filter(Agent::kind.eq("agent"))
        .filter(Agent::manager_id.eq(manager))
        .order_by(Agent::name.asc())
        .order_by(Agent::id.asc())
        .get()
        .await
}

/// Map each agent document folder to the managers of the agents that use it.
/// Document policy decides with it who sees identity and memory documents.
pub(crate) async fn folder_managers(
    scope: &WorkspaceScope,
) -> laravel::Result<BTreeMap<String, Vec<String>>> {
    let mut folders = BTreeMap::<_, Vec<_>>::new();
    for agent in resident_agents(scope)
        .filter(Agent::docs_folder_id.is_not_null())
        .get()
        .await?
    {
        if let Some(folder) = agent.docs_folder_id {
            folders.entry(folder).or_default().extend(agent.manager_id);
        }
    }
    Ok(folders)
}

/// Fixture-only lookup by name. API record reads use stable agent IDs.
pub(crate) async fn fixture_agent(
    scope: &WorkspaceScope,
    name: &str,
) -> laravel::Result<Option<Agent>> {
    scope
        .query::<Agent>()
        .filter(Agent::kind.eq("agent"))
        .filter(Agent::name.eq(name))
        .order_by(Agent::id.asc())
        .first()
        .await
}

/// Start a query with both workspace ownership and the agent discriminator.
pub(crate) fn resident_agents(
    scope: &WorkspaceScope,
) -> super::workspace_scope::ScopedQuery<Agent> {
    scope.query::<Agent>().filter(Agent::kind.eq("agent"))
}
