//! Single-attempt Ruby execution on the shared agent lease. The bridge
//! advertises one read capability and enters it only through the Tool registry.

use std::{
    sync::{
        Arc,
        atomic::{AtomicI32, Ordering},
    },
    time::Duration,
};

use async_trait::async_trait;
use bowerbird_ruby_engine::{AsyncHost, HostError};
use laravel::{crypt::Encrypter, str::Uuid};
use opencompany_ai::{ToolCall, ToolDefinition};
use opencompany_authz::{Decision, facts::ToolContext as PolicyContext, policy::ActionClass};
use serde_json::{Value, json};

use crate::{
    config::code::Code,
    domains::{
        routines::ruby,
        runtime::{
            lease::while_renewed,
            tools::{
                Approval, ApprovalHook, CallPin, CallSlot, Invocation, RunBudgets, Surface, Tool, ToolContext,
                ToolGuard, ToolPolicy, ToolRegistry, ToolSource, ToolSpec,
            },
        },
    },
    models::{
        routines::{self, RoutineWrite},
        runtime::{self, AgentRun, Lease, RunState, ToolPosition},
        workspace_scope::WorkspaceScope,
    },
};

use super::live_definition;

/// Start the verified guest only after the durable attempt was consumed.
/// An interrupted script can have effects and cannot be resumed or replayed.
pub(crate) async fn run_script(scope: &WorkspaceScope, run: &AgentRun, lease: Lease) -> laravel::Result<()> {
    let task = runtime::task_for(scope, run).await?;
    let Some(routine) = live_definition(scope, run, &task).await? else {
        runtime::settle(scope, lease, RunState::Cancelled, None).await?;
        return Ok(());
    };
    let receipt = task.context.as_ref().map(|ctx| &ctx["source_receipt"]);
    let engine = laravel::resolve::<Code>().await?;
    let (client, source) = match (engine.verified().await, routine.script.as_ref()) {
        (Ok((client, hash)), Some(source)) if ruby::matches(&routine, &hash) => (client, source),
        _ => {
            scope
                .serialize(async || {
                    let current = live_definition(scope, run, &task).await?;
                    runtime::settle(
                        scope,
                        lease,
                        RunState::Failed,
                        Some("Validate the exact Ruby source with the installed engine before running it."),
                    )
                    .await?;
                    if current.is_some() {
                        routines::save(
                            scope,
                            &routine.id,
                            RoutineWrite {
                                is_active: Some(false),
                                ..Default::default()
                            },
                            false,
                        )
                        .await?;
                    }
                    Ok(())
                })
                .await?;
            return Ok(());
        }
    };
    let context = json!({
        "routine_id": routine.id, "routine_name": routine.name, "agent_id": routine.agent_id,
        "channel_id": routine.channel_id, "routine_version": task.context.as_ref().and_then(|ctx| ctx["routine_version"].as_i64()),
        "run_number": task.context.as_ref().and_then(|ctx| ctx["run_number"].as_i64()),
        "last_run_at": routine.last_run_at.map(|time| time.to_string()),
        "last_result": routine.last_result, "schedule": routine.cron_expression,
        "timezone": routine.timezone, "script_runtime": routine.script_runtime,
    });
    let mut request = ruby::request(source.clone(), false);
    request.filename = "routine-code.rb".into();
    request.limits.wall_ms = 45_000;
    request.limits.instructions = 20_000_000;
    request.limits.calls = 100;
    request.catalog = vec![CONTEXT_PATH.into()];
    request.globals = json!({"ctx": context});
    let mut registry = ToolRegistry::new(*scope);
    registry.register(Arc::new(ReadContext(context)))?;
    let encrypter = Encrypter::from_config(&laravel::config().app)?;
    let policy = ScriptPolicy;
    let tool_context = ToolContext::for_run(
        run,
        scope,
        lease,
        RunBudgets {
            max_steps: 100,
            max_tool_calls: 100,
            max_output_tokens: 0,
            max_delegation_depth: 0,
        },
        &policy,
    );
    let guard = ToolGuard {
        context: &tool_context,
        lease,
        policy: &policy,
        encrypter: &encrypter,
    };
    let host = Host {
        registry,
        guard,
        sequence: AtomicI32::new(0),
    };
    let execution = ruby::execute(&client, request, &host);
    let still_wanted = || async {
        Ok(runtime::checkpoint(scope, lease).await?
            && live_definition(scope, run, &task).await?.is_some_and(|current| {
                current.script_digest == routine.script_digest
                    && current.script_engine_digest == routine.script_engine_digest
                    && current.script_runtime == routine.script_runtime
            }))
    };

    // Check even while the guest is computing. Dropping the client future
    // closes its control channel and lets the watchdog stop and reap it.
    let outcome = if still_wanted().await? {
        while_renewed(Duration::from_secs(2), execution, still_wanted).await?
    } else {
        None
    };
    let Some(outcome) = outcome else {
        runtime::settle(scope, lease, RunState::Cancelled, None).await?;
        return Ok(());
    };

    let output = outcome.summary();
    let error = outcome.error.as_ref().map(|error| error.message.as_str());
    let result = json!({
        "execution_id": outcome.id, "output": output, "return_value": outcome.return_value,
        "execution_time_ms": outcome.execution_time_ms, "error": outcome.error,
        "source_receipt": receipt,
    });
    scope
        .serialize(async || {
            if !runtime::checkpoint(scope, lease).await? {
                runtime::settle(scope, lease, RunState::Cancelled, None).await?;
                return Ok(());
            }
            routines::save_result(scope, task.id, result).await?;
            if let Some(error) = error {
                runtime::settle(scope, lease, RunState::Failed, Some(error)).await?;
            } else {
                runtime::complete(scope, lease, &output, async |_| Ok(())).await?;
            }
            Ok(())
        })
        .await
}

const CONTEXT_PATH: &str = "routine.context";
const CONTEXT_TOOL: &str = "routine_context";

struct Host<'a> {
    registry: ToolRegistry,
    guard: ToolGuard<'a>,
    sequence: AtomicI32,
}

impl AsyncHost for Host<'_> {
    async fn call(&self, path: &str, args: Vec<Value>) -> Result<Value, HostError> {
        if path != CONTEXT_PATH || !args.is_empty() {
            return Err(HostError::diagnostic(
                "invalid_call",
                "This capability takes no arguments.",
            ));
        }
        let call = ToolCall {
            id: Uuid::new_v4().to_string(),
            name: CONTEXT_TOOL.into(),
            arguments: json!({}),
            signature: None,
        };
        let slot = CallSlot {
            surface: Surface::Script,
            sequence: self.sequence.fetch_add(1, Ordering::Relaxed) + 1,
        };
        match self.registry.invoke(&self.guard, slot, &call).await {
            Ok(Invocation::Result(result)) if !result.is_error => Ok(result.output),
            _ => Err(HostError::diagnostic(
                "tool_denied",
                "The routine capability is unavailable.",
            )),
        }
    }
}

/// A script may only read its own metadata through this initial bridge.
/// There is no implicit grant, including when a callback requests approval.
struct ScriptPolicy;

#[async_trait]
impl ToolPolicy for ScriptPolicy {
    async fn context(&self, _: &ToolContext<'_>, _: &ToolSpec, _: &ToolCall) -> laravel::Result<PolicyContext> {
        Ok(PolicyContext::default())
    }
}

#[async_trait]
impl ApprovalHook for ScriptPolicy {
    async fn resolve(
        &self,
        _: &ToolContext<'_>,
        _: &ToolCall,
        _: &ToolPosition<'_>,
        _: &CallPin,
        _: &Decision,
    ) -> laravel::Result<Approval> {
        // A script has no human in the loop, so it never waits for an approval.
        Ok(Approval::Denied)
    }
}

struct ReadContext(Value);

#[async_trait]
impl Tool for ReadContext {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            definition: ToolDefinition {
                name: CONTEXT_TOOL.into(),
                description: "Read this routine's context.".into(),
                parameters: json!({"type": "object", "additionalProperties": false}),
            },
            action_class: ActionClass::Read,
            source: ToolSource::BuiltIn,
            model_visible: false,
            definition_revision: None,
        }
    }

    async fn execute(&self, _: &ToolContext<'_>, _: Value) -> laravel::Result<Value> {
        Ok(self.0.clone())
    }
}
