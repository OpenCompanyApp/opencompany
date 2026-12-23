//! What one agent can do with each mount, for the agent's settings page. The
//! mounts come from the registry that runs use, and the policy engine decides
//! on the same grants and preset. Access to a single document, folder or
//! channel still depends on the path and on the person a run acts for.

use opencompany_authz::{
    Effect, Request,
    facts::{Context, ToolContext as PolicyContext},
    policy::ActionClass,
};
use serde_json::{Value, json};

use super::{mounts::Reach, tools::data_mounts};
use crate::{
    http::auth::runtime_facts,
    models::{agents::grants::AgentGrant, workspace_scope::WorkspaceScope},
};

/// Describe the agent's paths under its current grants. This never grants
/// anything: each call is checked again when it runs.
pub(crate) async fn agent_access(
    scope: &WorkspaceScope,
    agent: &str,
    rules: &[AgentGrant],
) -> laravel::Result<Value> {
    let mut facts = Box::pin(runtime_facts(scope, agent, None)).await?;
    let request = Request {
        workspace: Some(scope.id().to_string()),
        actor: Some(agent.into()),
        on_behalf_of: None,
        action: "tool.invoke".into(),
    };
    let mut decide = |tool: &str, class: ActionClass| {
        facts.context = Context::Tool(PolicyContext {
            action_class: class,
            explicit_permission: rules
                .iter()
                .find(|rule| rule.scope_type == "tool" && rule.scope_key == tool)
                .map(AgentGrant::rule),
            ..PolicyContext::default()
        });
        opencompany_authz::decide(&request, &facts).effect
    };

    // The shell and the direct read tool open the same paths.
    let read = ["vfs_exec", "vfs_read"]
        .map(|tool| decide(tool, ActionClass::Read))
        .into_iter()
        .min_by_key(|effect| strictness(*effect))
        .unwrap_or(Effect::Deny);
    let rows = data_mounts()?
        .reaches()
        .map(|(path, reach)| {
            let actions = reach.writes.iter().map(|write| {
                // The shared write gate and the area's own tool must both agree.
                let effect = [
                    decide("vfs_write", write.class),
                    decide(write.tool, ActionClass::ReversibleEdit),
                ]
                .into_iter()
                .max_by_key(|effect| strictness(*effect))
                .unwrap_or(Effect::Deny);
                (write.action, effect)
            });
            let actions = std::iter::once(("read", read)).chain(actions).collect();
            row(path, &reach, actions)
        })
        .collect::<Vec<_>>();
    let enabled = read != Effect::Deny;
    Ok(json!({
        "interface_enabled": enabled,
        "summary": [if enabled {
            "The agent works with company data through these paths, within the access of the person it acts for."
        } else {
            "An admin rule denies the tools that open these paths."
        }],
        "rows": rows,
    }))
}

/// Order effects from free to refused. The most restrictive gate wins.
fn strictness(effect: Effect) -> u8 {
    match effect {
        Effect::Allow => 0,
        Effect::ApprovalRequired => 1,
        Effect::Deny => 2,
    }
}

/// Without read access nothing else on the path is usable.
fn row(path: &str, reach: &Reach, actions: Vec<(&str, Effect)>) -> Value {
    let blocked = actions[0].1 == Effect::Deny;
    let named = |wanted: Effect| {
        actions
            .iter()
            .filter(|(_, effect)| *effect == wanted)
            .map(|(action, _)| *action)
            .collect::<Vec<_>>()
    };
    let denied = named(Effect::Deny);
    let asks = named(Effect::ApprovalRequired);
    let available = actions
        .iter()
        .filter(|(_, effect)| !blocked && *effect != Effect::Deny)
        .map(|(action, _)| *action)
        .collect::<Vec<_>>();
    json!({
        "mount": reach.label,
        "path": path,
        "scope": reach.scope,
        "actions": available,
        "approval": if blocked || asks.is_empty() {
            "Not needed".to_owned()
        } else {
            format!("To {}", asks.join(", "))
        },
        "status": if blocked { "blocked" } else if denied.is_empty() { "enabled" } else { "limited" },
        "reason": (!denied.is_empty()).then(|| format!("An admin rule denies: {}.", denied.join(", "))),
    })
}
