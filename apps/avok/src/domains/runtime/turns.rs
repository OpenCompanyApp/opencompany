//! Run complete provider turns, preserving provider reasoning and call order
//! across retries. The transport owns a single request; this module owns the
//! durable checkpoint between that request and any tool side effects.

use std::{
    future::Future,
    time::{Duration, Instant},
};

use async_trait::async_trait;
use futures_util::{StreamExt, future::BoxFuture};
use laravel::{crypt::Encrypter, str::Uuid};
use opencompany_ai::{
    AiError, AssistantPart, ChatOptions, ChatRequest, ChatResponse, ChatStream, Event, Message,
    ResponseCollector, StopReason, ToolCall, ToolResult,
};
use serde::{Deserialize, Serialize};
use tokio::time::{self, MissedTickBehavior};

use crate::models::{
    runtime::{self, AgentRun, Lease, TurnUsage},
    workspace_scope::WorkspaceScope,
};

use super::{
    providers::ResolvedProvider,
    tools::{
        ApprovalHook, CallSlot, Invocation, RunBudgets, Surface, ToolContext, ToolGuard,
        ToolPolicy, ToolRegistry,
    },
};

/// Provider response source. The fake provider and catalog-driven live
/// transport use the same run guard and persistence path.
pub enum ProviderTurn {
    Streaming(ChatStream),
    Collected(ChatResponse),
}

/// Single-turn provider adapter. Implementations do no runtime persistence.
#[async_trait]
pub trait TurnProvider: Send + Sync {
    fn identity(&self) -> TurnIdentity<'_>;
    fn output_limit(&self) -> u32;
    fn supports_tools(&self) -> bool;
    fn estimate(&self, usage: opencompany_ai::Usage) -> Option<f64>;
    async fn turn(&self, request: &ChatRequest) -> Result<ProviderTurn, AiError>;
}

/// Both names are recorded to preserve alias and fallback attribution.
pub struct TurnIdentity<'a> {
    pub requested_provider: &'a str,
    pub requested_model: &'a str,
    pub resolved_provider: &'a str,
    pub resolved_model: &'a str,
}

#[async_trait]
impl TurnProvider for ResolvedProvider {
    fn identity(&self) -> TurnIdentity<'_> {
        TurnIdentity {
            requested_provider: &self.requested_provider,
            requested_model: &self.requested_model,
            resolved_provider: &self.client.provider().info().id,
            resolved_model: &self.model,
        }
    }

    fn output_limit(&self) -> u32 {
        self.model_info.max_output_tokens
    }

    fn supports_tools(&self) -> bool {
        self.model_info.supports_tools
    }

    fn estimate(&self, usage: opencompany_ai::Usage) -> Option<f64> {
        self.model_info.pricing.as_ref()?.estimate(usage)
    }

    async fn turn(&self, request: &ChatRequest) -> Result<ProviderTurn, AiError> {
        if self.model_info.supports_streaming {
            self.client
                .stream(request)
                .await
                .map(ProviderTurn::Streaming)
        } else {
            self.client
                .generate(request)
                .await
                .map(ProviderTurn::Collected)
        }
    }
}

/// Publishes text and reasoning to the workspace's authorized, transient
/// stream. Do not send opaque reasoning replay data or tool arguments here.
pub trait DeltaSink: Send + Sync {
    fn publish(&self, run: &AgentRun, turn: u32, kind: DeltaKind, delta: &str);
}

/// Distinguish model-facing output from display-only reasoning.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DeltaKind {
    Text,
    Reasoning,
}

/// Tool processing may wait for a human while retaining the ordered turn.
pub enum TurnOutcome {
    Ready(String),
    Parked(Vec<Uuid>),
    Fenced,
}

/// Retry only typed transient provider failures. Runtime errors leave durable
/// claims in place and may require review before a side effect is repeated.
pub enum TurnFailure {
    Provider(AiError),
    Runtime(laravel::Error),
}

impl From<laravel::Error> for TurnFailure {
    fn from(error: laravel::Error) -> Self {
        Self::Runtime(error)
    }
}

/// Durable execution of one admitted run. Adapters supply a policy-checked
/// prompt frame, a registry for this workspace and the app-owned services.
pub struct TurnLoop<'a> {
    pub provider: &'a dyn TurnProvider,
    pub tools: &'a ToolRegistry,
    pub policy: &'a dyn ToolPolicy,
    pub approvals: &'a dyn ApprovalHook,
    pub deltas: &'a dyn DeltaSink,
    pub encrypter: &'a Encrypter,
    pub budgets: RunBudgets,
}

#[derive(Deserialize, Serialize)]
struct Journal {
    provider: String,
    model: String,
    messages: Vec<Message>,
    options: ChatOptions,
    turns: u32,
    next_sequence: i32,
    pending: Option<PendingTurn>,
    final_text: Option<String>,
}

#[derive(Deserialize, Serialize)]
struct PendingTurn {
    response: ChatResponse,
    results: Vec<Option<ToolResult>>,
}

impl TurnLoop<'_> {
    /// Start with the prompt frame supplied by the app or recover the exact
    /// previous assistant blocks from the encrypted journal.
    pub fn execute<'a>(
        &'a self,
        scope: &'a WorkspaceScope,
        lease: Lease,
        frame: ChatRequest,
    ) -> BoxFuture<'a, Result<TurnOutcome, TurnFailure>> {
        // Queue jobs and tests must not inline all state machines for model
        // turns, approval waits and scoped writes into one stack frame.
        Box::pin(self.execute_inner(scope, lease, frame))
    }

    async fn execute_inner(
        &self,
        scope: &WorkspaceScope,
        lease: Lease,
        frame: ChatRequest,
    ) -> Result<TurnOutcome, TurnFailure> {
        if !runtime::checkpoint(scope, lease).await? {
            return Ok(TurnOutcome::Fenced);
        }
        let Some(run) = runtime::find_run(scope, lease.run_id()).await? else {
            return Ok(TurnOutcome::Fenced);
        };
        let identity = self.provider.identity();
        let mut journal = match &run.runtime_journal {
            Some(ciphertext) => {
                let plain = self
                    .encrypter
                    .decrypt_string(ciphertext)
                    .map_err(|_| laravel::Error::msg("Run replay state could not be decrypted."))?;
                let journal: Journal = serde_json::from_str(&plain)
                    .map_err(|_| laravel::Error::msg("Run replay state could not be decoded."))?;
                if journal.provider != identity.resolved_provider
                    || journal.model != identity.resolved_model
                {
                    return Err(laravel::Error::msg(
                        "Run provider or model changed after a checkpoint.",
                    )
                    .into());
                }
                journal
            }
            None => Journal {
                provider: identity.resolved_provider.to_owned(),
                model: identity.resolved_model.to_owned(),
                messages: frame.messages,
                options: frame.options,
                turns: 0,
                next_sequence: 1,
                pending: None,
                final_text: None,
            },
        };
        let output_cap = self
            .budgets
            .max_output_tokens
            .min(self.provider.output_limit());
        journal.options.max_output_tokens = Some(
            journal
                .options
                .max_output_tokens
                .unwrap_or(output_cap)
                .min(output_cap),
        );
        let context = ToolContext::for_run(&run, scope, lease, self.budgets, self.approvals);
        let guard = ToolGuard {
            context: &context,
            lease,
            policy: self.policy,
            encrypter: self.encrypter,
        };

        loop {
            if let Some(text) = journal.final_text.take() {
                return Ok(TurnOutcome::Ready(text));
            }
            if journal.pending.is_some() {
                if let Some(outcome) =
                    Box::pin(self.run_tools(scope, lease, &guard, &mut journal)).await?
                {
                    return Ok(outcome);
                }
                continue;
            }
            if journal.turns >= self.budgets.max_steps || output_cap == 0 {
                return Err(
                    laravel::Error::msg("Run reached its model step or output budget.").into(),
                );
            }

            let request = ChatRequest {
                model: journal.model.clone(),
                messages: journal.messages.clone(),
                tools: if self.provider.supports_tools() {
                    self.tools.model_definitions()
                } else {
                    Vec::new()
                },
                options: journal.options.clone(),
            };
            let started = Instant::now();
            let Some(response) = self
                .while_live(scope, lease, self.collect(&run, journal.turns, &request))
                .await?
            else {
                return Ok(TurnOutcome::Fenced);
            };
            let calls = calls_in(&response).count();
            journal.turns += 1;
            let turn_usage = TurnUsage {
                requested_provider: identity.requested_provider,
                requested_model: identity.requested_model,
                resolved_provider: identity.resolved_provider,
                resolved_model: identity.resolved_model,
                usage: response.usage,
                metadata: &response.metadata,
                tool_calls: calls,
                generation_time_ms: started.elapsed().as_millis(),
                estimated_cost: self.provider.estimate(response.usage),
            };

            // A partial or interrupted assistant reply never reaches this
            // branch. Checkpoint the full assistant turn before entering tools.
            let mut invalid_calls = false;
            match response.stop_reason {
                StopReason::ToolCalls => {
                    let already =
                        u32::try_from(journal.next_sequence.saturating_sub(1)).unwrap_or(u32::MAX);
                    invalid_calls = calls == 0
                        || !self.provider.supports_tools()
                        || u32::try_from(calls).is_err()
                        || already.saturating_add(u32::try_from(calls).unwrap_or(u32::MAX))
                            > self.budgets.max_steps;
                    if !invalid_calls {
                        journal.pending = Some(PendingTurn {
                            response: response.clone(),
                            results: vec![None; calls],
                        });
                    }
                }
                StopReason::Stop | StopReason::MaxTokens => {
                    let text = response.text();
                    journal.final_text = Some(if text.trim().is_empty() {
                        "I processed your request but didn't generate a text response.".into()
                    } else {
                        text
                    });
                }
                StopReason::Pause | StopReason::ContentFilter | StopReason::Unknown(_) => {
                    invalid_calls = true;
                }
            }
            if !self
                .write_state(scope, lease, &journal, Some(turn_usage))
                .await?
            {
                return Ok(TurnOutcome::Fenced);
            }
            if invalid_calls {
                return Err(laravel::Error::msg(
                    "Provider stopped outside the supported run or tool budget.",
                )
                .into());
            }
        }
    }

    /// Park unsettled approvals while processing the other calls from the
    /// same assistant turn. Provider history advances only when every result
    /// can be appended in the original call order.
    async fn run_tools(
        &self,
        scope: &WorkspaceScope,
        lease: Lease,
        guard: &ToolGuard<'_>,
        journal: &mut Journal,
    ) -> laravel::Result<Option<TurnOutcome>> {
        let pending = journal
            .pending
            .as_ref()
            .ok_or_else(|| laravel::Error::msg("Run has no pending assistant turn."))?;
        let calls: Vec<_> = calls_in(&pending.response).cloned().collect();
        if calls.len() != pending.results.len() || journal.next_sequence <= 0 {
            return Err(laravel::Error::msg("Run replay call ordering is invalid."));
        }
        let mut parked = Vec::new();
        for (index, call) in calls.iter().enumerate() {
            if journal
                .pending
                .as_ref()
                .is_some_and(|step| step.results[index].is_some())
            {
                continue;
            }
            let sequence = i32::try_from(index)
                .ok()
                .and_then(|offset| journal.next_sequence.checked_add(offset))
                .ok_or_else(|| laravel::Error::msg("Run tool sequence limit reached."))?;
            let slot = CallSlot {
                surface: Surface::Provider,
                sequence,
            };
            match Box::pin(self.tools.invoke(guard, slot, call)).await? {
                Invocation::Result(result) => {
                    if let Some(pending) = &mut journal.pending {
                        pending.results[index] = Some(result);
                    }
                    if !self.write_state(scope, lease, journal, None).await? {
                        return Ok(Some(TurnOutcome::Fenced));
                    }
                }
                Invocation::Parked(id) => parked.push(id),
                Invocation::Inactive => return Ok(Some(TurnOutcome::Fenced)),
            }
        }
        if !parked.is_empty() {
            return Ok(Some(TurnOutcome::Parked(parked)));
        }

        let pending = journal
            .pending
            .take()
            .ok_or_else(|| laravel::Error::msg("Run has no pending assistant turn."))?;
        let results: Option<Vec<_>> = pending.results.into_iter().collect();
        let results =
            results.ok_or_else(|| laravel::Error::msg("Run has unresolved tool calls."))?;
        journal.next_sequence = i32::try_from(results.len())
            .ok()
            .and_then(|count| journal.next_sequence.checked_add(count))
            .ok_or_else(|| laravel::Error::msg("Run tool sequence limit reached."))?;
        journal.messages.push(Message::Assistant {
            content: pending.response.content,
        });
        journal.messages.push(Message::Tool { results });
        if !self.write_state(scope, lease, journal, None).await? {
            return Ok(Some(TurnOutcome::Fenced));
        }
        Ok(None)
    }

    /// Tolerate a silent network connection without losing ownership or
    /// delaying cancellation until a provider eventually yields a delta.
    async fn while_live<T>(
        &self,
        scope: &WorkspaceScope,
        lease: Lease,
        operation: impl Future<Output = Result<T, AiError>>,
    ) -> Result<Option<T>, TurnFailure> {
        tokio::pin!(operation);
        let mut tick = time::interval(Duration::from_secs(5));
        tick.set_missed_tick_behavior(MissedTickBehavior::Delay);
        loop {
            tokio::select! {
                biased;
                _ = tick.tick() => {
                    if !runtime::checkpoint(scope, lease).await? {
                        return Ok(None);
                    }
                }
                output = &mut operation => return output.map(Some).map_err(TurnFailure::Provider),
            }
        }
    }

    /// Collect all provider blocks in their original order, publishing only
    /// visible deltas while waiting for the terminal Stop event.
    async fn collect(
        &self,
        run: &AgentRun,
        turn: u32,
        request: &ChatRequest,
    ) -> Result<ChatResponse, AiError> {
        match self.provider.turn(request).await? {
            ProviderTurn::Collected(response) => {
                if matches!(
                    response.stop_reason,
                    StopReason::Stop | StopReason::MaxTokens
                ) {
                    let text = response.text();
                    if !text.is_empty() {
                        self.deltas.publish(run, turn, DeltaKind::Text, &text);
                    }
                }
                Ok(response)
            }
            ProviderTurn::Streaming(mut stream) => {
                let mut collector = ResponseCollector::default();
                while let Some(event) = stream.next().await {
                    let event = event?;
                    match &event {
                        Event::TextDelta { delta, .. } => {
                            self.deltas.publish(run, turn, DeltaKind::Text, delta)
                        }
                        Event::ReasoningDelta { delta, .. } => {
                            self.deltas.publish(run, turn, DeltaKind::Reasoning, delta)
                        }
                        _ => {}
                    }
                    collector.push(&event);
                }
                collector.complete().ok_or(AiError::Interrupted)
            }
        }
    }

    /// Encrypt prompt, reasoning and tool evidence before any checkpoint write.
    async fn write_state(
        &self,
        scope: &WorkspaceScope,
        lease: Lease,
        journal: &Journal,
        usage: Option<TurnUsage<'_>>,
    ) -> laravel::Result<bool> {
        let plain = serde_json::to_string(journal)
            .map_err(|_| laravel::Error::msg("Run replay state could not be serialized."))?;
        let ciphertext = self
            .encrypter
            .encrypt_string(&plain)
            .map_err(|_| laravel::Error::msg("Run replay state could not be encrypted."))?;
        Box::pin(runtime::save_journal(scope, lease, ciphertext, usage)).await
    }
}

fn calls_in(response: &ChatResponse) -> impl Iterator<Item = &ToolCall> {
    response.content.iter().filter_map(|part| match part {
        AssistantPart::ToolCall { call } => Some(call),
        _ => None,
    })
}
