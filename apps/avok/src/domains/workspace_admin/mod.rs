//! Policy and audit for administrative transitions in one authorized workspace.

pub(crate) mod operations;
pub(crate) mod settings;

use laravel::{Result, http::StatusCode};
use opencompany_authz::{
    Decision, Effect, Facts, Request,
    ledger::{EntryKind, LedgerEntry},
};
use serde_json::Value;

use crate::{
    domains::events::{Actor, ActorType, EventAudience, EventEnvelope, EventLog},
    http::{
        api_v1::{ErrorCode, problem},
        auth::{AuthorizationLedger, AuthorizedWorkspace, Principal},
    },
};

/// Evaluate the engine on a scoped resource and preserve the decision's wire reason.
pub(crate) async fn authorize(
    workspace: &AuthorizedWorkspace,
    principal: &Principal,
    action: &str,
    facts: &Facts,
) -> Result<()> {
    let decision = decide(workspace, principal, action, facts).await?;
    if decision.effect != Effect::Allow {
        return Err(problem(
            StatusCode::FORBIDDEN,
            ErrorCode::AuthorizationReason(decision.reason_code.into()),
            decision.reason,
        ));
    }
    Ok(())
}

/// Audit decisions as configured by the policy. A failed audit prevents action.
pub(crate) async fn decide(
    workspace: &AuthorizedWorkspace,
    principal: &Principal,
    action: &str,
    facts: &Facts,
) -> Result<Decision> {
    principal.require_scope(action)?;
    let decision = opencompany_authz::decide(
        &Request {
            actor: Some(principal.id().into()),
            workspace: Some(workspace.scope().id().to_string()),
            action: action.to_owned(),
            ..Request::default()
        },
        facts,
    );
    if opencompany_authz::audit_mode(action).records(decision.effect) {
        let resource = facts.resource.as_ref();
        let kind = resource.map_or("workspace", |resource| match resource.kind {
            opencompany_authz::facts::ResourceKind::Member { .. } => "member",
            opencompany_authz::facts::ResourceKind::Agent { .. } => "agent",
            _ => "workspace",
        });
        let id = resource.map_or_else(
            || workspace.scope().id().to_string(),
            |resource| resource.id.clone(),
        );
        AuthorizationLedger::record(
            workspace.scope(),
            entry(
                workspace,
                principal,
                action,
                (kind, &id),
                Some(&decision),
                Value::Null,
            )?,
        )
        .await?;
    }
    Ok(decision)
}

/// Record one security transition inside the same transaction as its writes.
/// Caller supplies only safe details, excluding invitation links and credentials.
pub(crate) async fn change(
    workspace: &AuthorizedWorkspace,
    principal: &Principal,
    action: &str,
    kind: &str,
    id: &str,
    details: Value,
) -> Result<()> {
    AuthorizationLedger::record(
        workspace.scope(),
        entry(workspace, principal, action, (kind, id), None, details)?,
    )
    .await?;
    Ok(())
}

fn entry(
    workspace: &AuthorizedWorkspace,
    principal: &Principal,
    action: &str,
    (kind, id): (&str, &str),
    decision: Option<&Decision>,
    details: Value,
) -> Result<LedgerEntry> {
    Ok(LedgerEntry {
        workspace_id: workspace.scope().id().to_string(),
        sequence: 0,
        kind: if decision.is_some() {
            EntryKind::Decision
        } else {
            EntryKind::SecurityChange
        },
        action: action.into(),
        effect: decision.map_or(Effect::Allow, |decision| decision.effect),
        reason_code: decision
            .map_or("changed", |decision| decision.reason_code)
            .into(),
        reason: decision.map(|decision| decision.reason.clone()),
        actor_type: principal.identity().kind().as_str().into(),
        actor_id: Some(principal.id().into()),
        on_behalf_of_id: None,
        resource_type: Some(kind.into()),
        resource_id: Some(id.into()),
        policy_version: opencompany_authz::VERSION.into(),
        policy_hash: opencompany_authz::policy_hash()?,
        correlation_id: None,
        run_id: None,
        details,
        trace: decision.map(|decision| decision.trace.clone()),
        occurred_at: laravel::now().timestamp().to_string(),
    })
}

/// Record a transactionally consistent workspace event with explicit audience.
pub(crate) async fn event(
    workspace: &AuthorizedWorkspace,
    principal: &Principal,
    name: &str,
    details: Value,
    audience: EventAudience,
) -> Result<()> {
    let mut envelope = EventEnvelope::new(
        name.parse()?,
        "internal".parse()?,
        Actor {
            kind: ActorType::Human,
            id: Some(principal.id().parse()?),
        },
        audience.clone(),
    );
    envelope.subject = Some(format!("workspace:{}", workspace.scope().id()));
    if audience == EventAudience::Workspace {
        envelope.public_payload = Some(details.clone());
    }
    envelope.payload = Some(details);
    laravel::resolve::<EventLog>()
        .await?
        .append_current(workspace.scope(), envelope)
        .await?;
    Ok(())
}
