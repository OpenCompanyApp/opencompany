//! Runtime tool registration and the shared execution contract for model calls
//! and VFS commands. A registry is assembled for one workspace and never cached
//! across tenants.

use std::{collections::BTreeMap, sync::Arc, time::Duration};

use async_trait::async_trait;
use laravel::{crypt::Encrypter, str::Uuid};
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
        workspace_scope::WorkspaceScope,
    },
};

/// Run-level limits passed to tools and enforced by the caller.
#[derive(Clone, Copy, Debug)]
pub struct RunBudgets {
    pub max_steps: u32,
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
    pub definition_revision: Option<String>,
}

/// Inputs built by the runtime from the persisted run and its lease. The
/// effective human is carried separately from the agent executing the call.
pub struct ToolContext<'a> {
    pub run: &'a AgentRun,
    pub scope: &'a WorkspaceScope,
    pub on_behalf_of: Option<&'a str>,
    pub budgets: RunBudgets,
    pub approval: &'a dyn ApprovalHook,
    lease: Lease,
}

impl<'a> ToolContext<'a> {
    /// The runtime uses the persisted run to derive the effective identities.
    pub(crate) fn for_run(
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
        }
    }

    pub(super) fn lease(&self) -> Lease {
        self.lease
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

/// Authority to discover and invoke other registered tools under the current
/// run. Nested calls still traverse the registry's normal guard.
pub struct RegistryCall<'a> {
    registry: &'a ToolRegistry,
    guard: &'a ToolGuard<'a>,
    parent: &'a CallSlot,
}

impl RegistryCall<'_> {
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
            if opencompany_authz::decide(&request, &facts).effect == Effect::Allow {
                visible.push(entry.spec.definition.clone());
            }
        }
        Ok(visible)
    }

    /// The adapter owns the index within the shell invocation. Multiplex it
    /// with the provider slot so replays cannot collide with sibling calls.
    pub(crate) async fn invoke(&self, index: i32, call: &ToolCall) -> laravel::Result<Invocation> {
        const SLOTS: i32 = 4096;
        if self.parent.surface.as_str() != Surface::Provider.as_str()
            || !(1..SLOTS).contains(&index)
            || call.name.starts_with("vfs_")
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
        Box::pin(self.registry.invoke(
            self.guard,
            CallSlot {
                surface: Surface::Vfs,
                sequence,
            },
            call,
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

/// Supply tool-specific context such as exact grants and trigger provenance.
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
/// and model arguments never establish this state.
#[async_trait]
pub trait ApprovalHook: Send + Sync {
    async fn resolve(
        &self,
        context: &ToolContext<'_>,
        slot: &CallSlot,
        call: &ToolCall,
        signature: &str,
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
}

impl Surface {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Provider => "provider",
            Self::Vfs => "vfs",
            Self::Script => "script",
        }
    }
}

/// A call's stable order within the logical run.
pub struct CallSlot {
    pub surface: Surface,
    pub sequence: i32,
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
                && entry.spec.action_class != ActionClass::Read
            {
                return Ok(rejected(call, "Routine is read-only."));
            }
        }
        let Some(agent) = context.run.agent_id.as_ref() else {
            return Ok(Invocation::Inactive);
        };
        let request = Request {
            workspace: Some(context.scope.id().to_string()),
            actor: Some(agent.clone()),
            on_behalf_of: context.on_behalf_of.map(str::to_owned),
            action: "tool.invoke".into(),
        };
        let mut facts = Box::pin(runtime_facts(context.scope, agent, context.on_behalf_of)).await?;
        let mut tool = guard.policy.context(context, &entry.spec, call).await?;
        // The definition and scoped database rule own the gate. The host can
        // report applicable grants and trigger provenance from other domains.
        tool.action_class = entry.spec.action_class;
        tool.explicit_permission =
            Box::pin(runtime::tool_permission(context.scope, agent, &call.name)).await?;
        tool.approval_exempt = false;
        tool.trigger_started |= matches!(
            context.run.kind.as_str(),
            "routine_agent" | "routine_script"
        );
        facts.context = Context::Tool(tool.clone());
        let mut decision = opencompany_authz::decide(&request, &facts);
        if decision.effect != Effect::Deny
            && let Some(additional) = entry.executable.composed_policy(&call.arguments)
        {
            tool.action_class = classify(
                additional.name,
                ToolMetadata {
                    declared_class: Some(additional.class),
                    read_only: false,
                },
                &self.install_floor,
            );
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
        let signature = signature(&entry.spec, &call.arguments)?;
        match decision.effect {
            Effect::Deny => return Ok(rejected(call, decision.reason_code)),
            Effect::Allow => {}
            Effect::ApprovalRequired if matches!(slot.surface, Surface::Vfs) => {
                return Ok(rejected(
                    call,
                    "Approval required. Invoke this tool directly.",
                ));
            }
            Effect::ApprovalRequired => {
                match context
                    .approval
                    .resolve(context, &slot, call, &signature, &decision)
                    .await?
                {
                    Approval::Pending(id) => return Ok(Invocation::Parked(id)),
                    Approval::Denied => return Ok(rejected(call, "Approval denied.")),
                    Approval::Approved => {}
                }
            }
        }
        match Box::pin(runtime::claim_tool(
            context.scope,
            guard.lease,
            ToolPosition {
                surface: slot.surface.as_str(),
                sequence: slot.sequence,
                name: &call.name,
                signature: &signature,
                invocation: &call.id,
            },
        ))
        .await?
        {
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
                let Some(result) = self.execute_claimed(guard, &slot, entry, call).await? else {
                    return Ok(Invocation::Inactive);
                };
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

    /// Renew the owner while a tool drains, even when control requests have
    /// stopped new work. A lost lease leaves the pre-call claim unresolved.
    async fn execute_claimed(
        &self,
        guard: &ToolGuard<'_>,
        slot: &CallSlot,
        entry: &Entry,
        call: &ToolCall,
    ) -> laravel::Result<Option<laravel::Result<Value>>> {
        let context = guard.context;
        let execute = entry.executable.execute_registered(
            context,
            call.arguments.clone(),
            RegistryCall {
                registry: self,
                guard,
                parent: slot,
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
            Surface::Vfs | Surface::Script => output,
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
