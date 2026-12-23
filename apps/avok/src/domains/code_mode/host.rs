//! Registry-backed bridge. The guest supplies arguments only. The runtime
//! owns identity, scope, callback slots, grants and durable replay receipts.

use bowerbird_ruby_engine::{AsyncHost, Client, ClientError, Execution, HostError};
use opencompany_ai::ToolCall;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::{sync::Mutex, time::Instant};

use crate::domains::{
    events::{Actor, ActorType, Causality, EventAudience, EventEnvelope, EventLog},
    runtime::tools::{Invocation, RegistryCall, ToolContext},
    vfs::CodeStage,
};

use super::{catalog::Catalog, sandbox};

/// Safe callback evidence. Provider payloads and argument values stay out of
/// the workspace event log. Successful values replay from the registry journal.
#[derive(Clone, serde::Serialize)]
struct Receipt {
    sequence: i32,
    tool: String,
    disposition: &'static str,
    reason: Option<String>,
}

#[derive(Default)]
struct Progress {
    next: i32,
    completed: Vec<Receipt>,
    failure: Option<String>,
}

/// The overlay outlives individual guest processes. A completed callback is
/// acknowledged to a replacement guest only after registry replay has checked
/// the live lease, permissions and the exact callback fingerprint.
pub(super) struct Host<'a> {
    context: &'a ToolContext<'a>,
    call: &'a RegistryCall<'a>,
    catalog: &'a Catalog<'a>,
    pub stage: CodeStage,
    events: EventLog,
    id: String,
    source_digest: String,
    progress: Mutex<Progress>,
}

impl<'a> Host<'a> {
    /// Bind one invocation to its original source and provider position.
    pub(super) fn new(
        context: &'a ToolContext<'a>,
        call: &'a RegistryCall<'a>,
        catalog: &'a Catalog<'a>,
        events: EventLog,
        source: &str,
    ) -> Self {
        Self {
            context,
            call,
            catalog,
            events,
            stage: CodeStage::new(context),
            id: call.code_execution_id(),
            source_digest: hex::encode(Sha256::digest(source.as_bytes())),
            progress: Mutex::default(),
        }
    }

    /// Reissue at most one transport-interrupted attempt inside the original
    /// wall budget. In-flight callbacks and completed denials stop recovery.
    pub(super) async fn execute(&self, client: &Client, source: String, validate: bool) -> Value {
        let start = Instant::now();
        let deadline = start + sandbox::EXECUTION_BUDGET;
        let request = || {
            sandbox::request(
                &self.id,
                source.clone(),
                validate,
                self.catalog.keys().cloned().collect(),
            )
        };
        let mut outcome = sandbox::execute(client, request(), self, deadline).await;
        let interrupted = matches!(outcome, Err(ClientError::Io(_)))
            || outcome.as_ref().is_ok_and(|execution| {
                execution
                    .completion
                    .error
                    .as_ref()
                    .is_some_and(|error| error.kind == "guest_terminated")
            });
        if interrupted && self.restart().await {
            outcome = sandbox::execute(client, request(), self, deadline).await;
        }
        let progress = self.progress.lock().await;
        let mut output = render(&self.id, outcome, start, validate);
        if let Some(reason) = &progress.failure {
            output["error"] = json!({"code": "callback_failed", "message": reason});
        } else if (progress.next as usize) != progress.completed.len() {
            output["error"] = json!({
                "code": "callback_interrupted",
                "message": "A callback was interrupted before its outcome was confirmed.",
            });
        }
        if !output["error"].is_null() {
            output["result"] = Value::Null;
            output["effect_status"] = json!("aborted");
        }
        output["callbacks"] = json!(progress.completed);
        output
    }

    async fn restart(&self) -> bool {
        let mut progress = self.progress.lock().await;
        if progress.failure.is_some() || (progress.next as usize) != progress.completed.len() {
            return false;
        }
        progress.next = 0;
        true
    }

    async fn dispatch(&self, path: &str, args: Vec<Value>, index: i32) -> (Receipt, Value) {
        let Some(function) = self.catalog.get(path) else {
            return (failed(index, path, "unknown_capability"), Value::Null);
        };
        let slug = function.slug();
        let Some(arguments) = function.arguments(args) else {
            return (failed(index, slug, "invalid_arguments"), Value::Null);
        };
        let mutates = function.mutates(&arguments);
        let call = ToolCall {
            id: String::new(),
            name: slug.into(),
            arguments,
            signature: None,
        };
        let result = tokio::time::timeout(
            sandbox::CALLBACK_BUDGET,
            self.call.invoke_code(index, call, &self.stage),
        )
        .await;
        let reply = match result {
            Ok(Ok(Invocation::Result(result))) if result.is_error => {
                let reason = result.output["error"].as_str().unwrap_or("tool_rejected");
                return (failed(index, slug, reason), Value::Null);
            }
            Ok(Ok(Invocation::Result(result))) => result.output,
            Ok(Ok(Invocation::Inactive)) => {
                return (failed(index, slug, "run_inactive"), Value::Null);
            }
            Ok(Ok(Invocation::Parked(_))) => {
                return (failed(index, slug, "approval_required"), Value::Null);
            }
            Ok(Err(_)) => return (failed(index, slug, "callback_outcome_unknown"), Value::Null),
            Err(_) => return (failed(index, slug, "callback_time_exceeded"), Value::Null),
        };
        let vfs = slug.starts_with("vfs_");
        if (vfs || !super::catalog::php_metadata()[slug].is_null()) && reply["ok"] == false {
            let reason = reply["error"]["code"].as_str().unwrap_or(if vfs {
                "vfs_operation_failed"
            } else {
                "operation_rejected"
            });
            return (failed(index, slug, reason), Value::Null);
        }
        let reply = if vfs && slug != "vfs_exec" {
            json!({"ok": true, "result": reply})
        } else {
            reply
        };
        if serde_json::to_vec(&reply).map_or(true, |bytes| bytes.len() > sandbox::CALLBACK_BYTES) {
            return (failed(index, slug, "callback_result_too_large"), Value::Null);
        }
        (
            Receipt {
                sequence: index,
                tool: slug.into(),
                disposition: if mutates { "staged" } else { "succeeded" },
                reason: None,
            },
            reply,
        )
    }

    /// Store a stable, digest-only receipt independent of the tentative VFS
    /// journal. In particular a denied callback leaves evidence on batch abort.
    async fn record(&self, receipt: &Receipt) -> laravel::Result<()> {
        let run = self.context.run;
        let mut event = EventEnvelope::new(
            "runtime.code.callback".parse()?,
            "runtime".parse()?,
            Actor {
                kind: ActorType::Agent,
                id: run.agent_id.as_deref().map(str::parse).transpose()?,
            },
            EventAudience::Internal,
        );
        event.run_id = Some(run.id);
        event.causality = Causality::from_event(
            run.causality_id.unwrap_or(run.id),
            u32::try_from(run.causality_depth).unwrap_or_default(),
            None,
        );
        event.idempotency_key = Some(format!(
            "{}-callback-{}-{}",
            self.id, receipt.sequence, receipt.disposition
        ));
        event.payload = Some(json!({
            "execution_id": self.id, "source_digest": self.source_digest,
            "callback": receipt,
        }));
        self.context
            .scope
            .serialize(async || {
                self.events.append_current(self.context.scope, event).await?;
                Ok(())
            })
            .await
    }
}

impl AsyncHost for Host<'_> {
    async fn call(&self, path: &str, args: Vec<Value>) -> Result<Value, HostError> {
        let index = {
            let mut state = self.progress.lock().await;
            if state.failure.is_some() {
                return Err(HostError::diagnostic(
                    "callback_failed",
                    "A prior callback stopped this execution.",
                ));
            }
            state.next += 1;
            state.next
        };
        let (receipt, reply) = self.dispatch(path, args, index).await;
        let recorded = self.record(&receipt).await.is_ok();
        let mut state = self.progress.lock().await;
        if !recorded {
            state.failure = Some("callback_receipt_unavailable".into());
            return Err(HostError::diagnostic(
                "callback_failed",
                "The callback receipt could not be recorded.",
            ));
        }
        if let Some(reason) = &receipt.reason {
            state.failure = Some(reason.clone());
        }
        // Completed prefix receipts survive transport replacement. On replay
        // a newly denied callback supersedes the earlier staged receipt.
        let position = (index - 1) as usize;
        if let Some(previous) = state.completed.get_mut(position) {
            *previous = receipt;
        } else {
            state.completed.push(receipt);
        }
        match &state.failure {
            Some(reason) => Err(HostError::diagnostic("callback_failed", reason.as_str())),
            None => Ok(reply),
        }
    }
}

fn failed(sequence: i32, tool: &str, reason: &str) -> Receipt {
    Receipt {
        sequence,
        tool: tool.into(),
        disposition: if reason == "callback_outcome_unknown" || reason == "callback_time_exceeded" {
            "unknown"
        } else {
            "denied"
        },
        reason: Some(reason.into()),
    }
}

/// Keep agent-visible output bounded and structured. The runtime wraps the
/// whole result as untrusted data before adding it to the model conversation.
fn render(id: &str, outcome: Result<Execution, ClientError>, start: Instant, validate: bool) -> Value {
    let (result, console, error, cpu) = match outcome {
        Ok(execution) => (
            execution.completion.result,
            execution
                .logs
                .into_iter()
                .map(|line| {
                    line.into_iter()
                        .map(|value| value.as_str().map_or_else(|| value.to_string(), str::to_owned))
                        .collect::<Vec<_>>()
                        .join(" ")
                })
                .collect::<Vec<_>>()
                .join("\n"),
            execution.completion.error.map(|error| {
                json!({
                    "code": error.kind, "message": error.message, "line": error.line, "column": error.column,
                })
            }),
            execution.completion.usage.and_then(|usage| usage.cpu_ms),
        ),
        Err(error) => {
            let (code, message) = match error {
                ClientError::InvalidRequest(_) => (
                    "invalid_source",
                    "Ruby source or capability catalog exceeded its limits.",
                ),
                ClientError::DeadlineExceeded => ("wall_time_exceeded", "Code Mode exceeded its wall-time budget."),
                _ => ("engine_unavailable", "The isolated Ruby invocation did not complete."),
            };
            (
                Value::Null,
                String::new(),
                Some(json!({"code": code, "message": message})),
                None,
            )
        }
    };
    json!({
        "execution_id": id, "validated_only": validate, "console": console,
        "result": result, "error": error, "wall_time_ms": start.elapsed().as_secs_f64() * 1_000.0,
        "cpu_time_ms": cpu,
    })
}
