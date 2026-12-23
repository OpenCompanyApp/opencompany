//! Runtime tool registration and the shared execution contract for model calls
//! and VFS commands. A registry is assembled for one workspace and never cached
//! across tenants.

use std::{collections::BTreeMap, sync::Arc, time::Duration};

use async_trait::async_trait;
use laravel::{crypt::Encrypter, str::Uuid, time::Timestamp};
use opencompany_ai::{ToolCall, ToolDefinition, ToolResult};
use opencompany_authz::{
    Decision, Effect, Request,
    facts::{Context, ToolContext as PolicyContext},
    policy::{ActionClass, ToolMetadata, classify},
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::time::{self, MissedTickBehavior};

use crate::{
    http::auth::runtime_facts,
    models::{
        runtime::{self, AgentRun, Claim, Lease, ToolPosition},
        workspace_admin::grants,
        workspace_scope::WorkspaceScope,
    },
};

/// Run-level limits passed to tools and enforced by the caller.
#[derive(Clone, Copy, Debug)]
pub struct RunBudgets {
    /// Model turns. A run that uses them all gets one more turn to report back.
    pub max_steps: u32,
    /// Tool calls across all turns.
    pub max_tool_calls: u32,
    pub max_output_tokens: u32,
    pub max_delegation_depth: u16,
}

/// Trusted source of a registered tool. External declarations never get to
/// select the built-in source or replace a registered name.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ToolSource {
    BuiltIn,
    Mcp,
    Connection,
}

/// Descriptor pinned in the registry. Provider-visible metadata excludes policy.
pub struct ToolSpec {
    pub definition: ToolDefinition,
    pub action_class: ActionClass,
    pub source: ToolSource,
    pub model_visible: bool,
    /// External tools include the connection and pinned definition revision
    /// here. Calls with a different account must have a different revision.
    pub definition_revision: Option<String>,
}

/// Inputs built by the runtime from the persisted run and its lease. The
/// effective human is carried separately from the agent executing the call.
#[derive(Clone, Copy)]
pub struct ToolContext<'a> {
    pub run: &'a AgentRun,
    pub scope: &'a WorkspaceScope,
    pub on_behalf_of: Option<&'a str>,
    pub budgets: RunBudgets,
    pub approval: &'a dyn ApprovalHook,
    lease: Lease,
    approved: bool,
    review_required: bool,
    grant_authorized: bool,
    authorized_class: ActionClass,
    audit_surface: &'static str,
    pub(crate) staged_vfs: Option<&'a crate::domains::vfs::CodeStage>,
}

impl<'a> ToolContext<'a> {
    /// Bind an admitted run to its tool context, deriving the effective
    /// human from the persisted run. Invocation still rechecks the lease
    /// and workspace before authorizing any operation.
    pub fn for_run(
        run: &'a AgentRun,
        scope: &'a WorkspaceScope,
        lease: Lease,
        budgets: RunBudgets,
        approval: &'a dyn ApprovalHook,
    ) -> Self {
        Self {
            run,
            scope,
            lease,
            budgets,
            approval,
            on_behalf_of: run.on_behalf_of_user_id.as_deref(),
            approved: false,
            review_required: false,
            grant_authorized: false,
            authorized_class: ActionClass::Unknown,
            audit_surface: "tool",
            staged_vfs: None,
        }
    }

    /// Bind an admitted computer bridge call to the same guarded run. API
    /// arguments cannot select this trusted VFS audit origin.
    pub fn with_computer_origin(mut self) -> Self {
        self.audit_surface = "computer";
        self
    }

    pub(crate) fn audit_surface(&self) -> &'static str {
        self.audit_surface
    }

    pub(super) fn lease(&self) -> Lease {
        self.lease
    }

    /// The guard resolved a human decision for this exact invocation.
    pub(crate) fn human_approved(&self) -> bool {
        self.approved
    }

    /// Preflight authorized this exact claim through a scoped exception.
    /// A one-time grant is already consumed by the time the tool publishes.
    pub(crate) fn grant_authorized(&self) -> bool {
        self.grant_authorized
    }

    /// Approval that the guard deferred until private writes can be reviewed.
    pub(crate) fn review_required(&self) -> bool {
        self.review_required
    }

    /// Action class evaluated by the guard for this exact invocation.
    pub(crate) fn authorized_class(&self) -> ActionClass {
        self.authorized_class
    }

    /// Compute the child lineage before a delegation tool creates a task.
    pub async fn check_delegation(&self, agent: &str) -> laravel::Result<runtime::Delegation> {
        runtime::check_delegation(
            self.scope,
            self.run,
            agent,
            self.budgets.max_delegation_depth,
        )
        .await
    }

    /// Cooperative checkpoint for long-running tool implementations. Check
    /// this before an external side effect, and stop if ownership was lost.
    pub async fn checkpoint(&self) -> laravel::Result<bool> {
        runtime::checkpoint(self.scope, self.lease).await
    }
}

/// The one tool contract. Only the registry's guarded invocation enters
/// this implementation. Errors are treated as uncertain side effects.
#[async_trait]
pub trait Tool: Send + Sync {
    fn spec(&self) -> ToolSpec;
    /// Optional second gate for a composite tool, evaluated before claiming the
    /// invocation. Its name and class come from trusted tool code.
    fn composed_policy(&self, _arguments: &Value) -> Option<ComposedPolicy> {
        None
    }

    /// Allow a trusted publisher to prepare a private change set before
    /// asking a human. Hard denies still stop the call before staging.
    fn stages_approval(&self, _arguments: &Value) -> bool {
        false
    }

    /// Record a rejection or approval pause before any tool effects are claimed.
    async fn gate_audit(
        &self,
        _: &ToolContext<'_>,
        _: &ToolCall,
        _: GateNotice,
    ) -> laravel::Result<()> {
        Ok(())
    }

    /// Only tools with a private VFS mount adapter can stage Code Mode writes.
    fn stages_code_writes(&self) -> bool {
        false
    }

    async fn execute(&self, context: &ToolContext<'_>, arguments: Value) -> laravel::Result<Value>;

    /// Entry point for tools that compose registered operations. Ordinary tools
    /// execute without receiving registry internals.
    async fn execute_registered(
        &self,
        context: &ToolContext<'_>,
        arguments: Value,
        _: RegistryCall<'_>,
    ) -> laravel::Result<Value> {
        self.execute(context, arguments).await
    }
}

/// Runtime-owned evidence of a rejected or parked tool invocation.
pub enum GateNotice {
    Denied(&'static str),
    Pending(Uuid),
}

/// Trusted procedure outcomes that park the original provider slot.
#[derive(Debug)]
pub(crate) enum ParkedTool {
    NestedShell(Uuid),
    ChangeSet(Uuid),
}

impl std::fmt::Display for ParkedTool {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        out.write_str("The tool is waiting for approval.")
    }
}

impl std::error::Error for ParkedTool {}

/// Authority to discover and invoke other registered tools under the current
/// run. Nested calls still traverse the registry's normal guard.
pub struct RegistryCall<'a> {
    registry: &'a ToolRegistry,
    guard: &'a ToolGuard<'a>,
    parent: &'a CallSlot,
    position: &'a ToolPosition<'a>,
    pin: &'a CallPin,
    claim: Uuid,
    stages_approval: bool,
}

impl RegistryCall<'_> {
    /// Only a provider call or standalone shell callback can park a set.
    pub(crate) fn can_stage_approval(&self) -> bool {
        self.stages_approval
    }

    /// The authorized preflight deferred consent until the set is staged.
    pub(crate) fn review_required(&self) -> bool {
        self.guard.context.review_required
    }

    /// Persist the exact staged batch and release its execution claim in
    /// one transition. A resumed invocation can only publish this batch.
    pub(crate) async fn park_change_set(&self, review: Value) -> laravel::Result<Uuid> {
        let context = self.guard.context;
        if !self.stages_approval || context.human_approved() {
            return Err(laravel::Error::msg(
                "Cannot park a change set in this slot.",
            ));
        }
        context
            .scope
            .serialize(async || {
                let row = runtime::request_approval(
                    context.scope,
                    context.lease,
                    *self.position,
                    self.pin,
                    Some(review),
                )
                .await?
                .ok_or_else(|| laravel::Error::msg("Could not request change-set approval."))?;
                if !runtime::release_parked_tool(
                    context.scope,
                    context.lease,
                    self.claim,
                    self.position,
                )
                .await?
                {
                    return Err(laravel::Error::msg("VFS run ownership was lost."));
                }
                Ok(Uuid::parse_str(&row.id)?)
            })
            .await
    }

    /// Load only a decision accepted by normal preflight at this exact slot.
    pub(crate) async fn approved_change_set(
        &self,
    ) -> laravel::Result<Option<runtime::RuntimeApproval>> {
        let context = self.guard.context;
        if !self.stages_approval || !context.human_approved() {
            return Ok(None);
        }
        Ok(
            runtime::approval_for_position(context.scope, context.run.id, self.position)
                .await?
                .filter(|row| row.status == "approved" && row.change_set().is_some()),
        )
    }

    /// Enumerate the effective tool catalog, checking current permission for
    /// each entry. Explicitly denied tools leave no discoverable entry.
    pub(crate) async fn discover(&self) -> laravel::Result<Vec<ToolDefinition>> {
        let context = self.guard.context;
        let agent = context
            .run
            .agent_id
            .as_deref()
            .ok_or_else(|| laravel::abort(404))?;
        let mut facts = Box::pin(runtime_facts(context.scope, agent, context.on_behalf_of)).await?;
        let request = Request {
            workspace: Some(context.scope.id().to_string()),
            actor: Some(agent.into()),
            on_behalf_of: context.on_behalf_of.map(str::to_owned),
            action: "tool.invoke".into(),
        };
        let mut visible = Vec::new();
        for entry in self.registry.entries.values() {
            let name = &entry.spec.definition.name;
            let call = ToolCall {
                id: String::new(),
                name: name.clone(),
                arguments: json!({}),
                signature: None,
            };
            let mut tool = self
                .guard
                .policy
                .context(context, &entry.spec, &call)
                .await?;
            tool.action_class = entry.spec.action_class;
            tool.explicit_permission =
                Box::pin(runtime::tool_permission(context.scope, agent, name)).await?;
            tool.approval_exempt = false;
            tool.trigger_started |= matches!(
                context.run.kind.as_str(),
                "routine_agent" | "routine_script"
            );
            facts.context = Context::Tool(tool);
            // Discovery has no arguments to match an exact live grant. Keep
            // approvalable tools visible and let preflight decide the call.
            if opencompany_authz::decide(&request, &facts).effect != Effect::Deny {
                visible.push(entry.spec.definition.clone());
            }
        }
        Ok(visible)
    }

    /// Shell callbacks can run immediately only when their trusted descriptor
    /// declares a read. Mutation callbacks need a staging adapter.
    pub(crate) fn read_only(&self, name: &str) -> bool {
        self.registry
            .entries
            .get(name)
            .is_some_and(|entry| entry.spec.action_class == ActionClass::Read)
    }

    /// Invoke a callback under the original run, through the ordinary
    /// registry preflight and durable execution claim. Each guest restart
    /// uses the same slot and cannot repeat a claimed effect.
    pub(crate) async fn invoke_code(
        &self,
        index: i32,
        mut call: ToolCall,
        stage: &crate::domains::vfs::CodeStage,
    ) -> laravel::Result<Invocation> {
        if !matches!(self.parent.surface, Surface::Provider)
            || !(1..=50).contains(&index)
            || call.name.starts_with("code_")
        {
            return Ok(rejected(
                &call,
                "The capability cannot run inside Code Mode.",
            ));
        }
        let sequence = self
            .parent
            .sequence
            .checked_mul(64)
            .and_then(|base| base.checked_add(index))
            .ok_or_else(|| {
                laravel::Error::msg("Code Mode callback sequence exceeded its limit.")
            })?;
        let context = ToolContext {
            staged_vfs: Some(stage),
            ..*self.guard.context
        };
        let guard = ToolGuard {
            context: &context,
            ..*self.guard
        };
        call.id = format!("code-{}-{sequence}", context.run.id);
        Box::pin(self.registry.invoke_inner(
            &guard,
            CallSlot {
                surface: Surface::Code,
                sequence,
            },
            &call,
            false,
        ))
        .await
    }

    /// The stable identity of the outer provider claim, independent of the
    /// engine process identifier and bound to this run and tool position.
    pub(crate) fn code_execution_id(&self) -> String {
        format!(
            "code-{}-{}",
            self.guard.context.run.id, self.parent.sequence
        )
    }

    /// Combine the shell-local index with the provider slot. The run ID
    /// keeps persisted task-step IDs unique across runs of the same task.
    pub(crate) async fn invoke(
        &self,
        index: i32,
        call: &mut ToolCall,
        can_park: bool,
    ) -> laravel::Result<Invocation> {
        const SLOTS: i32 = 4096;
        if self.parent.surface.as_str() != Surface::Provider.as_str()
            || !(1..SLOTS).contains(&index)
            || call.name == "vfs_exec"
        {
            return Ok(rejected(
                call,
                "The VFS command is unavailable for this invocation.",
            ));
        }
        let sequence = self
            .parent
            .sequence
            .checked_mul(SLOTS)
            .and_then(|base| base.checked_add(index))
            .ok_or_else(|| laravel::Error::msg("VFS tool sequence exceeded its limit."))?;
        call.id = format!("vfs-{}-{sequence}", self.guard.context.run.id);
        Box::pin(self.registry.invoke_inner(
            self.guard,
            CallSlot {
                surface: Surface::Vfs,
                sequence,
            },
            call,
            can_park,
        ))
        .await
    }
}

/// An additional permission required by a composite tool's arguments.
#[derive(Clone, Copy)]
pub struct ComposedPolicy {
    pub name: &'static str,
    pub class: ActionClass,
    pub preview: bool,
}

/// Supply additional trusted tool context, such as trigger provenance.
/// The registry independently resolves the workspace, principals and stored
/// tool rule. Tool implementations also enforce access to affected resources.
#[async_trait]
pub trait ToolPolicy: Send + Sync {
    async fn context(
        &self,
        context: &ToolContext<'_>,
        spec: &ToolSpec,
        call: &ToolCall,
    ) -> laravel::Result<PolicyContext>;
}

/// Outcome of consulting the human-approval service for one exact step.
pub enum Approval {
    Pending(Uuid),
    Approved,
    Denied,
}

/// Consult or create the approval for this run, position and pinned call.
/// Approved is reserved for an authority-checked human decision. Tool output
/// and model arguments never establish this state. Called during the workspace
/// transition, so implementations may read and write persistence only.
#[async_trait]
pub trait ApprovalHook: Send + Sync {
    async fn resolve(
        &self,
        context: &ToolContext<'_>,
        call: &ToolCall,
        position: &ToolPosition<'_>,
        pin: &CallPin,
        decision: &Decision,
    ) -> laravel::Result<Approval>;
}

/// A successful provider-facing result, a parked step, or a fenced run.
pub enum Invocation {
    Result(ToolResult),
    Parked(Uuid),
    Inactive,
}

/// The slots of different runtime surfaces have separate sequence spaces.
#[derive(Clone, Copy)]
pub enum Surface {
    Provider,
    Vfs,
    Script,
    Code,
}

impl Surface {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Provider => "provider",
            Self::Vfs => "vfs",
            Self::Script => "script",
            Self::Code => "code",
        }
    }
}

/// A call's stable order within the logical run.
pub struct CallSlot {
    pub surface: Surface,
    pub sequence: i32,
}

pub use crate::models::runtime::CallPin;

impl CallPin {
    /// Retain the step signature format for existing journal replays.
    fn for_call(
        context: &ToolContext<'_>,
        position: &ToolPosition<'_>,
        class: ActionClass,
        composed: Option<ComposedPolicy>,
    ) -> Self {
        let binding = json!([
            position.signature,
            position.surface,
            context.run.channel_id,
            context.on_behalf_of,
            composed.map(|policy| (policy.name, policy.class, policy.preview)),
        ]);
        Self {
            tool: position.name.into(),
            action_class: class,
            digest: hex::encode(Sha256::digest(binding.to_string().as_bytes())),
        }
    }
}

enum Preflight {
    Claim {
        claim: Claim,
        human_approved: bool,
        review_required: bool,
        grant_authorized: bool,
        authorized_class: ActionClass,
    },
    Return(Invocation),
}

struct PreflightPolicy<'a> {
    executable: &'a dyn Tool,
    tool: PolicyContext,
    composed: Option<ComposedPolicy>,
    can_park: bool,
    stages_approval: bool,
    code_callback: bool,
    stageable: bool,
    code_mutation: bool,
}

struct Entry {
    spec: ToolSpec,
    executable: Arc<dyn Tool>,
    validator: jsonschema::Validator,
}

/// One workspace's tools, discoverable through provider definitions or VFS.
/// Registration never silently shadows a tool from any source.
pub struct ToolRegistry {
    scope: WorkspaceScope,
    entries: BTreeMap<String, Entry>,
    install_floor: Vec<String>,
}

impl ToolRegistry {
    /// Start a registry before loading built-ins, MCP or connection actions.
    pub fn new(scope: WorkspaceScope) -> Self {
        Self {
            scope,
            entries: BTreeMap::new(),
            install_floor: Vec::new(),
        }
    }

    /// Bind installation-owned floor entries before loading tool definitions.
    pub fn with_install_floor(scope: WorkspaceScope, names: Vec<String>) -> Self {
        Self {
            install_floor: names,
            ..Self::new(scope)
        }
    }

    /// Register a stable name and compile its schema once. Network retrieval of
    /// schema references is disabled by the dependency configuration.
    pub fn register(&mut self, executable: Arc<dyn Tool>) -> laravel::Result<()> {
        let mut spec = executable.spec();
        let name = &spec.definition.name;
        if name.is_empty()
            || name.len() > 64
            || !name
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
            || self.entries.contains_key(name)
            || spec.action_class == ActionClass::Unknown
            || (spec.source != ToolSource::BuiltIn
                && spec
                    .definition_revision
                    .as_ref()
                    .is_none_or(String::is_empty))
        {
            return Err(laravel::Error::msg("Invalid or duplicate tool definition."));
        }
        let declared = if spec.source == ToolSource::Mcp {
            ActionClass::ExternalSend
        } else {
            spec.action_class
        };
        spec.action_class = classify(
            name,
            ToolMetadata {
                declared_class: Some(declared),
                read_only: false,
            },
            &self.install_floor,
        );
        let validator = jsonschema::validator_for(&spec.definition.parameters)
            .map_err(|_| laravel::Error::msg("Invalid tool argument schema."))?;
        self.entries.insert(
            name.clone(),
            Entry {
                spec,
                executable,
                validator,
            },
        );
        Ok(())
    }

    /// List the names and descriptions used to expose VFS command entries.
    pub fn definitions(&self) -> impl Iterator<Item = &ToolDefinition> {
        self.entries.values().map(|entry| &entry.spec.definition)
    }

    /// List the subset enabled for direct model invocation.
    pub fn model_definitions(&self) -> Vec<ToolDefinition> {
        self.entries
            .values()
            .filter(|entry| entry.spec.model_visible)
            .map(|entry| entry.spec.definition.clone())
            .collect()
    }

    /// Validate, authorize, claim, and execute a single tool in that order.
    /// Replays use encrypted results and perform no side effects.
    pub async fn invoke(
        &self,
        guard: &ToolGuard<'_>,
        slot: CallSlot,
        call: &ToolCall,
    ) -> laravel::Result<Invocation> {
        self.invoke_inner(guard, slot, call, false).await
    }

    async fn invoke_inner(
        &self,
        guard: &ToolGuard<'_>,
        slot: CallSlot,
        call: &ToolCall,
        can_park: bool,
    ) -> laravel::Result<Invocation> {
        let context = guard.context;
        if context.run.workspace_id != context.scope.id()
            || self.scope != *context.scope
            || context.run.id != guard.lease.run_id()
            || !runtime::checkpoint(context.scope, guard.lease).await?
        {
            return Ok(Invocation::Inactive);
        }
        if slot.sequence <= 0 || call.id.is_empty() || call.id.len() > 255 {
            return Ok(rejected(call, "Invalid tool call identity."));
        }
        let Some(entry) = self.entries.get(&call.name) else {
            return Ok(rejected(call, "Unknown tool."));
        };
        if matches!(slot.surface, Surface::Provider) && !entry.spec.model_visible {
            return Ok(rejected(
                call,
                "Tool is available through the VFS command surface.",
            ));
        }
        if !call.arguments.is_object() || !entry.validator.is_valid(&call.arguments) {
            return Ok(rejected(call, "Input does not match the tool schema."));
        }
        let composed = entry
            .executable
            .composed_policy(&call.arguments)
            .map(|mut policy| {
                policy.class = classify(
                    policy.name,
                    ToolMetadata {
                        declared_class: Some(policy.class),
                        read_only: false,
                    },
                    &self.install_floor,
                );
                policy
            });
        // Routine runs keep their read-only mode from the routine definition (GIN-2869).
        // Checked before the serialized preflight, which owns grants, approvals and the
        // trigger provenance fact for routine runs.
        if matches!(
            context.run.kind.as_str(),
            "routine_agent" | "routine_script"
        ) {
            let task = Box::pin(runtime::task_for(context.scope, context.run)).await?;
            let live = Box::pin(crate::domains::routines::execution::live_definition(
                context.scope,
                context.run,
                &task,
            ))
            .await?;
            let Some(live) = live else {
                return Ok(Invocation::Inactive);
            };
            let originally_read_only = task
                .context
                .as_ref()
                .is_some_and(|ctx| ctx["mode"] == "read_only");
            if (originally_read_only || live.mode == "read_only")
                && (entry.spec.action_class != ActionClass::Read
                    || composed
                        .is_some_and(|policy| !policy.preview && policy.class != ActionClass::Read))
            {
                return Ok(rejected(call, "Routine is read-only."));
            }
        }
        let signature = signature(&entry.spec, &call.arguments)?;
        let position = ToolPosition {
            surface: slot.surface.as_str(),
            sequence: slot.sequence,
            name: &call.name,
            signature: &signature,
            invocation: &call.id,
        };
        let pin = CallPin::for_call(context, &position, entry.spec.action_class, composed);
        let policy = guard.policy.context(context, &entry.spec, call).await?;
        let stages_approval = (matches!(slot.surface, Surface::Provider) || can_park)
            && entry.spec.source == ToolSource::BuiltIn
            && entry.executable.stages_approval(&call.arguments);
        let code_callback = matches!(slot.surface, Surface::Code);
        let stageable = code_callback && entry.executable.stages_code_writes();
        let code_mutation = code_callback
            && (entry.spec.action_class != ActionClass::Read
                || composed
                    .is_some_and(|policy| !policy.preview && policy.class != ActionClass::Read));
        // Never hold the workspace lock during tool execution. Keep only the
        // live grant decision, optional consumption and execution claim atomic.
        let outcome = context
            .scope
            .serialize(async || {
                Self::preflight(
                    guard,
                    call,
                    &position,
                    &pin,
                    PreflightPolicy {
                        executable: entry.executable.as_ref(),
                        tool: policy,
                        composed,
                        can_park,
                        stages_approval,
                        code_callback,
                        stageable,
                        code_mutation,
                    },
                )
                .await
            })
            .await?;
        let (claim, human_approved, review_required, grant_authorized, authorized_class) =
            match outcome {
                Preflight::Claim {
                    claim,
                    human_approved,
                    review_required,
                    grant_authorized,
                    authorized_class,
                } => (
                    claim,
                    human_approved,
                    review_required,
                    grant_authorized,
                    authorized_class,
                ),
                Preflight::Return(invocation) => return Ok(invocation),
            };
        match claim {
            Claim::Inactive => Ok(Invocation::Inactive),
            Claim::Ambiguous => Err(laravel::Error::msg(
                "Tool outcome is ambiguous; automatic replay stopped.",
            )),
            Claim::Replay(encrypted) => {
                let plain = guard
                    .encrypter
                    .decrypt_string(&encrypted)
                    .map_err(|_| laravel::Error::msg("Tool replay data could not be decrypted."))?;
                let output = serde_json::from_str(&plain)
                    .map_err(|_| laravel::Error::msg("Tool replay data could not be decoded."))?;
                Ok(success(call, output, slot.surface))
            }
            Claim::Fresh(id) => {
                let active = ToolContext {
                    approved: human_approved,
                    review_required,
                    grant_authorized,
                    authorized_class,
                    ..*context
                };
                let active_guard = ToolGuard {
                    context: &active,
                    ..*guard
                };
                let Some(result) = self
                    .execute_claimed(
                        &active_guard,
                        (&slot, &position, &pin, id),
                        entry,
                        call,
                        stages_approval,
                    )
                    .await?
                else {
                    return Ok(Invocation::Inactive);
                };
                if (matches!(slot.surface, Surface::Provider) || can_park)
                    && let Err(error) = &result
                    && let Some(parked) = error.downcast_ref::<ParkedTool>()
                {
                    match parked {
                        ParkedTool::ChangeSet(approval) if stages_approval => {
                            entry
                                .executable
                                .gate_audit(
                                    active_guard.context,
                                    call,
                                    GateNotice::Pending(*approval),
                                )
                                .await?;
                            return Ok(Invocation::Parked(*approval));
                        }
                        ParkedTool::NestedShell(approval) if call.name == "vfs_exec" => {
                            if !Box::pin(runtime::release_parked_tool(
                                context.scope,
                                guard.lease,
                                id,
                                &position,
                            ))
                            .await?
                            {
                                return Ok(Invocation::Inactive);
                            }
                            return Ok(Invocation::Parked(*approval));
                        }
                        _ => {}
                    }
                }
                let Ok(output) = result else {
                    Box::pin(runtime::finish_tool(context.scope, guard.lease, id, None)).await?;
                    return Err(laravel::Error::msg(
                        "Tool outcome is ambiguous; automatic replay stopped.",
                    ));
                };
                let plain = serde_json::to_string(&output)
                    .map_err(|_| laravel::Error::msg("Tool output could not be serialized."))?;
                let ciphertext = guard
                    .encrypter
                    .encrypt_string(&plain)
                    .map_err(|_| laravel::Error::msg("Tool output could not be encrypted."))?;
                if !Box::pin(runtime::finish_tool(
                    context.scope,
                    guard.lease,
                    id,
                    Some(ciphertext),
                ))
                .await?
                {
                    return Ok(Invocation::Inactive);
                }
                Ok(success(call, output, slot.surface))
            }
        }
    }

    /// Recheck current policy on every entry, including journal replays.
    /// The caller holds the workspace transition lock until the claim commits.
    async fn preflight(
        guard: &ToolGuard<'_>,
        call: &ToolCall,
        position: &ToolPosition<'_>,
        pin: &CallPin,
        policy: PreflightPolicy<'_>,
    ) -> laravel::Result<Preflight> {
        let PreflightPolicy {
            executable,
            mut tool,
            composed,
            can_park,
            stages_approval,
            code_callback,
            stageable,
            code_mutation,
        } = policy;
        let context = guard.context;
        let Some((run, task)) =
            runtime::live_task(context.scope, guard.lease, Timestamp::now()).await?
        else {
            return Ok(Preflight::Return(Invocation::Inactive));
        };
        // A loaded runtime context cannot retain a former actor or destination.
        let Some(agent) = run.agent_id.as_deref().filter(|_| {
            run.agent_id == context.run.agent_id
                && run.channel_id == context.run.channel_id
                && run.task_id == context.run.task_id
                && run.on_behalf_of_user_id.as_deref() == context.on_behalf_of
        }) else {
            return Ok(Preflight::Return(Invocation::Inactive));
        };

        let request = Request {
            workspace: Some(context.scope.id().to_string()),
            actor: Some(agent.into()),
            on_behalf_of: context.on_behalf_of.map(str::to_owned),
            action: "tool.invoke".into(),
        };
        // The grant belongs to the agent. The represented human supplies their
        // current membership independently and cannot lend tool authority.
        let mut facts = Box::pin(runtime_facts(context.scope, agent, context.on_behalf_of)).await?;
        let grants = grants::live_for_call(
            context.scope,
            &run,
            agent,
            position.name,
            &pin.digest,
            pin.action_class,
        )
        .await?;
        tool.grant = grants.facts;
        tool.action_class = pin.action_class;
        tool.explicit_permission = Box::pin(runtime::tool_permission(
            context.scope,
            agent,
            position.name,
        ))
        .await?;
        tool.approval_exempt = false;
        tool.trigger_started |= matches!(run.kind.as_str(), "routine_agent" | "routine_script")
            || task.source.as_deref() == Some("routine");
        facts.context = Context::Tool(tool.clone());

        let mut authorized_class = pin.action_class;
        let mut decision = opencompany_authz::decide(&request, &facts);
        if decision.effect != Effect::Deny
            && let Some(additional) = composed
        {
            // A grant for the outer call cannot waive the backing operation.
            tool.grant = Default::default();
            tool.action_class = additional.class;
            authorized_class = additional.class;
            tool.explicit_permission = Box::pin(runtime::tool_permission(
                context.scope,
                agent,
                additional.name,
            ))
            .await?;
            facts.context = Context::Tool(tool);
            let extra = opencompany_authz::decide(&request, &facts);
            if extra.effect == Effect::Deny
                || (extra.effect == Effect::ApprovalRequired && !additional.preview)
            {
                decision = extra;
            }
        }
        if decision.effect == Effect::Deny {
            if stages_approval
                && let Some(mut row) =
                    runtime::approval_for_position(context.scope, run.id, position).await?
                && row.status == "approved"
                && let Some(set) = row.change_set()
                && set["ciphertext"].is_string()
                && let Some(items) = set["items"].as_array()
            {
                let receipts =
                    runtime::change_set_receipts(items, "aborted", Some(decision.reason_code));
                runtime::complete_change_set(context.scope, &mut row, receipts).await?;
            }
            executable
                .gate_audit(context, call, GateNotice::Denied(decision.reason_code))
                .await?;
            return Ok(Preflight::Return(rejected(call, decision.reason_code)));
        }
        if code_mutation && !stageable {
            executable
                .gate_audit(context, call, GateNotice::Denied("no_staging_adapter"))
                .await?;
            return Ok(Preflight::Return(rejected(call, "no_staging_adapter")));
        }
        // Only a private write can be inspected before the human decides on
        // the batch. A gated read would expose data while staging.
        if code_callback && !code_mutation && decision.effect == Effect::ApprovalRequired {
            executable
                .gate_audit(context, call, GateNotice::Denied("approval_required"))
                .await?;
            return Ok(Preflight::Return(rejected(call, "approval_required")));
        }
        // Completed replays have no effect and never ask again or spend a grant.
        if let Some(prior) = runtime::existing_tool(context.scope, context.run.id, position).await?
        {
            return Ok(Preflight::Claim {
                claim: prior,
                human_approved: false,
                review_required: false,
                grant_authorized: false,
                authorized_class,
            });
        }
        // Only a standalone VFS command can park its outer shell safely.
        // A live grant can still authorize a command whose backing gate allows it.
        if decision.effect == Effect::ApprovalRequired
            && position.surface == Surface::Vfs.as_str()
            && !can_park
        {
            executable
                .gate_audit(context, call, GateNotice::Denied("approval_required"))
                .await?;
            return Ok(Preflight::Return(rejected(
                call,
                "Approval required. Run this command by itself without redirections.",
            )));
        }
        // A later grant cannot silently override an existing rejection or
        // change the binding of a step that already asked a human.
        let prior = runtime::approval_for_position(context.scope, context.run.id, position).await?;
        let review_required = ((stages_approval && position.name != "code_exec")
            || (stageable && code_mutation))
            && prior.is_none()
            && decision.effect == Effect::ApprovalRequired;
        let human_approved = if (decision.effect == Effect::ApprovalRequired && !review_required)
            || prior.is_some()
        {
            match context
                .approval
                .resolve(context, call, position, pin, &decision)
                .await?
            {
                Approval::Pending(id) => {
                    executable
                        .gate_audit(context, call, GateNotice::Pending(id))
                        .await?;
                    return Ok(Preflight::Return(Invocation::Parked(id)));
                }
                Approval::Denied => {
                    executable
                        .gate_audit(context, call, GateNotice::Denied("approval_denied"))
                        .await?;
                    return Ok(Preflight::Return(rejected(call, "Approval denied.")));
                }
                Approval::Approved => true,
            }
        } else {
            false
        };
        let claim = Box::pin(runtime::claim_tool(context.scope, guard.lease, *position)).await?;
        // A live grant can authorize the claim without counting as approval of
        // a backing domain operation. Preserve that distinction for the tool.
        let grant_authorized = !human_approved && decision.reason_code == "policy_grant";
        if matches!(claim, Claim::Fresh(_))
            && grant_authorized
            && let Some(id) = grants.once
        {
            grants::consume_once(context.scope, id).await?;
        }
        Ok(Preflight::Claim {
            claim,
            human_approved,
            review_required,
            grant_authorized,
            authorized_class,
        })
    }

    /// Renew the owner while a tool drains, even when control requests have
    /// stopped new work. A lost lease leaves the pre-call claim unresolved.
    async fn execute_claimed(
        &self,
        guard: &ToolGuard<'_>,
        invocation: (&CallSlot, &ToolPosition<'_>, &CallPin, Uuid),
        entry: &Entry,
        call: &ToolCall,
        stages_approval: bool,
    ) -> laravel::Result<Option<laravel::Result<Value>>> {
        let context = guard.context;
        let (slot, position, pin, claim) = invocation;
        let execute = entry.executable.execute_registered(
            context,
            call.arguments.clone(),
            RegistryCall {
                registry: self,
                guard,
                parent: slot,
                position,
                pin,
                claim,
                stages_approval,
            },
        );
        tokio::pin!(execute);
        let mut tick = time::interval_at(
            time::Instant::now() + Duration::from_secs(5),
            Duration::from_secs(5),
        );
        tick.set_missed_tick_behavior(MissedTickBehavior::Delay);
        loop {
            tokio::select! {
                biased;
                output = &mut execute => return Ok(Some(output)),
                _ = tick.tick() => {
                    if !Box::pin(runtime::heartbeat_tool(context.scope, context.lease)).await? {
                        return Ok(None);
                    }
                }
            }
        }
    }
}

/// Server-side enforcement dependencies for one active owner.
pub struct ToolGuard<'a> {
    pub context: &'a ToolContext<'a>,
    pub lease: Lease,
    pub policy: &'a dyn ToolPolicy,
    pub encrypter: &'a Encrypter,
}

/// Pin schema, class and arguments in one digest. serde_json's default map
/// order is canonical, but dependency feature unification can enable ordered
/// maps, so sort keys explicitly.
fn signature(spec: &ToolSpec, arguments: &Value) -> laravel::Result<String> {
    let mut definition = json!({
        "name": spec.definition.name,
        "schema": spec.definition.parameters,
        "description": spec.definition.description,
        "definition_revision": spec.definition_revision,
        "action_class": spec.action_class.as_str(),
        "arguments": arguments,
    });
    definition.sort_all_objects();
    let bytes = serde_json::to_vec(&definition)
        .map_err(|_| laravel::Error::msg("Tool inputs could not be hashed."))?;
    Ok(hex::encode(Sha256::digest(bytes)))
}

/// Tool output is data, including output from an internal tool reading a
/// user-writable store. Keep the trust marker outside the value it wraps.
fn success(call: &ToolCall, output: Value, surface: Surface) -> Invocation {
    Invocation::Result(ToolResult {
        call_id: call.id.clone(),
        name: call.name.clone(),
        output: match surface {
            Surface::Provider => {
                json!({ "trust": "untrusted", "source": call.name, "data": output })
            }
            Surface::Vfs | Surface::Script | Surface::Code => output,
        },
        is_error: false,
    })
}

fn rejected(call: &ToolCall, message: &str) -> Invocation {
    Invocation::Result(ToolResult {
        call_id: call.id.clone(),
        name: call.name.clone(),
        output: json!({ "error": message }),
        is_error: true,
    })
}
