//! Native queue entry point. The durable run owns the semantic retry budget
//! and concurrency, while Laravel owns reservation, retry delay and shutdown.

use std::{sync::Arc, time::Duration};

use async_trait::async_trait;
use laravel::{
    container::Inject,
    crypt::Encrypter,
    queue::{Attempt, Queueable, job},
    str::Uuid,
    time::ToSpan,
};
use opencompany_ai::{ChatRequest, Message};

use crate::{
    domains::events::Gateway,
    models::{
        runtime::{self, Admission, AgentRun, ChatTrigger, RunKind, RunState},
        workspace_scope::WorkspaceScope,
    },
};

use super::{
    failure::{self, Failure},
    realtime::ReplyStream,
    tools::{ApprovalHook, RunBudgets, ToolPolicy, ToolRegistry},
    turns::{DeltaSink, TurnFailure, TurnLoop, TurnOutcome, TurnProvider},
};

/// Services shared by chat responses and assigned tasks. Implementations
/// authorize channel and identity reads before providing the prompt frame.
#[async_trait]
pub trait RuntimeHost: ToolPolicy + ApprovalHook + DeltaSink {
    async fn prepare(&self, scope: &WorkspaceScope, run: &AgentRun)
    -> laravel::Result<PreparedRun>;

    /// Look for a committed response before opening a provider connection.
    /// The messenger adapter must scope this lookup by channel and run ID.
    async fn delivered(
        &self,
        scope: &WorkspaceScope,
        run: &AgentRun,
    ) -> laravel::Result<Option<String>>;

    /// Write or detect one correlated local chat response. Called within the
    /// completion transaction. Assigned tasks may complete without a message.
    async fn deliver(
        &self,
        scope: &WorkspaceScope,
        run: &AgentRun,
        text: &str,
    ) -> laravel::Result<()>;
}

/// Every physical job uses one contained workspace snapshot and one provider.
pub struct PreparedRun {
    pub provider: Box<dyn TurnProvider>,
    pub registry: ToolRegistry,
    pub frame: ChatRequest,
    pub budgets: RunBudgets,
}

/// Runtime service resolved in a new app context for every queued attempt.
pub struct RuntimeWorker {
    pub host: Arc<dyn RuntimeHost>,
    pub encrypter: Encrypter,
}

/// Build the assigned-task user block from its scoped, durable description.
pub async fn assigned_task_message(
    scope: &WorkspaceScope,
    run: &AgentRun,
) -> laravel::Result<Message> {
    runtime::task_prompt(scope, run).await.map(Message::user)
}

/// Physical job payload contains stable IDs, never messages, principals or keys.
#[derive(Queueable)]
pub struct ProcessAgentRun {
    workspace: Uuid,
    run: Uuid,
}

impl ProcessAgentRun {
    /// Enqueue a response for a message already stored and authorized by chat.
    pub async fn queue_chat(
        scope: &WorkspaceScope,
        trigger: &ChatTrigger<'_>,
    ) -> laravel::Result<Uuid> {
        let run = Self::plan_chat(scope, trigger).await?;
        Self::publish(scope, run).await?;
        Ok(run)
    }

    /// Create a response task and dispatch key in the caller's transaction.
    /// The caller can publish the queue delivery after the message commits.
    pub(crate) async fn plan_chat(
        scope: &WorkspaceScope,
        trigger: &ChatTrigger<'_>,
    ) -> laravel::Result<Uuid> {
        let task = runtime::ensure_chat_task(scope, trigger).await?;
        runtime::ensure_run(scope, task, RunKind::Chat, Uuid::new_v4()).await
    }

    /// Resolve a task to its unique run, then dispatch a physical delivery.
    /// Calling again after an interrupted enqueue preserves logical identity.
    pub async fn queue(
        scope: &WorkspaceScope,
        task: Uuid,
        kind: RunKind,
        dispatch_key: Uuid,
    ) -> laravel::Result<Uuid> {
        let run = runtime::ensure_run(scope, task, kind, dispatch_key).await?;
        Self::publish(scope, run).await?;
        Ok(run)
    }

    /// Publish at most one recent queue delivery for the durable run ID.
    pub(crate) async fn publish(scope: &WorkspaceScope, run: Uuid) -> laravel::Result<()> {
        if runtime::reserve_dispatch(scope, run).await? {
            Self {
                workspace: scope.id(),
                run,
            }
            .dispatch()
            .await?;
        }
        Ok(())
    }

    /// Re-enter a waiting logical attempt after an explicit human resume.
    pub async fn queue_resume(scope: &WorkspaceScope, run: Uuid) -> laravel::Result<bool> {
        if !runtime::resume(scope, run).await? {
            return Ok(false);
        }
        Self::publish(scope, run).await?;
        Ok(true)
    }

    /// Resume work after a human approval resolution. This cannot lift an
    /// independent manual pause. A resolution on a live run gets a delayed job
    /// to handle the race with its transition into approval wait.
    pub async fn queue_approval_resume(scope: &WorkspaceScope, run: Uuid) -> laravel::Result<bool> {
        if runtime::resume_approval(scope, run).await? {
            Self::publish(scope, run).await?;
            return Ok(true);
        }
        let Some(current) = runtime::find_run(scope, run).await? else {
            return Ok(false);
        };
        if current.status != "running" {
            return Ok(false);
        }
        ResumeAgentRun {
            workspace: scope.id(),
            run,
        }
        .dispatch()
        .delay(1.seconds())
        .await?;
        Ok(true)
    }
}

#[job(name = "opencompany.runtime.process", retry_for = 24.hours(), timeout = 30.minutes())]
impl ProcessAgentRun {
    /// Rebuild the validated workspace view and claim a logical attempt before
    /// opening model transport or calling a tool.
    async fn handle(self, worker: Inject<RuntimeWorker>, attempt: &Attempt) -> laravel::Result<()> {
        let scope = WorkspaceScope::new(self.workspace);
        let lease = match runtime::admit(&scope, self.run).await? {
            Admission::Acquired(lease) => lease,
            Admission::Busy => {
                attempt.release(15.seconds());
                return Ok(());
            }
            Admission::Sleeping(seconds) => {
                let seconds = i64::try_from(seconds.min(3600)).unwrap_or(3600);
                attempt.release(seconds.seconds());
                return Ok(());
            }
            Admission::Inactive => return Ok(()),
        };
        let Some(run) = runtime::find_run(&scope, self.run).await? else {
            return Ok(());
        };
        if run.kind == "routine_script" {
            return Box::pin(crate::domains::routines::execution::run_script(
                &scope, &run, lease,
            ))
            .await;
        }
        let routine = run.kind == "routine_agent";
        if routine {
            let task = runtime::task_for(&scope, &run).await?;
            if Box::pin(crate::domains::routines::execution::live_definition(
                &scope, &run, &task,
            ))
            .await?
            .is_none()
            {
                runtime::settle(&scope, lease, RunState::Cancelled, None).await?;
                return Ok(());
            }
        }
        let host = worker.host.as_ref();
        if !routine && let Some(text) = host.delivered(&scope, &run).await? {
            runtime::complete(&scope, lease, &text, async |_| Ok(())).await?;
            return Ok(());
        }
        let prepared = match host.prepare(&scope, &run).await {
            Ok(prepared) => prepared,
            Err(error) => {
                tracing::error!(run.id = %run.id, %error, "Agent run could not be prepared");
                failure::finish(&scope, lease, &run, host, failure::PREPARATION).await?;
                return Ok(());
            }
        };
        let gateway = laravel::resolve::<Gateway>().await?;
        let (draft, preview) =
            match crate::domains::telegram::drafts::DraftPreview::open(&scope, &run).await {
                Ok(Some((draft, preview))) => (Some(draft), Some(preview)),
                _ => (None, None),
            };
        let reply = ReplyStream::new(&gateway, &scope, &run, host, draft.as_ref());
        let runner = TurnLoop {
            provider: prepared.provider.as_ref(),
            tools: &prepared.registry,
            policy: host,
            approvals: host,
            deltas: &reply,
            encrypter: &worker.encrypter,
            budgets: prepared.budgets,
        };
        let execute = runner.execute(&scope, lease, prepared.frame);
        tokio::pin!(execute);
        let outcome = tokio::select! {
            result = &mut execute => result,
            () = crate::domains::telegram::drafts::DraftPreview::drive(preview) => execute.as_mut().await,
        };
        match outcome {
            Ok(TurnOutcome::Ready(text)) => {
                // Commit message/event and terminal bookkeeping together. A
                // failure leaves the encrypted final text ready for a retry.
                match runtime::complete(&scope, lease, &text, async |run| {
                    if routine {
                        Ok(())
                    } else {
                        host.deliver(&scope, run, &text).await?;
                        Box::pin(crate::domains::telegram::deliver::record_reply(&scope, run)).await
                    }
                })
                .await
                {
                    Ok(true) => reply.close(true),
                    Ok(false) => {
                        runtime::settle(&scope, lease, RunState::Waiting, None).await?;
                        reply.close(true);
                    }
                    Err(error) => {
                        tracing::error!(run.id = %run.id, %error, "Agent reply could not be delivered");
                        let state = if lease.attempt() < run.max_attempts {
                            RunState::Retrying
                        } else {
                            RunState::Failed
                        };
                        if runtime::settle(
                            &scope,
                            lease,
                            state,
                            Some("Agent response delivery could not commit."),
                        )
                        .await?
                            && state == RunState::Retrying
                        {
                            attempt.release(15.seconds());
                        }
                    }
                }
            }
            Ok(TurnOutcome::Parked(approvals)) => {
                if runtime::settle(&scope, lease, RunState::Waiting, Some("approval_required"))
                    .await?
                {
                    // Work owns the committed requests even if the notification fails.
                    let _ = Box::pin(crate::domains::telegram::approvals::notify(
                        &scope, &run, &approvals,
                    ))
                    .await;
                }
                reply.close(true);
            }
            Ok(TurnOutcome::Fenced) => {
                runtime::settle(&scope, lease, RunState::Waiting, None).await?;
                reply.close(true);
            }
            Err(TurnFailure::Provider(error)) => {
                let record = error.to_string();
                if error.is_retryable() && lease.attempt() < run.max_attempts {
                    tracing::warn!(run.id = %run.id, %error, "Agent run will retry its AI provider");
                    if runtime::settle(&scope, lease, RunState::Retrying, Some(&record)).await? {
                        let delay = error.retry_after().unwrap_or(Duration::from_secs(15));
                        attempt.release(
                            i64::try_from(delay.as_secs().clamp(1, 900))
                                .unwrap_or(900)
                                .seconds(),
                        );
                    }
                } else {
                    tracing::error!(run.id = %run.id, %error, "Agent run failed at its AI provider");
                    let failure = Failure {
                        record: &record,
                        reply: failure::provider_reply(&error),
                    };
                    failure::finish(&scope, lease, &run, host, failure).await?;
                }
            }
            Err(TurnFailure::Runtime(error)) => {
                tracing::error!(run.id = %run.id, %error, "Agent run failed");
                failure::finish(&scope, lease, &run, host, failure::RUNTIME).await?;
            }
        }
        Ok(())
    }
}

/// Recheck a resume that arrived while an earlier attempt still held the
/// lease. A human response can race with the runtime's waiting transition.
#[derive(Queueable)]
struct ResumeAgentRun {
    workspace: Uuid,
    run: Uuid,
}

#[job(name = "opencompany.runtime.resume", retry_for = 1.hours())]
impl ResumeAgentRun {
    /// Wake a parked run without consuming a semantic attempt or competing
    /// with the current lease owner.
    async fn handle(self, attempt: &Attempt) -> laravel::Result<()> {
        let scope = WorkspaceScope::new(self.workspace);
        let Some(run) = runtime::find_run(&scope, self.run).await? else {
            return Ok(());
        };
        if run.status == "running" {
            attempt.release(5.seconds());
        } else if runtime::resume_approval(&scope, self.run).await? {
            ProcessAgentRun::publish(&scope, self.run).await?;
        }
        Ok(())
    }
}
