//! Apply agent management policy to a workspace-authenticated human and audit
//! the decision without exposing identity documents or provider settings.

use laravel::http::StatusCode;
use opencompany_authz::{
    Decision, Effect, Request,
    facts::{Context, Resource, ResourceKind},
    ledger::{EntryKind, LedgerEntry},
};
use serde_json::Value;

use crate::{
    http::{
        api_v1::{ErrorCode, problem},
        auth::{AuthorizationLedger, AuthorizedWorkspace, Principal},
    },
    models::agents::Agent,
};

/// Request facts used by all agent operations, with the authenticated actor
/// and the resource's current manager supplied independently of the payload.
pub(crate) struct AgentAccess<'a> {
    pub workspace: &'a AuthorizedWorkspace,
    pub principal: &'a Principal,
}

impl AgentAccess<'_> {
    /// Evaluate access and write the audit row where the capability's audit mode
    /// demands it. The nested result lets a denied mutation commit only the audit.
    pub async fn authorize(
        &self,
        action: &str,
        agent: Option<&Agent>,
        context: Context,
    ) -> laravel::Result<Result<(), laravel::Error>> {
        let decision = self.decide(action, agent, context);
        if opencompany_authz::audit_mode(action).records(decision.effect) {
            let mut entry = self.entry(
                action,
                agent,
                EntryKind::Decision,
                decision.effect,
                Value::Null,
            )?;
            entry.reason = Some(decision.reason.clone());
            entry.reason_code = decision.reason_code.into();
            entry.policy_version = decision.policy_version.into();
            entry.trace = Some(decision.trace);
            AuthorizationLedger::record(self.workspace.scope(), entry).await?;
        }
        if decision.effect == Effect::Allow {
            return Ok(Ok(()));
        }
        Ok(Err(problem(
            StatusCode::FORBIDDEN,
            ErrorCode::AuthorizationReason(decision.reason_code.into()),
            decision.reason,
        )))
    }

    /// Write a replayable change record alongside the profile or grant update.
    pub async fn record_change(
        &self,
        action: &str,
        agent: &Agent,
        details: Value,
    ) -> laravel::Result<()> {
        let mut entry = self.entry(
            action,
            Some(agent),
            EntryKind::SecurityChange,
            Effect::Allow,
            details,
        )?;
        entry.reason_code = "security_change".into();
        AuthorizationLedger::record(self.workspace.scope(), entry).await?;
        Ok(())
    }

    fn decide(&self, action: &str, agent: Option<&Agent>, context: Context) -> Decision {
        let mut facts = self.workspace.facts().clone();
        if let Some(agent) = agent {
            facts.resource = Some(Resource {
                id: agent.id.clone(),
                workspace_id: Some(agent.workspace_id.to_string()),
                kind: ResourceKind::Agent {
                    manager_id: agent.manager_id.clone(),
                },
            });
        }
        facts.context = context;
        opencompany_authz::decide(
            &Request {
                actor: Some(self.principal.id().into()),
                workspace: Some(facts.workspace.id.clone()),
                action: action.into(),
                ..Request::default()
            },
            &facts,
        )
    }

    fn entry(
        &self,
        action: &str,
        agent: Option<&Agent>,
        kind: EntryKind,
        effect: Effect,
        details: Value,
    ) -> laravel::Result<LedgerEntry> {
        let scope = self.workspace.scope();
        let workspace_id = scope.id().to_string();
        Ok(LedgerEntry {
            resource_id: Some(agent.map_or_else(|| workspace_id.clone(), |agent| agent.id.clone())),
            resource_type: Some(
                if agent.is_some() {
                    "agent"
                } else {
                    "workspace"
                }
                .into(),
            ),
            workspace_id,
            sequence: 0,
            kind,
            action: action.into(),
            effect,
            reason_code: String::new(),
            reason: None,
            actor_type: self.principal.identity().kind().as_str().into(),
            actor_id: Some(self.principal.id().into()),
            on_behalf_of_id: None,
            policy_version: opencompany_authz::VERSION.into(),
            policy_hash: opencompany_authz::policy_hash()?,
            correlation_id: None,
            run_id: None,
            details,
            trace: None,
            occurred_at: laravel::time::Timestamp::now().to_string(),
        })
    }
}
