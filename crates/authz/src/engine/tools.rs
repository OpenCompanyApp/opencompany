//! Agent management, delegation and the tool approval pipeline.

use super::{
    Evaluation, RuleResult, allow, approval, deny, effective_role, human_principal, mismatch,
    principal_id,
};
use crate::{
    Effect,
    facts::{Actor, Agent, Context, Permission, Resource, ResourceKind},
    policy::{ActionClass, Capability::*, Role, Rule, preset_gate},
};

impl Evaluation<'_> {
    /// Creation checks requested ownership. Existing-agent mutations require
    /// a direct manager or an administrator, depending on the action.
    pub(super) fn agent_rule(&self, rule: Rule, trace: &mut Vec<String>) -> RuleResult {
        if matches!(rule, Rule::AgentCreate) {
            self.require(AgentCreate, trace)?;
            let Context::AgentCreate { manager_id } = &self.facts.context else {
                return Err(deny(
                    "context_required",
                    "Agent creation needs its requested manager facts.",
                ));
            };
            if manager_id.as_deref().is_some_and(|id| id != self.id) && !self.has(AgentManage) {
                return Err(deny(
                    "agent_manager_assignment_requires_admin",
                    "Only an admin can create an agent managed by someone else.",
                ));
            }
            return Ok(allow("agent_create", "The actor may create agents."));
        }
        let Some(Resource {
            id,
            kind: ResourceKind::Agent { manager_id },
            ..
        }) = &self.facts.resource
        else {
            let reason = if matches!(rule, Rule::AgentDelegate) {
                "Delegation needs a target agent."
            } else {
                "This action needs an agent."
            };
            return Err(mismatch(reason));
        };

        match rule {
            Rule::AgentAdmin => self.capability_rule(
                if self.request.action == "agent.update_grants" {
                    AgentGrants
                } else {
                    AgentManage
                },
                trace,
            ),
            Rule::AgentManaged => {
                let access = if self.request.action == "agent.read_identity" {
                    WorkspaceRead
                } else {
                    WorkspaceWrite
                };
                self.require(access, trace)?;
                self.agent_manager(manager_id.as_slice())
            }
            Rule::AgentDelegate => self.delegate(id, manager_id.as_deref()),
            _ => Err(deny("unknown_action", "This is not an agent action.")),
        }
    }

    /// Admins manage every agent, and a member manages the agents assigned to
    /// them. Agent profiles and system documents share this check.
    pub(super) fn agent_manager(&self, managers: &[String]) -> RuleResult {
        if self.has(AgentManage) {
            return Ok(allow(
                "agent_manage_capability",
                format!("Role {} manages every agent.", self.role_name()),
            ));
        }
        if managers.iter().any(|manager| manager == self.id) {
            return Ok(allow("agent_manager", "The actor manages this agent."));
        }
        Err(deny(
            "agent_manager_required",
            "Only this agent's manager or a workspace admin can do this.",
        ))
    }

    /// The manager chain comes before target or wildcard contact rules.
    /// Outside the chain, creating work for a peer defaults to approval.
    fn delegate(&self, target: &str, target_manager: Option<&str>) -> RuleResult {
        let Actor::Agent(Agent {
            manager_id,
            contact_rules,
            ..
        }) = self.actor
        else {
            return Err(deny("actor_kind_not_permitted", "An agent is required."));
        };
        if self.id == target {
            return Err(deny(
                "agent_delegate_self",
                "An agent cannot delegate to itself.",
            ));
        }
        if manager_id.as_deref() == Some(target) || target_manager == Some(self.id) {
            return Ok(allow(
                "agent_manager_chain",
                "Agents may always reach their manager and direct reports.",
            ));
        }
        if let Some(rule) = contact_rules.get(target).or_else(|| contact_rules.get("*")) {
            if rule.permission == Permission::Deny {
                return Err(deny(
                    "agent_contact_denied",
                    "An admin rule denies contacting this agent.",
                ));
            }
            if rule.requires_approval {
                return Ok(approval(
                    "agent_contact_rule_requires_approval",
                    "An admin rule requires approval to contact this agent.",
                ));
            }
            return Ok(allow(
                "agent_contact_rule",
                "An admin rule allows contacting this agent.",
            ));
        }
        Ok(approval(
            "agent_contact_peer_requires_approval",
            "Contacting a peer outside the manager chain needs approval.",
        ))
    }

    /// Applies the tool-specific gate. Principal and trigger checks must run
    /// before grants or a preset can authorize any side effect.
    pub(super) fn tool_invoke(&self, trace: &mut Vec<String>) -> RuleResult {
        let Context::Tool(tool) = &self.facts.context else {
            return Err(deny(
                "context_required",
                "Tool invocation needs resolved tool policy facts.",
            ));
        };
        let class = tool.action_class;
        trace.push(format!("action_class:{}", class.as_str()));

        // Explicit deny wins over everything, even the floor reason code.
        if tool
            .explicit_permission
            .is_some_and(|rule| rule.permission == Permission::Deny)
        {
            return Err(deny(
                "tool_explicitly_denied",
                "An admin rule denies this tool for this agent.",
            ));
        }
        if class == ActionClass::Floor {
            return Err(deny(
                "floor",
                "This action is on the hard-deny floor; only a human can do it.",
            ));
        }
        if tool.approval_exempt {
            return Ok(allow(
                "tool_control_flow_exempt",
                "Control-flow tools never need approval.",
            ));
        }

        if let Some(id) = principal_id(self.request) {
            let human = human_principal(id, self.facts, "the requester")?;
            if matches!(
                class,
                ActionClass::Governance | ActionClass::ExposureWidening
            ) && !effective_role(id, human, &self.facts.workspace).is_some_and(Role::is_admin)
            {
                let name = human.name().unwrap_or(id);
                return Err(deny(
                    "on_behalf_of_requires_admin",
                    format!(
                        "Acting on behalf of {name}, who is not a workspace admin and cannot authorize this {} action.",
                        class.as_str()
                    ),
                ));
            }
            trace.push("on_behalf_of:ok".into());
        }

        // A trigger never authorizes an external action, even with a grant.
        if class.is_external() && tool.trigger_started {
            return Ok(approval(
                "trigger_is_not_consent",
                "A trigger is never consent: external actions in trigger-started runs always ask.",
            ));
        }
        let always_allowed = class.permits_always_exception();
        if tool.grant.scoped || (always_allowed && tool.grant.always) {
            return Ok(allow(
                "policy_grant",
                "A scoped exception covers this call.",
            ));
        }

        if let Some(rule) = tool.explicit_permission {
            if rule.requires_approval {
                return Ok(approval(
                    "agent_rule_requires_approval",
                    "An admin rule requires approval for this tool.",
                ));
            }
            if always_allowed {
                return Ok(allow(
                    "agent_rule_allows",
                    "An admin rule allows this tool without approval.",
                ));
            }
        }

        let preset = self.facts.workspace.preset;
        let gate = preset_gate(class, preset);
        let preset = preset.as_str();
        let class = class.as_str();
        let gate_name = if gate == Effect::ApprovalRequired {
            "approval"
        } else {
            gate.as_str()
        };
        trace.push(format!("preset:{preset}:{gate_name}"));
        match gate {
            Effect::Deny => Err(deny(
                "preset_deny",
                format!("The {preset} preset denies {class} actions."),
            )),
            Effect::Allow => Ok(allow(
                "preset_allows",
                format!("The {preset} preset allows {class} actions."),
            )),
            Effect::ApprovalRequired => Ok(approval(
                "preset_requires_approval",
                format!("The {preset} preset asks before {class} actions."),
            )),
        }
    }
}
