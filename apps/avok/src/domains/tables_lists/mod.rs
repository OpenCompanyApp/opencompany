//! Governed table and list mutations shared by HTTP, tools and VFS mounts.

use laravel::{
    Result,
    http::StatusCode,
    str::Uuid,
    time::{Timestamp, civil::DateTime, tz::TimeZone},
    validation::InvalidInput,
};
use opencompany_authz::{
    Effect, Facts, Request,
    facts::{Context, Resource, ResourceKind, ToolContext},
    policy::ActionClass,
};
use serde_json::Value;

use crate::{
    domains::events::{
        Actor, ActorType, Causality, EventAudience, EventEnvelope, EventLog, EventRoute,
    },
    http::api_v1::{ErrorCode, problem},
    models::{changes::repository as changes, workspace_scope::WorkspaceScope},
};

pub mod items;
pub(crate) mod list_settings;
pub mod revert;
pub(crate) mod row_rules;
pub mod rows;
pub(crate) mod schema;
pub(crate) mod transfer;
pub(crate) mod views;

/// Records for the same PHP model classes, allowing reversals across cutover.
const ROW: &str = r"App\Models\DataTableRow";

/// Authenticated write context. HTTP supplies server-resolved human facts.
/// Agent callers supply facts built from the active run, scoped grants and
/// current membership. None of these fields may be populated from tool arguments.
pub struct Editor<'a> {
    scope: WorkspaceScope,
    actor: &'a str,
    facts: &'a Facts,
    run: Option<AgentEdit<'a>>,
    log: &'a EventLog,
}

struct AgentEdit<'a> {
    run_id: Uuid,
    principal: Option<&'a str>,
    causality: Causality,
    tool_policy: ToolContext,
    human_approved: bool,
    staging: bool,
}

impl<'a> Editor<'a> {
    /// Bind an API writer to the already checked workspace and token scope.
    pub fn human(
        workspace: &'a crate::http::auth::AuthorizedWorkspace,
        actor: &'a str,
        log: &'a EventLog,
    ) -> Self {
        Self {
            scope: *workspace.scope(),
            actor,
            facts: workspace.facts(),
            run: None,
            log,
        }
    }

    /// Build a context from the runtime's trusted agent and principal facts.
    /// The service classifies each mutation independently before using the grant.
    pub fn agent(
        scope: WorkspaceScope,
        actor: &'a str,
        facts: &'a Facts,
        edit: AgentRunEdit<'a>,
        log: &'a EventLog,
    ) -> Self {
        Self {
            scope,
            actor,
            facts,
            log,
            run: Some(AgentEdit {
                run_id: edit.run_id,
                principal: edit.on_behalf_of,
                causality: edit.causality,
                tool_policy: edit.tool_policy,
                human_approved: false,
                staging: false,
            }),
        }
    }

    /// Mark an invocation whose exact runtime slot passed human-readable
    /// approval. Resource denies and the represented principal still apply.
    pub(crate) fn with_runtime_decision(
        mut self,
        context: &crate::domains::runtime::tools::ToolContext<'_>,
    ) -> Self {
        if let Some(run) = &mut self.run
            && run.run_id == context.run.id
            && self.scope == *context.scope
            && Some(self.actor) == context.run.agent_id.as_deref()
            && run.principal == context.on_behalf_of
        {
            run.human_approved = context.human_approved();
        }
        self
    }

    /// Validate a private VFS draft. Only call this before writing the
    /// in-memory journal. The publisher builds a fresh governed editor.
    pub(crate) fn for_vfs_staging(mut self) -> Self {
        if let Some(run) = &mut self.run {
            run.staging = true;
        }
        self
    }

    /// Scope carried through every persistence and event call.
    pub fn scope(&self) -> &WorkspaceScope {
        &self.scope
    }

    /// Authenticated actor for creation and history attribution.
    pub fn actor_id(&self) -> &str {
        self.actor
    }

    /// Evaluate resource and principal boundaries before making changes.
    pub(crate) fn authorize(&self, id: String, class: ActionClass) -> Result<()> {
        let workspace_id = self.scope.id().to_string();
        let mut facts = self.facts.clone();
        let mut request = Request {
            actor: Some(self.actor.to_owned()),
            workspace: Some(workspace_id.clone()),
            action: "workspace.write".to_owned(),
            ..Request::default()
        };
        // Tables and list items inherit the workspace policy. The resource
        // ID comes from a scoped lookup or the authorized collection root.
        facts.resource = Some(Resource {
            id,
            workspace_id: Some(workspace_id),
            kind: ResourceKind::Workspace,
        });

        if let Some(run) = &self.run {
            if let Some(principal) = run.principal {
                let decision = opencompany_authz::decide(
                    &Request {
                        actor: Some(principal.to_owned()),
                        ..request.clone()
                    },
                    &facts,
                );
                if decision.effect != Effect::Allow {
                    return Err(problem(
                        StatusCode::FORBIDDEN,
                        ErrorCode::AuthorizationReason("on_behalf_of_denied".into()),
                        decision.reason,
                    ));
                }
            }
            request.action = "tool.invoke".to_owned();
            request.on_behalf_of = run.principal.map(str::to_owned);
            let mut tool = run.tool_policy.clone();
            tool.action_class = class;
            tool.approval_exempt = false;
            facts.context = Context::Tool(tool);
        }
        let decision = opencompany_authz::decide(&request, &facts);
        match decision.effect {
            Effect::Allow => Ok(()),
            Effect::ApprovalRequired
                if self
                    .run
                    .as_ref()
                    .is_some_and(|run| run.human_approved || run.staging)
                    && matches!(class, ActionClass::ReversibleEdit | ActionClass::Delete) =>
            {
                Ok(())
            }
            Effect::ApprovalRequired => Err(problem(
                StatusCode::FORBIDDEN,
                ErrorCode::ApprovalRequired,
                decision.reason,
            )),
            Effect::Deny => Err(problem(
                StatusCode::FORBIDDEN,
                ErrorCode::AuthorizationReason(decision.reason_code.into()),
                decision.reason,
            )),
        }
    }

    /// Apply the preset to a human-triggered definition trash operation as
    /// well as the normal write capability. Agent purges are human-only.
    fn authorize_trash(&self, id: String, class: ActionClass) -> Result<()> {
        self.authorize(id, class)?;
        if self.run.is_some() && class == ActionClass::Purge {
            return Err(problem(
                StatusCode::FORBIDDEN,
                ErrorCode::AuthorizationReason("human_only_action".into()),
                "Only a human can purge a table.",
            ));
        }
        if self.run.is_none()
            && opencompany_authz::policy::preset_gate(class, self.facts.workspace.preset)
                != Effect::Allow
        {
            return Err(problem(
                StatusCode::FORBIDDEN,
                ErrorCode::ApprovalRequired,
                "This trash operation requires approval.",
            ));
        }
        Ok(())
    }

    /// Publish only resource references and leave change data in private history.
    async fn emit(&self, event: &'static str, path: String, source: &str) -> Result<()> {
        let actor = Actor {
            kind: if self.run.is_some() {
                ActorType::Agent
            } else {
                ActorType::Human
            },
            id: Some(self.actor.parse()?),
        };
        let mut envelope = EventEnvelope::new(
            event.parse()?,
            source.parse()?,
            actor,
            EventAudience::Workspace,
        );
        envelope.subject = Some(format!("/api/v1/workspaces/{}/{path}", self.scope.id()));
        envelope.route = Some(EventRoute::Object);
        if let Some(run) = &self.run {
            envelope.causality = run.causality;
            envelope.run_id = Some(run.run_id);
        }
        self.log.append_current(&self.scope, envelope).await?;
        Ok(())
    }

    /// Commit the agent snapshot in the same transaction as the mutation.
    async fn record(
        &self,
        kind: &'static str,
        id: String,
        operation: &'static str,
        before: Option<Value>,
        after: Option<Value>,
        at: DateTime,
    ) -> Result<()> {
        if let Some(run) = &self.run {
            changes::record(
                &self.scope,
                changes::Change {
                    run: run.run_id,
                    agent: self.actor,
                    subject_type: kind,
                    subject_id: id,
                    operation,
                    before,
                    after,
                    at,
                },
            )
            .await?;
        }
        Ok(())
    }
}

/// Trusted run metadata resolved by the agent tool executor.
pub struct AgentRunEdit<'a> {
    pub run_id: Uuid,
    pub on_behalf_of: Option<&'a str>,
    pub causality: Causality,
    pub tool_policy: ToolContext,
}

pub(crate) fn now() -> DateTime {
    TimeZone::UTC.to_datetime(Timestamp::now())
}

pub(crate) fn invalid(field: &str, message: &str) -> laravel::Error {
    InvalidInput::new().with(field, message).into()
}
