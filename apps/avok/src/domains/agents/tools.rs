//! The tools on an agent's settings page: every tool that a rule can apply to,
//! the rule that is stored for it and what the policy engine decides now.
//!
//! The list is complete on purpose. A client replaces the whole rule set when
//! it saves, so a stored rule that is missing here would be lost.

use std::collections::BTreeSet;

use opencompany_ai::ToolDefinition;
use opencompany_authz::{
    Effect, Facts, Request,
    facts::{Context, Permission, ToolContext},
    policy::{ActionClass, ToolMetadata, classify},
};
use serde_json::{Value, json};

use crate::{
    domains::{
        code_mode::spec::Operation,
        memory::tools::{recall_spec, save_spec},
        runtime::chat_tools::chat_tool_specs,
        vfs::{agent_access, tool_areas},
    },
    http::auth::runtime_facts,
    models::{agents::grants::AgentGrant, workspace_scope::WorkspaceScope},
};

/// Decides tools for one agent under its stored rules and the workspace's
/// preset. It never grants anything: each call is checked again when it runs.
pub(crate) struct ToolGate<'a> {
    request: Request,
    facts: Facts,
    rules: &'a [AgentGrant],
}

impl<'a> ToolGate<'a> {
    async fn new(
        scope: &WorkspaceScope,
        agent: &str,
        rules: &'a [AgentGrant],
    ) -> laravel::Result<Self> {
        Ok(Self {
            request: Request {
                workspace: Some(scope.id().to_string()),
                actor: Some(agent.into()),
                on_behalf_of: None,
                action: "tool.invoke".into(),
            },
            facts: Box::pin(runtime_facts(scope, agent, None)).await?,
            rules,
        })
    }

    fn rule(&self, tool: &str) -> Option<&'a AgentGrant> {
        self.rules
            .iter()
            .find(|rule| rule.scope_type == "tool" && rule.scope_key == tool)
    }

    /// Decide a call of this class with the rule of this exact tool.
    pub(crate) fn decide(&mut self, tool: &str, class: ActionClass) -> Effect {
        self.facts.context = Context::Tool(ToolContext {
            action_class: class,
            explicit_permission: self.rule(tool).map(AgentGrant::rule),
            ..ToolContext::default()
        });
        opencompany_authz::decide(&self.request, &self.facts).effect
    }

    /// Describe a registered tool that only its own rule decides.
    fn setting(&mut self, tool: ToolDefinition, class: ActionClass) -> ToolSetting {
        let effect = self.decide(&tool.name, class);
        ToolSetting::new(&tool.name, tool.description, class, effect)
    }
}

/// Order effects from free to refused.
pub(crate) fn strictness(effect: Effect) -> u8 {
    match effect {
        Effect::Allow => 0,
        Effect::ApprovalRequired => 1,
        Effect::Deny => 2,
    }
}

/// The most restrictive of two gates wins.
pub(crate) fn strictest(one: Effect, other: Effect) -> Effect {
    if strictness(one) < strictness(other) {
        other
    } else {
        one
    }
}

/// One tool that an admin can write a rule for.
pub(crate) struct ToolSetting {
    /// The key of its rule.
    pub id: String,
    pub name: String,
    pub description: String,
    pub class: ActionClass,
    /// The outcome of every gate that a call passes, not only of this tool's rule.
    pub effect: Effect,
}

impl ToolSetting {
    /// Write the tool's name as people would.
    pub(crate) fn new(id: &str, description: String, class: ActionClass, effect: Effect) -> Self {
        let mut name = id.replace('_', " ");
        if let Some(first) = name.get_mut(..1) {
            first.make_ascii_uppercase();
        }
        Self {
            id: id.into(),
            name,
            description,
            class,
            effect,
        }
    }
}

/// Tools that belong together on the settings page.
pub(crate) struct ToolArea {
    pub name: &'static str,
    pub description: &'static str,
    pub icon: &'static str,
    pub tools: Vec<ToolSetting>,
}

/// The three parts of the agent overview that depend on tool rules.
pub(super) struct ToolSettings {
    pub tools: Vec<Value>,
    pub groups: Vec<Value>,
    pub paths: Value,
}

/// List the tools by area with their rules and outcomes, and the paths that
/// follow from them.
pub(super) async fn tool_settings(
    scope: &WorkspaceScope,
    agent: &str,
    rules: &[AgentGrant],
) -> laravel::Result<ToolSettings> {
    let mut gate = ToolGate::new(scope, agent, rules).await?;
    let mut areas = vec![
        ToolArea {
            name: "Chat",
            description: "Read and reply in the current conversation.",
            icon: "ph:chat-circle",
            tools: chat_tool_specs()
                .map(|spec| gate.setting(spec.definition, spec.action_class))
                .into(),
        },
        ToolArea {
            name: "Memory",
            description: "Recall and save what the agent learned.",
            icon: "ph:brain",
            tools: [recall_spec(), save_spec()]
                .map(|spec| gate.setting(spec.definition, spec.action_class))
                .into(),
        },
        ToolArea {
            name: "Code",
            description: "Run scripts that call the agent's other tools.",
            icon: "ph:code",
            tools: Operation::ALL
                .map(|operation| gate.setting(operation.definition(), ActionClass::Read))
                .into(),
        },
    ];
    areas.extend(tool_areas(&mut gate)?);

    let listed: BTreeSet<_> = areas
        .iter()
        .flat_map(|area| area.tools.iter().map(|tool| tool.id.as_str()))
        .collect();
    let rest: Vec<_> = rules
        .iter()
        .filter(|rule| rule.scope_type == "tool" && !listed.contains(rule.scope_key.as_str()))
        .map(|rule| {
            let id = &rule.scope_key;
            let class = classify(id, ToolMetadata::default(), &[]);
            ToolSetting {
                id: id.clone(),
                name: id.clone(),
                description: String::new(),
                class,
                effect: gate.decide(id, class),
            }
        })
        .collect();
    if !rest.is_empty() {
        areas.push(ToolArea {
            name: "Other rules",
            description: "Stored rules for tools outside these areas.",
            icon: "ph:puzzle-piece",
            tools: rest,
        });
    }

    Ok(ToolSettings {
        tools: areas
            .iter()
            .flat_map(|area| area.tools.iter().map(|tool| decision(&gate, area, tool)))
            .collect(),
        groups: areas
            .iter()
            .map(|area| {
                json!({
                    "name": area.name, "description": area.description, "icon": area.icon,
                    "is_integration": false, "logo_url": null,
                })
            })
            .collect(),
        paths: agent_access(&mut gate)?,
    })
}

/// Keep the stored rule apart from the outcome. Without a rule the client must
/// send none back, because an explicit allow can lift an approval.
fn decision(gate: &ToolGate<'_>, area: &ToolArea, tool: &ToolSetting) -> Value {
    let rule = gate.rule(&tool.id).map(|stored| {
        let rule = stored.rule();
        let allows = rule.permission == Permission::Allow;
        json!({
            "permission": if allows { "allow" } else { "deny" },
            "requires_approval": rule.requires_approval,
        })
    });
    json!({
        "id": tool.id, "name": tool.name, "description": tool.description,
        "type": if tool.class == ActionClass::Read { "read" } else { "write" },
        "icon": area.icon, "app": area.name, "is_integration": false, "rule": rule,
        "enabled": tool.effect != Effect::Deny,
        "requires_approval": tool.effect == Effect::ApprovalRequired,
    })
}
