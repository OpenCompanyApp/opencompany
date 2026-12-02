//! Ordered policy evaluation against one application-supplied snapshot.

mod resources;
mod tools;

use chrono::DateTime;

use crate::{
    Decision, Effect, VERSION,
    facts::{
        Actor, ActorKind, ApiKey, Context, Facts, GatewayOperation, MemberRole, Request,
        ResourceKind, Workspace,
    },
    policy::{self, Capability, Role, Rule},
};

use Capability::*;

/// A rule's outcome before its trace is attached to the public decision.
struct Verdict {
    effect: Effect,
    code: &'static str,
    reason: String,
}

type Check = Result<(), Verdict>;
type RuleResult = Result<Verdict, Verdict>;

impl Verdict {
    fn new(effect: Effect, code: &'static str, reason: impl Into<String>) -> Self {
        Self {
            effect,
            code,
            reason: reason.into(),
        }
    }

    /// Records a terminal signal in the same format as PHP.
    fn mark(&self, trace: &mut Vec<String>) {
        trace.push(format!("{}:{}", self.effect.as_str(), self.code));
    }
}

fn allow(code: &'static str, reason: impl Into<String>) -> Verdict {
    Verdict::new(Effect::Allow, code, reason)
}

fn deny(code: &'static str, reason: impl Into<String>) -> Verdict {
    Verdict::new(Effect::Deny, code, reason)
}

fn approval(code: &'static str, reason: impl Into<String>) -> Verdict {
    Verdict::new(Effect::ApprovalRequired, code, reason)
}

fn mismatch(reason: &'static str) -> Verdict {
    deny("resource_type_mismatch", reason)
}

/// Decides one action using only the supplied facts. Unknown actions and
/// missing workspace/actor data return structured denials.
pub fn decide(request: &Request, facts: &Facts) -> Decision {
    let mut trace = Vec::new();
    let verdict = evaluate(request, facts, &mut trace).unwrap_or_else(|denial| denial);
    verdict.mark(&mut trace);
    Decision {
        effect: verdict.effect,
        reason_code: verdict.code,
        reason: verdict.reason,
        trace,
        policy_version: VERSION,
    }
}

/// Run the same ordered gates for an agent and for its human principal. The
/// principal request clears on_behalf_of and can never recurse again.
fn evaluate(request: &Request, facts: &Facts, trace: &mut Vec<String>) -> RuleResult {
    let action = request.action.as_str();

    // Unknown actions fail closed even when other facts are absent.
    let spec = policy::spec(action)
        .ok_or_else(|| deny("unknown_action", format!("Unknown action \"{action}\".")))?;
    trace.push(format!("action:{action}"));

    let workspace = &facts.workspace;
    if request.workspace.as_deref().filter(|id| !id.is_empty()) != Some(workspace.id.as_str()) {
        return Err(deny(
            "workspace_unknown",
            "The request names no workspace, or a different one than the facts.",
        ));
    }
    let id = request
        .actor
        .as_deref()
        .filter(|id| !id.is_empty())
        .ok_or_else(|| deny("actor_unknown", "The actor is unknown."))?;
    let actor = facts
        .actors
        .get(id)
        .ok_or_else(|| deny("actor_unknown", "The actor is unknown."))?;

    // Approval resolution checks non-human actors before its own legacy
    // workspace and capability checks, preserving callers' reason codes.
    if matches!(spec.rule, Rule::ApprovalResolve) {
        return resolve_approval(id, actor, facts);
    }
    if !belongs(id, actor, workspace) {
        return Err(deny(
            "actor_not_in_workspace",
            "The actor does not belong to this workspace.",
        ));
    }
    if facts
        .resource
        .as_ref()
        .is_some_and(|resource| resource.workspace_id.as_deref() != Some(&workspace.id))
    {
        return Err(deny(
            "workspace_boundary",
            "The resource belongs to a different workspace.",
        ));
    }
    trace.push("workspace_boundary:ok".into());

    let kind = actor.kind();
    // Self-governance is a floor violation even though these actions are human-only.
    if kind == ActorKind::Agent
        && matches!(action, "agent.update_grants" | "agent.reassign_manager")
        && facts
            .resource
            .as_ref()
            .is_some_and(|resource| resource.id == id)
    {
        return Err(deny(
            "floor_self_governance",
            "An agent can never change its own grants or manager.",
        ));
    }
    // Only the trusted document service supplies runtime folder facts. Keep
    // the historical human action table and its audit fingerprint intact.
    let governed_docs = kind == ActorKind::Agent
        && matches!(facts.context, Context::DocumentRuntime { .. })
        && matches!(
            spec.rule,
            Rule::DocumentRead
                | Rule::DocumentWrite
                | Rule::DocumentCreate
                | Rule::DocumentComment
                | Rule::DocumentCommentManage
        );
    if !spec.actors.contains(&kind) && !governed_docs {
        return Err(if kind == ActorKind::Agent {
            deny(
                "human_only_action",
                "Only a human can do this; an agent acts through governed tools.",
            )
        } else {
            deny(
                "actor_kind_not_permitted",
                format!("A {} actor cannot perform {action}.", kind.as_str()),
            )
        });
    }
    trace.push(format!("actor_kind:{}", kind.as_str()));

    let evaluation = Evaluation {
        request,
        facts,
        id,
        actor,
        role: effective_role(id, actor, workspace),
    };
    let verdict = evaluation.rule(spec.rule, trace)?;

    // The tool rule checks its own principal before consent and grants.
    if kind == ActorKind::Agent
        && !matches!(spec.rule, Rule::ToolInvoke)
        && let Some(principal) = principal_id(request)
        && let Err(denial) = intersection(&evaluation, principal, spec.actors, trace)
    {
        verdict.mark(trace);
        return Err(denial);
    }
    Ok(verdict)
}

/// Shared state for the action rule. Boundary and actor checks have passed.
struct Evaluation<'a> {
    request: &'a Request,
    facts: &'a Facts,
    id: &'a str,
    actor: &'a Actor,
    role: Option<Role>,
}

impl Evaluation<'_> {
    /// Dispatches only the registered rule. Resource rules re-check the kind
    /// before using any resource-specific facts.
    fn rule(&self, rule: Rule, trace: &mut Vec<String>) -> RuleResult {
        match rule {
            Rule::Capability(capability) => self.capability_rule(capability, trace),
            Rule::PlatformOperator => {
                if matches!(self.actor, Actor::Human(human) if human.platform_operator) {
                    Ok(allow(
                        "platform_operator",
                        "The actor is a platform operator.",
                    ))
                } else {
                    Err(deny(
                        "platform_operator_required",
                        "Platform logs and operations need a platform operator; workspace administration is not enough.",
                    ))
                }
            }
            Rule::ChannelRead
            | Rule::ChannelPost
            | Rule::ChannelJoin
            | Rule::ChannelLeave
            | Rule::ChannelManageMembers => self.channel_rule(rule, trace),
            Rule::MessageOwned => self.message_owned(trace),
            Rule::DocumentRead
            | Rule::DocumentWrite
            | Rule::DocumentCreate
            | Rule::DocumentComment
            | Rule::DocumentCommentManage => self.document_rule(rule, trace),
            Rule::AgentCreate | Rule::AgentManaged | Rule::AgentAdmin | Rule::AgentDelegate => {
                self.agent_rule(rule, trace)
            }
            Rule::ToolInvoke => self.tool_invoke(trace),
            Rule::MemberChange => self.member_change(trace),
            Rule::GatewayInvoke => self.gateway_invoke(),
            Rule::ApprovalResolve => resolve_approval(self.id, self.actor, self.facts),
        }
    }

    /// Returns a capability verdict with the same stable reason as PHP.
    fn capability_rule(&self, capability: Capability, trace: &mut Vec<String>) -> RuleResult {
        self.require(capability, trace)?;
        Ok(allow(
            "capability",
            format!("Role {} holds {}.", self.role_name(), capability.as_str()),
        ))
    }

    /// Checks the effective human role and records the capability when held.
    fn require(&self, capability: Capability, trace: &mut Vec<String>) -> Check {
        if self.has(capability) {
            trace.push(format!("capability:{}", capability.as_str()));
            Ok(())
        } else if self.role == Some(Role::Viewer) {
            Err(deny(
                "role_read_only",
                "Viewers have read-only access to this workspace.",
            ))
        } else {
            Err(deny(
                "capability_required",
                format!(
                    "This needs the {} capability, which the {} role does not hold.",
                    capability.as_str(),
                    self.role_name()
                ),
            ))
        }
    }

    fn has(&self, capability: Capability) -> bool {
        policy::has(self.role, capability)
    }

    fn role_name(&self) -> &'static str {
        self.role.map_or("actor", Role::as_str)
    }

    /// Authorizes role changes and removal, preserving the workspace owner.
    fn member_change(&self, trace: &mut Vec<String>) -> RuleResult {
        let Some(ResourceKind::Member { user_id, .. }) = self.resource_kind() else {
            return Err(mismatch("This action needs a workspace member."));
        };
        self.require(MemberManage, trace)?;
        if user_id.is_some()
            && user_id == &self.facts.workspace.owner_id
            && (self.request.action == "member.remove"
                || !matches!(
                    self.facts.context,
                    Context::MemberUpdateRole {
                        role: Some(MemberRole::Admin)
                    }
                ))
        {
            return Err(deny(
                "owner_protected",
                "The workspace owner cannot be removed or demoted.",
            ));
        }
        Ok(allow("capability", "The actor manages workspace members."))
    }

    /// Checks revocation, then explicit expiry, then operation and model
    /// scopes. Invalid dates cannot extend a credential's lifetime.
    fn gateway_invoke(&self) -> RuleResult {
        let Actor::ApiKey(ApiKey {
            revoked,
            expires_at,
            scopes,
            ..
        }) = self.actor
        else {
            return Err(deny("actor_kind_not_permitted", "An API key is required."));
        };
        if *revoked {
            return Err(deny("api_key_revoked", "This API key has been revoked."));
        }
        let expires_at = expires_at
            .as_deref()
            .filter(|value| !value.is_empty())
            .ok_or_else(|| {
                deny(
                    "api_key_expiry_required",
                    "This API key has no expiry; create a new key with an expiry.",
                )
            })?;
        let expiry = DateTime::parse_from_rfc3339(expires_at).ok();
        let now = self
            .facts
            .now
            .as_deref()
            .and_then(|now| DateTime::parse_from_rfc3339(now).ok());
        // PHP strtotime evaluates at second precision.
        if !matches!((expiry, now), (Some(expiry), Some(now)) if expiry.timestamp() > now.timestamp())
        {
            return Err(deny("api_key_expired", "This API key has expired."));
        }

        let operation = match self.facts.context {
            Context::Gateway { operation } => operation,
            _ => GatewayOperation::Unknown,
        };
        if operation == GatewayOperation::Unknown || !scopes.actions.contains(&operation) {
            return Err(deny(
                "api_key_scope_action",
                format!("This API key is not scoped for {}.", operation.as_str()),
            ));
        }

        if let Some(resource) = &self.facts.resource
            && matches!(resource.kind, ResourceKind::AiModel)
            && !scopes
                .models
                .iter()
                .any(|model| model == "*" || model == &resource.id)
        {
            return Err(deny(
                "api_key_scope_model",
                "This API key is not scoped for this model.",
            ));
        }
        Ok(allow(
            "api_key_scoped",
            "The key is live and scoped for this call.",
        ))
    }

    fn resource_kind(&self) -> Option<&ResourceKind> {
        self.facts.resource.as_ref().map(|resource| &resource.kind)
    }
}

/// Retains approval resolution's legacy order, including orphaned rows
/// and self-approval. Only a human with approval.resolve may resolve a request.
fn resolve_approval(id: &str, actor: &Actor, facts: &Facts) -> RuleResult {
    if !matches!(actor, Actor::Human(_)) {
        return Err(deny(
            "approval_agent_cannot_resolve",
            "Agents cannot approve or reject approval requests.",
        ));
    }
    let approval = facts
        .resource
        .as_ref()
        .and_then(|resource| match &resource.kind {
            ResourceKind::Approval { requester_id } => resource
                .workspace_id
                .as_deref()
                .map(|workspace| (workspace, requester_id)),
            _ => None,
        });
    let (workspace, requester) = approval.ok_or_else(|| {
        deny(
            "approval_workspace_unknown",
            "This approval is not linked to a workspace and cannot be resolved.",
        )
    })?;
    if workspace != facts.workspace.id {
        return Err(deny(
            "workspace_boundary",
            "The approval belongs to a different workspace.",
        ));
    }
    if requester.as_deref() == Some(id) {
        return Err(deny(
            "approval_self_resolution_forbidden",
            "You cannot resolve an approval you requested yourself.",
        ));
    }
    if !policy::has(effective_role(id, actor, &facts.workspace), ApprovalResolve) {
        return Err(deny(
            "approval_role_required",
            "Only workspace admins and approvers can resolve approval requests.",
        ));
    }
    Ok(allow(
        "approval_resolver",
        "The responder may resolve this approval.",
    ))
}

/// Checks the human's workspace membership and, when applicable, the same
/// action. A denial for the agent never reaches this step.
fn intersection(
    evaluation: &Evaluation<'_>,
    principal: &str,
    allowed: &[ActorKind],
    trace: &mut Vec<String>,
) -> Check {
    let facts = evaluation.facts;
    let human = human_principal(principal, facts, principal)?;
    if !allowed.contains(&ActorKind::Human) {
        trace.push("on_behalf_of:member".into());
        return Ok(());
    }

    let request = Request {
        actor: Some(principal.into()),
        on_behalf_of: None,
        ..evaluation.request.clone()
    };
    let principal_verdict = evaluate(&request, facts, &mut Vec::new()).map_err(|denial| {
        let name = human.name().unwrap_or(principal);
        deny(
            "on_behalf_of_denied",
            format!(
                "Acting on behalf of {name}, who may not do this ({}).",
                denial.code
            ),
        )
    })?;
    if principal_verdict.effect == Effect::ApprovalRequired {
        // The current human rules have no approval outcome. Preserve the
        // restrictive answer if one is introduced.
        return Err(principal_verdict);
    }
    trace.push("on_behalf_of:ok".into());
    Ok(())
}

/// Resolve a current human principal and name them if their membership fails.
fn human_principal<'a>(
    id: &str,
    facts: &'a Facts,
    missing_name: &str,
) -> Result<&'a Actor, Verdict> {
    let actor = facts.actors.get(id);
    if let Some(actor @ Actor::Human(_)) = actor
        && belongs(id, actor, &facts.workspace)
    {
        return Ok(actor);
    }
    let name = actor.map_or(missing_name, |actor| actor.name().unwrap_or(id));
    Err(deny(
        "on_behalf_of_not_member",
        format!("Acting on behalf of {name}, who is no longer a member of this workspace."),
    ))
}

fn principal_id(request: &Request) -> Option<&str> {
    request.on_behalf_of.as_deref().filter(|id| !id.is_empty())
}

/// Checks membership independently of any effective role or capability.
fn belongs(id: &str, actor: &Actor, workspace: &Workspace) -> bool {
    match actor {
        Actor::Human(human) => {
            human.workspace_role.is_some() || workspace.owner_id.as_deref() == Some(id)
        }
        Actor::Agent(agent) => agent.workspace_id.as_deref() == Some(workspace.id.as_str()),
        Actor::ApiKey(key) => key.workspace_id == workspace.id,
        Actor::Unknown => false,
    }
}

/// Derives owner only for humans. Unknown stored roles hold no capabilities.
fn effective_role(id: &str, actor: &Actor, workspace: &Workspace) -> Option<Role> {
    let Actor::Human(human) = actor else {
        return None;
    };
    if workspace.owner_id.as_deref() == Some(id) {
        return Some(Role::Owner);
    }
    human.workspace_role.and_then(Role::from_member)
}
