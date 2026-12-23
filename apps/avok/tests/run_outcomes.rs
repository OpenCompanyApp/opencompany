//! A person who asks an agent for something always gets an answer, also when the
//! run reaches a limit or fails. These tests drive the queued job end to end.

use std::sync::{
    Arc, Mutex,
    atomic::{AtomicU32, Ordering},
};

use app::{
    domains::{
        chat::{self, MessageActor, MessageDraft},
        events::EventLog,
        runtime::{
            approvals::WorkApprovalHook,
            tools::{
                Approval, ApprovalHook, CallPin, RunBudgets, Tool, ToolContext, ToolPolicy,
                ToolRegistry, ToolSource, ToolSpec,
            },
            turns::{DeltaKind, DeltaSink, ProviderTurn, TurnIdentity, TurnProvider},
            worker::{PreparedRun, ProcessAgentRun, RuntimeHost, RuntimeWorker},
        },
    },
    models::{
        chat::message_for_run,
        runtime::{self, Admission, AgentRun, ChatTrigger, RunKind, ToolPosition},
        workspace_scope::WorkspaceScope,
    },
};
use async_trait::async_trait;
use laravel::{crypt::Encrypter, str::Uuid, testing::prelude::*};
use opencompany_ai::{
    AiError, AssistantPart, ChatRequest, ChatResponse, InputPart, Message, ResponseMetadata,
    StopReason, ToolCall, ToolDefinition, ToolResult, Usage,
};
use opencompany_authz::{Decision, facts::ToolContext as PolicyContext, policy::ActionClass};
use serde_json::{Value, json};

/// What the fake model does on every turn.
#[derive(Clone, Copy)]
enum Script {
    /// Ask for this many tool calls, and say this when told to stop.
    KeepCalling(usize, &'static str),
    Fail(fn() -> AiError),
    Stop(fn() -> StopReason),
    /// The run cannot be prepared, for example without a configured model.
    Unprepared,
}

struct Host {
    script: Script,
    budgets: RunBudgets,
    executed: Arc<AtomicU32>,
    requests: Arc<Mutex<Vec<ChatRequest>>>,
}

#[async_trait]
impl ToolPolicy for Host {
    async fn context(
        &self,
        _: &ToolContext<'_>,
        _: &ToolSpec,
        _: &ToolCall,
    ) -> laravel::Result<PolicyContext> {
        Ok(PolicyContext::default())
    }
}

#[async_trait]
impl ApprovalHook for Host {
    async fn resolve(
        &self,
        context: &ToolContext<'_>,
        call: &ToolCall,
        position: &ToolPosition<'_>,
        pin: &CallPin,
        decision: &Decision,
    ) -> laravel::Result<Approval> {
        WorkApprovalHook
            .resolve(context, call, position, pin, decision)
            .await
    }
}

impl DeltaSink for Host {
    fn publish(&self, _: &AgentRun, _: u32, _: DeltaKind, _: &str) {}
}

#[async_trait]
impl RuntimeHost for Host {
    async fn prepare(&self, scope: &WorkspaceScope, _: &AgentRun) -> laravel::Result<PreparedRun> {
        if matches!(self.script, Script::Unprepared) {
            return Err(laravel::Error::msg("No model is configured."));
        }
        let mut registry = ToolRegistry::new(*scope);
        registry.register(Arc::new(Counter(Arc::clone(&self.executed))))?;
        Ok(PreparedRun {
            provider: Box::new(Model {
                script: self.script,
                requests: Arc::clone(&self.requests),
            }),
            registry,
            frame: ChatRequest::new("fixture", vec![Message::user("Check everything.")]),
            budgets: self.budgets,
        })
    }

    async fn delivered(&self, _: &WorkspaceScope, _: &AgentRun) -> laravel::Result<Option<String>> {
        Ok(None)
    }

    async fn deliver(
        &self,
        scope: &WorkspaceScope,
        run: &AgentRun,
        text: &str,
    ) -> laravel::Result<()> {
        chat::post_message(
            &EventLog::default(),
            MessageActor::Agent {
                workspace: scope,
                agent_id: run.agent_id.as_deref().ok_or_else(chat::not_found)?,
                on_behalf_of: run.on_behalf_of_user_id.as_deref(),
                run_id: Some(run.id),
            },
            run.channel_id.as_deref().ok_or_else(chat::not_found)?,
            MessageDraft::new(text, None, &[])?,
        )
        .await?;
        Ok(())
    }
}

/// Counts real executions, so a refused call is visible as a missing one.
struct Counter(Arc<AtomicU32>);

#[async_trait]
impl Tool for Counter {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            definition: ToolDefinition {
                name: "count".into(),
                description: "Count one call.".into(),
                parameters: json!({"type": "object", "additionalProperties": false}),
            },
            action_class: ActionClass::Read,
            source: ToolSource::BuiltIn,
            model_visible: true,
            definition_revision: None,
        }
    }

    async fn execute(&self, _: &ToolContext<'_>, _: Value) -> laravel::Result<Value> {
        Ok(json!(self.0.fetch_add(1, Ordering::SeqCst) + 1))
    }
}

struct Model {
    script: Script,
    requests: Arc<Mutex<Vec<ChatRequest>>>,
}

/// The runtime asks for a closing reply with a plain user message after the results.
fn told_to_stop(request: &ChatRequest) -> bool {
    matches!(
        request.messages.last(),
        Some(Message::User { content })
            if matches!(content.first(), Some(InputPart::Text { text }) if text.contains("limit for this run"))
    )
}

#[async_trait]
impl TurnProvider for Model {
    fn identity(&self) -> TurnIdentity<'_> {
        TurnIdentity {
            requested_provider: "fixture",
            requested_model: "fixture",
            resolved_provider: "fixture",
            resolved_model: "fixture",
        }
    }

    fn output_limit(&self) -> u32 {
        512
    }
    fn supports_tools(&self) -> bool {
        true
    }
    fn estimate(&self, _: Usage) -> Option<f64> {
        None
    }

    async fn turn(&self, request: &ChatRequest) -> Result<ProviderTurn, AiError> {
        let turn = {
            let mut requests = self.requests.lock().unwrap();
            requests.push(request.clone());
            requests.len()
        };
        let (content, stop_reason) = match self.script {
            Script::Fail(error) => return Err(error()),
            Script::Stop(reason) => (Vec::new(), reason()),
            Script::KeepCalling(_, closing) if told_to_stop(request) && !closing.is_empty() => (
                vec![AssistantPart::Text {
                    text: closing.into(),
                    signature: None,
                }],
                StopReason::Stop,
            ),
            Script::KeepCalling(calls, _) => (
                (0..calls)
                    .map(|index| AssistantPart::ToolCall {
                        call: ToolCall {
                            id: format!("call-{turn}-{index}"),
                            name: "count".into(),
                            arguments: json!({}),
                            signature: None,
                        },
                    })
                    .collect(),
                StopReason::ToolCalls,
            ),
            Script::Unprepared => unreachable!("the host refuses this run"),
        };
        Ok(ProviderTurn::Collected(ChatResponse {
            content,
            usage: Usage::default(),
            stop_reason,
            metadata: ResponseMetadata::default(),
        }))
    }
}

struct Outcome {
    run: AgentRun,
    reply: Option<String>,
    executed: u32,
    requests: Vec<ChatRequest>,
}

const AGENT: &str = "outcome-agent";
const HUMAN: &str = "outcome-human";
const CHANNEL: &str = "outcome-chat";

/// Seed one direct chat between a member and an agent with an unanswered message.
async fn conversation() -> laravel::Result<WorkspaceScope> {
    let workspace = Uuid::new_v4();
    laravel::db::query!(
        "INSERT INTO workspaces (id, name, slug) VALUES ({workspace}, 'Outcome', 'outcome')"
    )
    .statement()
    .await?;
    laravel::db::query!(
        "INSERT INTO users (id, name, type, status, workspace_id) VALUES
         ({AGENT}, 'Agent', 'agent', 'idle', {workspace}), ({HUMAN}, 'Human', 'human', 'idle', NULL)"
    )
    .statement()
    .await?;
    laravel::db::query!(
        "INSERT INTO workspace_members (id, workspace_id, user_id)
         VALUES (gen_random_uuid(), {workspace}, {HUMAN})"
    )
    .statement()
    .await?;
    laravel::db::query!(
        "INSERT INTO channels (id, name, type, workspace_id) VALUES ({CHANNEL}, 'Chat', 'dm', {workspace})"
    )
    .statement()
    .await?;
    laravel::db::query!(
        "INSERT INTO channel_members (id, channel_id, user_id, role) VALUES
         (gen_random_uuid(), {CHANNEL}, {AGENT}, 'member'), (gen_random_uuid(), {CHANNEL}, {HUMAN}, 'member')"
    )
    .statement()
    .await?;
    laravel::db::query!(
        "INSERT INTO messages (id, workspace_id, channel_id, author_id, content, created_at, timestamp)
         VALUES ('outcome-ask', {workspace}, {CHANNEL}, {HUMAN}, 'Check everything.', now(), now())"
    )
    .statement()
    .await?;
    Ok(WorkspaceScope::new(workspace))
}

fn trigger() -> ChatTrigger<'static> {
    ChatTrigger {
        message: "Check everything.",
        message_id: "outcome-ask",
        channel_id: CHANNEL,
        author_id: HUMAN,
        agent_id: AGENT,
    }
}

/// Answer that message through the queue with the given model behavior and limits.
async fn answer(
    app: &Application,
    script: Script,
    (max_steps, max_tool_calls): (u32, u32),
) -> laravel::Result<Outcome> {
    let scope = conversation().await?;
    let executed = Arc::new(AtomicU32::new(0));
    let requests = Arc::new(Mutex::new(Vec::new()));
    app.swap(RuntimeWorker {
        host: Arc::new(Host {
            script,
            budgets: RunBudgets {
                max_steps,
                max_tool_calls,
                max_output_tokens: 512,
                max_delegation_depth: 1,
            },
            executed: Arc::clone(&executed),
            requests: Arc::clone(&requests),
        }),
        encrypter: Encrypter::from_config(&laravel::config().app)?,
    });
    let id = ProcessAgentRun::queue_chat(&scope, &trigger()).await?;
    let requests = requests.lock().unwrap().clone();
    Ok(Outcome {
        run: runtime::find_run(&scope, id).await?.expect("stored run"),
        reply: message_for_run(&scope, CHANNEL, AGENT, id)
            .await?
            .map(|message| message.content),
        executed: executed.load(Ordering::SeqCst),
        requests,
    })
}

#[laravel::test]
async fn step_limit_ends_with_the_models_own_report(app: Application) -> laravel::Result<()> {
    let outcome = answer(
        &app,
        Script::KeepCalling(1, "I checked two of the five."),
        (2, 50),
    )
    .await?;
    assert_eq!(outcome.run.status, "completed");
    assert_eq!(outcome.executed, 2);
    assert_eq!(outcome.requests.len(), 3);
    // Providers reject a history of tool calls without the tool definitions.
    assert_eq!(outcome.requests[2].tools.len(), 1);
    assert_eq!(
        outcome.reply.as_deref(),
        Some(
            "I checked two of the five.\n\nI stopped here because one run is limited to 2 steps. \
             Reply if you want me to continue."
        )
    );
    Ok(())
}

#[laravel::test]
async fn tool_call_limit_runs_what_fits_and_answers_the_rest(
    app: Application,
) -> laravel::Result<()> {
    // The model ignores the request to stop, so the runtime writes the reply.
    let outcome = answer(&app, Script::KeepCalling(3, ""), (50, 4)).await?;
    assert_eq!(outcome.run.status, "completed");
    assert_eq!(outcome.executed, 4);
    assert_eq!(outcome.requests.len(), 3);
    let results: Vec<&ToolResult> = outcome.requests[2]
        .messages
        .iter()
        .filter_map(|message| match message {
            Message::Tool { results } => Some(results),
            _ => None,
        })
        .flatten()
        .collect();
    assert_eq!(results.len(), 6);
    assert!(results[..4].iter().all(|result| !result.is_error));
    assert!(results[4..].iter().all(|result| result.is_error));
    assert_eq!(
        outcome.reply.as_deref(),
        Some(
            "I could not finish this.\n\nI stopped here because one run is limited to 4 tool \
             calls. Reply if you want me to continue."
        )
    );
    Ok(())
}

/// Nobody has to open a log to learn that the agent will not answer.
#[laravel::test]
async fn failed_runs_answer_in_the_conversation(app: Application) -> laravel::Result<()> {
    for (script, record, reply) in [
        (
            Script::Unprepared,
            "Run preparation failed.",
            "I could not start on this.",
        ),
        (
            Script::Fail(|| AiError::Auth),
            "AI provider authentication or authorization failed",
            "refused the saved credentials",
        ),
        (
            Script::Stop(|| StopReason::ContentFilter),
            "AI provider content policy blocked the request",
            "content policy",
        ),
        (
            Script::Stop(|| StopReason::Unknown("new".into())),
            "Run failed before completion.",
            "Something went wrong on my side",
        ),
    ] {
        let outcome = answer(&app, script, (4, 4)).await?;
        assert_eq!(outcome.run.status, "failed");
        assert_eq!(outcome.run.last_error.as_deref(), Some(record));
        let said = outcome.reply.expect("the agent answers");
        assert!(said.contains(reply), "{said}");
        // Every case starts from the same fresh conversation.
        laravel::db::query!("DELETE FROM workspaces")
            .delete()
            .await?;
        laravel::db::query!("DELETE FROM users").delete().await?;
    }
    Ok(())
}

/// A person who cancels does not also get an apology.
#[laravel::test]
async fn cancelled_runs_stay_quiet_when_they_fail(_app: Application) -> laravel::Result<()> {
    let scope = conversation().await?;
    let task = Uuid::new_v4();
    let workspace = scope.id();
    laravel::db::query!(
        "INSERT INTO tasks (id, workspace_id, title, priority, agent_id, requester_id, channel_id)
         VALUES ({task}, {workspace}, 'Check', 'medium', {AGENT}, {HUMAN}, {CHANNEL})"
    )
    .statement()
    .await?;
    let id = runtime::ensure_run(&scope, task, RunKind::AssignedTask, Uuid::new_v4()).await?;
    let Admission::Acquired(lease) = runtime::admit(&scope, id).await? else {
        panic!("initial admission");
    };
    runtime::cancel(&scope, id).await?;
    let told = AtomicU32::new(0);
    assert!(
        runtime::fail(&scope, lease, "Run failed before completion.", async |_| {
            told.fetch_add(1, Ordering::SeqCst);
            Ok(())
        })
        .await?
    );
    assert_eq!(told.load(Ordering::SeqCst), 0);
    let run = runtime::find_run(&scope, id).await?.expect("stored run");
    assert_eq!(run.status, "cancelled");
    assert_eq!(run.last_error, None);
    Ok(())
}
