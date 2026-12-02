//! Read only an agent's configured system identity documents for prompt assembly.

use laravel::{
    model::{Column, model},
    str::Uuid,
    time::Timestamp,
};

use crate::models::workspace_scope::{Direct, ScopedModel, WorkspaceOwned, WorkspaceScope};

use super::runs::{AgentRun, active_agent};

/// Model settings and stable system content from one workspace-owned agent.
pub struct AgentIdentity {
    pub name: String,
    pub brain: Option<String>,
    pub documents: Vec<String>,
}

/// Runtime-only document projection. The docs domain still owns document
/// edits and organization. Membership does not turn other docs into system prompts.
#[model(table = "documents")]
struct IdentityDoc {
    id: String,
    workspace_id: Uuid,
    title: String,
    content: String,
    parent_id: Option<String>,
    is_folder: bool,
    is_system: bool,
    deleted_at: Option<Timestamp>,
}

impl ScopedModel for IdentityDoc {
    type Owner = Direct;
}

impl WorkspaceOwned for IdentityDoc {
    const WORKSPACE: Column<Self, Uuid> = Self::workspace_id;
}

/// Resolve the scoped agent configuration for a maintenance turn.
pub(crate) async fn agent_brain(
    scope: &WorkspaceScope,
    agent: &str,
) -> laravel::Result<Option<String>> {
    let profile = active_agent(scope, agent)
        .await?
        .ok_or_else(|| laravel::Error::msg("Agent is unavailable."))?;
    Ok(profile.brain)
}

/// Load the configured identity tree with each hop scoped to the run's
/// workspace. Agent memory uses its own governed retrieval path.
pub async fn agent_identity(
    scope: &WorkspaceScope,
    run: &AgentRun,
) -> laravel::Result<AgentIdentity> {
    let agent_id = run
        .agent_id
        .as_deref()
        .filter(|_| run.workspace_id == scope.id())
        .ok_or_else(|| laravel::Error::msg("Run agent is unavailable."))?;
    let agent = active_agent(scope, agent_id)
        .await?
        .ok_or_else(|| laravel::Error::msg("Run agent is unavailable."))?;
    let mut documents = Vec::new();
    if let Some(root) = agent.docs_folder_id
        && scope
            .query::<IdentityDoc>()
            .filter(IdentityDoc::id.eq(root.as_str()))
            .filter(IdentityDoc::is_folder.eq(true))
            .filter(IdentityDoc::is_system.eq(true))
            .filter(IdentityDoc::deleted_at.is_null())
            .exists()
            .await?
        && let Some(folder) = scope
            .query::<IdentityDoc>()
            .filter(IdentityDoc::parent_id.eq(root))
            .filter(IdentityDoc::title.eq("identity"))
            .filter(IdentityDoc::is_folder.eq(true))
            .filter(IdentityDoc::is_system.eq(true))
            .filter(IdentityDoc::deleted_at.is_null())
            .order_by(IdentityDoc::id.asc())
            .first()
            .await?
    {
        documents = scope
            .query::<IdentityDoc>()
            .filter(IdentityDoc::parent_id.eq(folder.id))
            .filter(IdentityDoc::title.eq("IDENTITY.md") | IdentityDoc::title.eq("INSTRUCTIONS.md"))
            .filter(IdentityDoc::is_folder.eq(false))
            .filter(IdentityDoc::is_system.eq(true))
            .filter(IdentityDoc::deleted_at.is_null())
            .order_by(IdentityDoc::title.asc())
            .order_by(IdentityDoc::id.asc())
            .limit(2)
            .get()
            .await?
            .into_iter()
            .map(|doc| doc.content)
            .collect();
    }
    Ok(AgentIdentity {
        name: agent.name,
        brain: agent.brain,
        documents,
    })
}
