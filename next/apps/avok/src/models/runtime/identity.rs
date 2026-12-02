//! Read only an agent's configured system documents for prompt assembly.

use crate::models::{
    agents::{find_agent, identity::files},
    workspace_scope::WorkspaceScope,
};

use super::runs::AgentRun;

/// Model settings and stable system content from one workspace-owned agent.
pub struct AgentIdentity {
    pub name: String,
    pub brain: Option<String>,
    pub documents: Vec<String>,
}

/// Resolve the scoped agent configuration for a maintenance turn.
pub(crate) async fn agent_brain(
    scope: &WorkspaceScope,
    agent: &str,
) -> laravel::Result<Option<String>> {
    let profile = find_agent(scope, agent)
        .await?
        .ok_or_else(|| laravel::Error::msg("Agent is unavailable."))?;
    Ok(profile.brain)
}

/// Load stable prompt documents from the same slots as the agent settings API.
/// Agent memory uses its own governed retrieval path.
pub async fn agent_identity(
    scope: &WorkspaceScope,
    run: &AgentRun,
) -> laravel::Result<AgentIdentity> {
    let agent_id = run
        .agent_id
        .as_deref()
        .filter(|_| run.workspace_id == scope.id())
        .ok_or_else(|| laravel::Error::msg("Run agent is unavailable."))?;
    let agent = find_agent(scope, agent_id)
        .await?
        .ok_or_else(|| laravel::Error::msg("Run agent is unavailable."))?;
    let documents = files(scope, &agent)
        .await?
        .into_iter()
        .filter(|doc| doc.title != "MEMORY.md")
        .map(|doc| doc.content)
        .collect();
    Ok(AgentIdentity {
        name: agent.name,
        brain: agent.brain,
        documents,
    })
}
