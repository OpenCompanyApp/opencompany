//! What one agent can do with each mount, for the agent's settings page. The
//! mounts come from the registry that runs use, and the policy engine decides
//! on the same grants and preset. Access to a single document, folder or
//! channel still depends on the path and on the person a run acts for.

use std::collections::BTreeSet;

use opencompany_authz::{Effect, policy::ActionClass};
use serde_json::{Value, json};

use super::{
    direct,
    mounts::{Reach, ReachWrite},
    tools::data_mounts,
};
use crate::domains::{
    agents::tools::{ToolArea, ToolGate, ToolSetting, strictest, strictness},
    code_mode::catalog::php_definition,
};

/// Describe the agent's paths under its current grants. This never grants
/// anything: each call is checked again when it runs.
pub(crate) fn agent_access(gate: &mut ToolGate<'_>) -> laravel::Result<Value> {
    // The shell and the direct read tool open the same paths.
    let read = ["vfs_exec", "vfs_read"]
        .map(|tool| gate.decide(tool, ActionClass::Read))
        .into_iter()
        .min_by_key(|effect| strictness(*effect))
        .unwrap_or(Effect::Deny);
    let rows = data_mounts()?
        .reaches()
        .map(|(path, reach)| {
            let writes = reach
                .writes
                .iter()
                .map(|write| (write.action, write_effect(gate, write)));
            let actions = std::iter::once(("read", read)).chain(writes).collect();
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

/// Group every tool whose rule applies to a path: first the shared tools, then
/// the own tools of each area in the order of [`agent_access`]. Both use the
/// same decisions, so the two lists on the page cannot disagree.
pub(crate) fn tool_areas(gate: &mut ToolGate<'_>) -> laravel::Result<Vec<ToolArea>> {
    let mut listed = BTreeSet::new();
    let mut shared = Vec::new();
    for (name, description, _) in direct::descriptors()? {
        let class = direct::action_class(name);
        let own = gate.decide(name, class);
        let effect = if class == ActionClass::Read {
            own
        } else {
            strictest(own, gate.decide("vfs_write", class))
        };
        listed.insert(name);
        shared.push(ToolSetting {
            id: name.into(),
            name: name.into(),
            description: description.into(),
            class,
            effect,
        });
    }
    let mut areas = vec![ToolArea {
        name: "Shared tools",
        description: "They open and change every path below. A write also needs the tool of its area.",
        icon: "ph:terminal-window",
        tools: shared,
    }];
    for (path, reach) in data_mounts()?.reaches() {
        let mut tools = Vec::new();
        for name in reach.reads {
            listed.insert(name);
            let description =
                php_definition(name).map_or_else(|| checked("read", path), |tool| tool.description);
            let effect = gate.decide(name, ActionClass::Read);
            tools.push(ToolSetting::new(
                name,
                description,
                ActionClass::Read,
                effect,
            ));
        }
        for write in &reach.writes {
            for name in [write.gate, write.tool] {
                if listed.insert(name) {
                    let effect = write_effect(gate, write);
                    let description = checked(write.action, path);
                    tools.push(ToolSetting::new(name, description, write.class, effect));
                }
            }
        }
        if !tools.is_empty() {
            areas.push(ToolArea {
                name: reach.label,
                description: reach.scope,
                icon: icon(path),
                tools,
            });
        }
    }
    Ok(areas)
}

/// The gate and the area's own tool must both agree to a write.
fn write_effect(gate: &mut ToolGate<'_>, write: &ReachWrite) -> Effect {
    strictest(
        gate.decide(write.gate, write.class),
        gate.decide(write.tool, ActionClass::ReversibleEdit),
    )
}

fn checked(action: &str, path: &str) -> String {
    format!("Checked when the agent {action}s something under {path}.")
}

fn icon(path: &str) -> &'static str {
    match path {
        "/agents" => "ph:robot",
        "/docs" => "ph:file-text",
        "/lists" => "ph:list-checks",
        "/routines" => "ph:clock-counter-clockwise",
        "/tables" => "ph:table",
        _ => "ph:folder-open",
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

#[cfg(test)]
mod tests {
    use super::{BTreeSet, data_mounts};

    /// A tool that a run registers but no area names would be missing from
    /// the settings page, where nobody could set or see a rule for it.
    #[test]
    fn every_capability_adapter_belongs_to_an_area() {
        let areas: BTreeSet<_> = data_mounts()
            .unwrap()
            .reaches()
            .flat_map(|(_, reach)| {
                let writes = reach.writes.iter().map(|write| write.tool);
                reach
                    .reads
                    .iter()
                    .copied()
                    .chain(writes)
                    .collect::<Vec<_>>()
            })
            .collect();
        for name in super::super::php_tools::NAMES {
            assert!(areas.contains(name), "{name} belongs to no area");
        }
    }
}
