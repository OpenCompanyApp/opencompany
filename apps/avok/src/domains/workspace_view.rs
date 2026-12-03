//! Read a workspace projection for an active agent and its represented human.
//! Other domains may reuse the authorized scope for workspace-visible data.

use opencompany_authz::{
    Effect, Request,
    facts::{Context, ToolContext},
    policy::ActionClass,
};

use crate::{
    http::auth::runtime_facts,
    models::{
        workspace_scope::WorkspaceScope,
        workspaces::{self, Participant},
    },
};

/// Agent access to workspace-wide read projections.
pub(crate) struct WorkspaceView(WorkspaceScope);

impl WorkspaceView {
    /// Resolve both principals with current membership before reading data.
    pub(crate) async fn for_agent(
        scope: &WorkspaceScope,
        agent: &str,
        represented: Option<&str>,
    ) -> laravel::Result<Self> {
        let mut facts = runtime_facts(scope, agent, represented).await?;
        facts.context = Context::Tool(ToolContext {
            action_class: ActionClass::Read,
            ..Default::default()
        });
        let decision = opencompany_authz::decide(
            &Request {
                actor: Some(agent.into()),
                on_behalf_of: represented.map(str::to_owned),
                workspace: Some(scope.id().to_string()),
                action: "tool.invoke".into(),
            },
            &facts,
        );
        if decision.effect != Effect::Allow {
            return Err(laravel::abort(403));
        }
        Ok(Self(*scope))
    }

    /// The checked workspace capability for domain reads over its records.
    pub(crate) fn scope(&self) -> &WorkspaceScope {
        &self.0
    }

    /// Directory projection excludes credentials and email addresses.
    pub(crate) async fn members(&self) -> laravel::Result<Vec<Participant>> {
        workspaces::list_participants(&self.0).await
    }
}
