//! Exercise durable run admission and control through the scoped repository.

#[path = "support/code_mode_eval.rs"]
mod code_mode_eval;
#[path = "support/openapi.rs"]
mod openapi;
mod support;

use app::models::{
    runtime::{self, Admission, RunKind, RunState},
    workspace_scope::WorkspaceScope,
};
use laravel::{str::Uuid, testing::prelude::Application, time::Timestamp};

#[laravel::test]
async fn production_host_delivers_to_the_original_thread_once(
    app: Application,
) -> laravel::Result<()> {
    use app::{domains::runtime::worker::RuntimeWorker, models::chat::message_for_run};

    let (scope, foreign, task, _) = fixtures().await?;
    let workspace = scope.id();
    laravel::db::query!(
        "INSERT INTO channels (id, name, type, workspace_id)
         VALUES ('runtime-chat', 'Runtime chat', 'dm', {workspace})"
    )
    .statement()
    .await?;
    laravel::db::query!(
        "INSERT INTO channel_members (id, channel_id, user_id, role)
         VALUES (gen_random_uuid(), 'runtime-chat', 'runtime-agent', 'member'),
                (gen_random_uuid(), 'runtime-chat', 'runtime-human', 'member')"
    )
    .statement()
    .await?;
    laravel::db::query!(
        "INSERT INTO messages
            (id, workspace_id, channel_id, author_id, content, created_at, timestamp)
         VALUES ('runtime-parent', {workspace}, 'runtime-chat', 'runtime-human', 'Original thread', now(), now())"
    )
    .statement()
    .await?;
    laravel::db::query!(
        "INSERT INTO messages
            (id, workspace_id, channel_id, author_id, content, reply_to_id, created_at, timestamp)
         VALUES ('runtime-trigger', {workspace}, 'runtime-chat', 'runtime-human', 'Follow-up question', 'runtime-parent', now(), now())"
    )
    .statement()
    .await?;
    laravel::db::query!(
        "UPDATE tasks SET channel_id = 'runtime-chat', trigger_message_id = 'runtime-trigger'
         WHERE id = {task} AND workspace_id = {workspace}"
    )
    .statement()
    .await?;
    let id = runtime::ensure_run(&scope, task, RunKind::Chat, Uuid::new_v4()).await?;
    let run = runtime::find_run(&scope, id).await?.expect("run exists");
    // Framework wiring supplies the concrete messenger, with no fixture host.
    let worker = app.resolve::<RuntimeWorker>().await;
    assert!(worker.host.delivered(&scope, &run).await?.is_none());
    assert!(
        worker
            .host
            .deliver(&foreign, &run, "Foreign result")
            .await
            .is_err()
    );
    worker.host.deliver(&scope, &run, "Original result").await?;
    worker
        .host
        .deliver(&scope, &run, "Duplicate result")
        .await?;
    let message = message_for_run(&scope, "runtime-chat", "runtime-agent", id)
        .await?
        .expect("delivered chat result");
    assert_eq!(message.reply_to_id.as_deref(), Some("runtime-parent"));
    assert_eq!(message.content, "Original result");
    assert_eq!(
        worker.host.delivered(&scope, &run).await?.as_deref(),
        Some("Original result")
    );
    Ok(())
}

#[laravel::test]
async fn duplicates_and_overlap_do_not_consume_attempts(_app: Application) -> laravel::Result<()> {
    let (scope, foreign, task, next_task) = fixtures().await?;
    let dispatch = Uuid::new_v4();
    let run = runtime::ensure_run(&scope, task, RunKind::AssignedTask, dispatch).await?;
    assert_eq!(
        runtime::ensure_run(&scope, task, RunKind::AssignedTask, Uuid::new_v4()).await?,
        run,
    );
    let next =
        runtime::ensure_run(&scope, next_task, RunKind::AssignedTask, Uuid::new_v4()).await?;
    // The same IDs must not resolve or mutate from the other workspace.
    assert!(runtime::find_run(&foreign, run).await?.is_none());
    assert_eq!(runtime::admit(&foreign, run).await?, Admission::Inactive);
    assert!(!runtime::cancel(&foreign, run).await?);
    assert!(
        runtime::ensure_run(&foreign, task, RunKind::AssignedTask, dispatch)
            .await
            .is_err()
    );

    let Admission::Acquired(lease) = runtime::admit(&scope, run).await? else {
        panic!("initial admission");
    };
    assert_eq!(lease.attempt(), 1);
    assert_eq!(runtime::admit(&scope, run).await?, Admission::Busy);
    assert_eq!(runtime::admit(&scope, next).await?, Admission::Busy);
    assert_eq!(
        runtime::find_run(&scope, next)
            .await?
            .unwrap()
            .attempt_count,
        0
    );

    // Cancel is durable before the owner acknowledges it. Until then another
    // run cannot enter while the old worker might still be inside a tool call.
    assert!(runtime::cancel(&scope, run).await?);
    assert_eq!(runtime::admit(&scope, next).await?, Admission::Busy);
    assert!(!runtime::checkpoint(&scope, lease).await?);
    assert!(runtime::settle(&scope, lease, RunState::Completed, None).await?);
    assert_eq!(
        runtime::find_run(&scope, run).await?.unwrap().status,
        "cancelled"
    );
    assert_eq!(runtime::admit(&scope, run).await?, Admission::Inactive);
    assert!(matches!(
        runtime::admit(&scope, next).await?,
        Admission::Acquired(_)
    ));
    Ok(())
}

#[laravel::test]
async fn expired_owner_is_fenced_and_reconciled(_app: Application) -> laravel::Result<()> {
    let (scope, foreign, task, next_task) = fixtures().await?;
    let run = runtime::ensure_run(&scope, task, RunKind::AssignedTask, Uuid::new_v4()).await?;
    let next =
        runtime::ensure_run(&scope, next_task, RunKind::AssignedTask, Uuid::new_v4()).await?;
    let Admission::Acquired(lease) = runtime::admit(&scope, run).await? else {
        panic!("initial admission");
    };
    let expired = Timestamp::now().as_second() - 1;
    laravel::db::query!("UPDATE agent_runs SET lease_until_epoch = {expired} WHERE id = {run}")
        .statement()
        .await?;
    assert_eq!(runtime::reconcile(&foreign).await?, 0);
    assert!(!runtime::checkpoint(&scope, lease).await?);
    assert!(!runtime::settle(&scope, lease, RunState::Completed, None).await?);
    assert_eq!(runtime::reconcile(&scope).await?, 1);
    assert_eq!(
        runtime::find_run(&scope, run).await?.unwrap().status,
        "failed"
    );
    assert!(matches!(
        runtime::admit(&scope, next).await?,
        Admission::Acquired(_)
    ));
    Ok(())
}

async fn fixtures() -> laravel::Result<(WorkspaceScope, WorkspaceScope, Uuid, Uuid)> {
    let owner = Uuid::new_v4();
    let foreign = Uuid::new_v4();
    let task = Uuid::new_v4();
    let next = Uuid::new_v4();
    laravel::db::query!(
        "INSERT INTO workspaces (id, name, slug) VALUES ({owner}, 'Owner', 'owner'),
         ({foreign}, 'Foreign', 'foreign')"
    )
    .statement()
    .await?;
    laravel::db::query!(
        "INSERT INTO users (id, name, type, status, workspace_id) VALUES
         ('runtime-agent', 'Runtime Agent', 'agent', 'idle', {owner}),
         ('runtime-human', 'Runtime Human', 'human', 'idle', NULL)"
    )
    .statement()
    .await?;
    laravel::db::query!(
        "INSERT INTO workspace_members (id, workspace_id, user_id)
         VALUES (gen_random_uuid(), {owner}, 'runtime-human')"
    )
    .statement()
    .await?;
    laravel::db::query!(
        "INSERT INTO tasks (id, workspace_id, title, priority, agent_id, requester_id) VALUES
         ({task}, {owner}, 'First task', 'medium', 'runtime-agent', 'runtime-human'),
         ({next}, {owner}, 'Next task', 'medium', 'runtime-agent', 'runtime-human')"
    )
    .statement()
    .await?;
    Ok((
        WorkspaceScope::new(owner),
        WorkspaceScope::new(foreign),
        task,
        next,
    ))
}

#[laravel::test]
async fn tool_claims_replay_only_definitive_identical_results(
    _app: Application,
) -> laravel::Result<()> {
    use runtime::{Claim, ToolPosition};

    let (scope, foreign, task, _) = fixtures().await?;
    let run = runtime::ensure_run(&scope, task, RunKind::AssignedTask, Uuid::new_v4()).await?;
    let Admission::Acquired(lease) = runtime::admit(&scope, run).await? else {
        panic!("initial admission");
    };
    let signature = "a".repeat(64);
    let divergent = "b".repeat(64);
    let position = |sequence, signature| ToolPosition {
        surface: "provider",
        sequence,
        name: "test_tool",
        signature,
        invocation: "call_1",
    };
    // A lease from another workspace cannot reserve or finish a slot.
    assert_eq!(
        runtime::claim_tool(&foreign, lease, position(1, &signature)).await?,
        Claim::Inactive
    );
    let Claim::Fresh(call) = runtime::claim_tool(&scope, lease, position(1, &signature)).await?
    else {
        panic!("fresh tool slot");
    };
    assert!(!runtime::finish_tool(&foreign, lease, call, Some("foreign".into())).await?);
    assert!(runtime::finish_tool(&scope, lease, call, Some("encrypted".into())).await?);
    assert_eq!(
        runtime::claim_tool(&scope, lease, position(1, &signature)).await?,
        Claim::Replay("encrypted".into())
    );
    assert_eq!(
        runtime::claim_tool(&scope, lease, position(1, &divergent)).await?,
        Claim::Ambiguous
    );
    assert_eq!(
        runtime::claim_tool(&scope, lease, position(1, &signature)).await?,
        Claim::Ambiguous
    );

    // If a worker stops after claiming, the ledger cannot tell whether the
    // remote system processed a call. Even identical input is ambiguous.
    assert!(matches!(
        runtime::claim_tool(&scope, lease, position(2, &signature)).await?,
        Claim::Fresh(_)
    ));
    assert_eq!(
        runtime::claim_tool(&scope, lease, position(2, &signature)).await?,
        Claim::Ambiguous
    );
    let count =
        laravel::db::query!("SELECT count(*) AS total FROM task_steps WHERE task_id = {task}")
            .select_one()
            .await?
            .unwrap()
            .try_get::<i64>("total")?;
    assert_eq!(count, 1);
    let workspace = scope.id();
    let events = laravel::db::query!(
        "SELECT count(*) AS total FROM workspace_events
         WHERE workspace_id = {workspace} AND type = 'run.tool_completed'"
    )
    .select_one()
    .await?
    .unwrap()
    .try_get::<i64>("total")?;
    assert_eq!(events, 1);
    Ok(())
}

#[laravel::test]
async fn pause_drains_before_resume_and_keeps_attempt(_app: Application) -> laravel::Result<()> {
    use runtime::{Claim, ToolPosition};

    let (scope, foreign, task, _) = fixtures().await?;
    let run = runtime::ensure_run(&scope, task, RunKind::AssignedTask, Uuid::new_v4()).await?;
    let Admission::Acquired(first) = runtime::admit(&scope, run).await? else {
        panic!("initial admission");
    };
    let signature = "a".repeat(64);
    let position = |sequence| ToolPosition {
        surface: "provider",
        sequence,
        name: "test_tool",
        signature: &signature,
        invocation: "call_1",
    };
    let Claim::Fresh(call) = runtime::claim_tool(&scope, first, position(1)).await? else {
        panic!("initial tool claim");
    };
    assert!(!runtime::pause(&foreign, run).await?);
    assert!(runtime::pause(&scope, run).await?);
    // Pause cannot enqueue another owner while the previous call is draining.
    assert!(!runtime::resume(&scope, run).await?);
    assert!(!runtime::checkpoint(&scope, first).await?);
    assert_eq!(
        runtime::claim_tool(&scope, first, position(2)).await?,
        Claim::Inactive,
    );
    assert!(runtime::finish_tool(&scope, first, call, Some("encrypted".into())).await?);
    assert!(runtime::settle(&scope, first, RunState::Completed, None).await?);
    assert!(!runtime::resume(&foreign, run).await?);
    assert!(!runtime::resume_approval(&scope, run).await?);
    assert!(runtime::resume(&scope, run).await?);
    let Admission::Acquired(resumed) = runtime::admit(&scope, run).await? else {
        panic!("resume admission");
    };
    assert_eq!(resumed.attempt(), first.attempt());
    assert!(!runtime::checkpoint(&scope, first).await?);
    assert!(runtime::checkpoint(&scope, resumed).await?);
    assert_eq!(
        runtime::claim_tool(&scope, resumed, position(1)).await?,
        Claim::Replay("encrypted".into()),
    );
    Ok(())
}

mod loop_tests {
    #[cfg(target_os = "linux")]
    mod agent_files;
    #[cfg(target_os = "linux")]
    mod vfs_data;

    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };

    use app::domains::runtime::{
        approvals::WorkApprovalHook,
        tools::{RunBudgets, Tool, ToolContext, ToolPolicy, ToolRegistry, ToolSource, ToolSpec},
        turns::{
            DeltaKind, DeltaSink, ProviderTurn, TurnFailure, TurnIdentity, TurnLoop, TurnOutcome,
            TurnProvider,
        },
    };
    use async_trait::async_trait;
    use laravel::{
        config::app::App,
        crypt::{Cipher, Encrypter},
        str::Uuid,
        testing::prelude::Application,
    };
    use opencompany_ai::{
        AiError, AssistantPart, ChatRequest, Event, Message, ReasoningBlock, ReasoningReplay,
        StopReason, ToolCall, ToolDefinition, Usage,
    };
    use opencompany_authz::{facts::ToolContext as PolicyContext, policy::ActionClass};
    use serde_json::{Value, json};

    use super::{Admission, RunKind, RunState, fixtures, runtime};

    struct FakeProvider {
        calls: AtomicUsize,
        nested: bool,
    }

    #[async_trait]
    impl TurnProvider for FakeProvider {
        fn identity(&self) -> TurnIdentity<'_> {
            TurnIdentity {
                requested_provider: "fake",
                requested_model: "fake-model",
                resolved_provider: "fake",
                resolved_model: "fake-model",
            }
        }

        fn output_limit(&self) -> u32 {
            100
        }
        fn supports_tools(&self) -> bool {
            true
        }
        fn estimate(&self, _: Usage) -> Option<f64> {
            Some(0.000002)
        }

        async fn turn(&self, request: &ChatRequest) -> Result<ProviderTurn, AiError> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            let stop;
            let mut events = Vec::new();
            if let Some(Message::Tool { results }) = request.messages.last() {
                assert_eq!(results.len(), 2);
                assert_eq!(
                    results[0].name,
                    if self.nested {
                        "vfs_exec"
                    } else {
                        "needs_approval"
                    }
                );
                if self.nested {
                    assert_eq!(results[0].output["data"]["stdout"], "\"tool content\"\n");
                }
                assert_eq!(results[1].name, "read_only");
                assert_eq!(results[0].output["trust"], "untrusted");
                assert_eq!(results[1].output["data"], "tool content");
                assert!(matches!(
                    request.messages.get(request.messages.len() - 2),
                    Some(Message::Assistant { content }) if matches!(
                        content.first(), Some(AssistantPart::Reasoning { block })
                            if block.replay == Some(ReasoningReplay::AnthropicSignature("signed-reasoning".into()))
                    )
                ));
                events.push(Event::TextDelta {
                    index: 0,
                    delta: "Done.".into(),
                });
                stop = StopReason::Stop;
            } else {
                events.push(Event::ReasoningDelta {
                    index: 0,
                    delta: "Plan.".into(),
                });
                events.push(Event::ReasoningEnd {
                    index: 0,
                    block: ReasoningBlock {
                        text: "Plan.".into(),
                        replay: Some(ReasoningReplay::AnthropicSignature(
                            "signed-reasoning".into(),
                        )),
                    },
                });
                let first = if self.nested {
                    "vfs_exec"
                } else {
                    "needs_approval"
                };
                for (index, name) in [first, "read_only"].into_iter().enumerate() {
                    events.push(Event::ToolCallEnd {
                        index: index + 1,
                        call: ToolCall {
                            id: format!("call_{index}"),
                            name: name.into(),
                            arguments: if name == "vfs_exec" {
                                json!({"command": "/bin/needs_approval"})
                            } else {
                                json!({})
                            },
                            signature: None,
                        },
                    });
                }
                stop = StopReason::ToolCalls;
            }
            events.push(Event::Usage {
                usage: Usage {
                    input: 5,
                    output: 2,
                    ..Usage::default()
                },
            });
            events.push(Event::Stop { reason: stop });
            Ok(ProviderTurn::Streaming(Box::pin(
                futures_util::stream::iter(events.into_iter().map(Ok)),
            )))
        }
    }

    struct FakeTool {
        name: &'static str,
        class: ActionClass,
        calls: AtomicUsize,
    }

    #[async_trait]
    impl Tool for FakeTool {
        fn spec(&self) -> ToolSpec {
            ToolSpec {
                definition: ToolDefinition {
                    name: self.name.into(),
                    description: "Test a runtime tool call".into(),
                    parameters: json!({"type": "object", "additionalProperties": false}),
                },
                action_class: self.class,
                source: ToolSource::BuiltIn,
                model_visible: true,
                definition_revision: None,
            }
        }

        async fn execute(&self, _: &ToolContext<'_>, _: Value) -> laravel::Result<Value> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            Ok(json!("tool content"))
        }
    }

    pub(super) struct FakeGovernance;

    #[async_trait]
    impl ToolPolicy for FakeGovernance {
        async fn context(
            &self,
            _: &ToolContext<'_>,
            _: &ToolSpec,
            _: &ToolCall,
        ) -> laravel::Result<PolicyContext> {
            Ok(PolicyContext::default())
        }
    }

    #[derive(Default)]
    pub(super) struct CaptureDeltas {
        text: AtomicUsize,
        reasoning: AtomicUsize,
    }

    impl DeltaSink for CaptureDeltas {
        fn publish(&self, _: &runtime::AgentRun, _: u32, kind: DeltaKind, _: &str) {
            match kind {
                DeltaKind::Text => self.text.fetch_add(1, Ordering::SeqCst),
                DeltaKind::Reasoning => self.reasoning.fetch_add(1, Ordering::SeqCst),
            };
        }
    }

    pub(super) fn failure(error: TurnFailure) -> laravel::Error {
        match error {
            TurnFailure::Runtime(error) => error,
            TurnFailure::Provider(error) => error.into(),
        }
    }

    /// Stream one (or several discovered) authored Ruby test calls through
    /// the provider entry point and capture the model-visible results.
    pub(super) struct RubyProvider {
        pub(super) source: String,
        pub(super) output: std::sync::Mutex<Value>,
    }

    #[async_trait]
    impl TurnProvider for RubyProvider {
        fn identity(&self) -> TurnIdentity<'_> {
            TurnIdentity {
                requested_provider: "fixture",
                requested_model: "fixture",
                resolved_provider: "fixture",
                resolved_model: "fixture",
            }
        }

        fn output_limit(&self) -> u32 {
            500
        }

        fn supports_tools(&self) -> bool {
            true
        }

        fn estimate(&self, _: Usage) -> Option<f64> {
            None
        }

        async fn turn(&self, request: &ChatRequest) -> Result<ProviderTurn, AiError> {
            let (event, reason) = if let Some(Message::Tool { results }) = request.messages.last() {
                *self.output.lock().expect("capture") = results[0].output["data"].clone();
                (
                    Event::TextDelta {
                        index: 0,
                        delta: "Done.".into(),
                    },
                    StopReason::Stop,
                )
            } else {
                assert!(
                    request
                        .tools
                        .iter()
                        .any(|tool| tool.name == "code_read_doc")
                );
                (
                    Event::ToolCallEnd {
                        index: 0,
                        call: ToolCall {
                            id: "agent-code".into(),
                            name: "code_exec".into(),
                            arguments: json!({"code": self.source}),
                            signature: None,
                        },
                    },
                    StopReason::ToolCalls,
                )
            };
            let events = [event, Event::Stop { reason }];
            Ok(ProviderTurn::Streaming(Box::pin(
                futures_util::stream::iter(events.into_iter().map(Ok)),
            )))
        }
    }

    #[laravel::test]
    async fn code_callbacks_see_drafts_and_publish_one_change_set(
        app: Application,
    ) -> laravel::Result<()> {
        ruby_overlay(app, RubyCase::Publish).await
    }

    #[laravel::test]
    async fn denied_code_callback_aborts_drafts_even_when_ruby_rescues(
        app: Application,
    ) -> laravel::Result<()> {
        ruby_overlay(app, RubyCase::Foreign).await
    }

    #[laravel::test]
    async fn code_writes_park_one_exact_change_set_for_human_review(
        app: Application,
    ) -> laravel::Result<()> {
        ruby_overlay(app, RubyCase::Review).await
    }

    #[cfg(target_os = "linux")]
    #[laravel::test(app = crash_fixture::app)]
    async fn completed_code_callback_replays_after_guest_crash(
        app: Application,
    ) -> laravel::Result<()> {
        ruby_overlay(app, RubyCase::Restart).await
    }

    #[cfg(target_os = "linux")]
    #[path = "crash_fixture.rs"]
    mod crash_fixture;

    #[derive(Clone, Copy)]
    enum RubyCase {
        Publish,
        Foreign,
        Review,
        #[cfg(target_os = "linux")]
        Restart,
    }

    /// The normal agent turn registers real tools; the other workspace has
    /// its own document so a mistaken unscoped resolution would mutate it.
    async fn ruby_overlay(app: Application, case: RubyCase) -> laravel::Result<()> {
        use app::domains::{
            code_mode, events::EventLog, runtime::worker::ProcessAgentRun, vfs::register_tools,
        };
        use laravel::testing::MakesHttpRequests;

        if std::env::var_os("RUBY_ENGINE_BINARY").is_none() {
            return Ok(());
        }
        let (scope, foreign, task, _) = fixtures().await?;
        let workspace = scope.id();
        let other = foreign.id();
        laravel::db::query!(
            "INSERT INTO documents (id, workspace_id, title, content, author_id, parent_id, is_folder)
             VALUES ('ruby-folder', {workspace}, 'Knowledge', '', 'runtime-human', NULL, true),
                    ('ruby-local-note', {workspace}, 'Local', 'Original', 'runtime-human', 'ruby-folder', false),
                    ('ruby-foreign-note', {other}, 'Foreign', 'Private', 'runtime-human', NULL, false)"
        ).statement().await?;
        laravel::db::query!(
            "INSERT INTO agent_permissions (id, agent_id, scope_type, scope_key, permission, requires_approval)
             VALUES ('ruby-folder-grant', 'runtime-agent', 'folder', 'ruby-folder', 'allow', false)"
        ).statement().await?;
        if matches!(case, RubyCase::Review) {
            laravel::db::query!(
                "UPDATE workspace_members SET role = 'approver'
                 WHERE workspace_id = {workspace} AND user_id = 'runtime-human'"
            )
            .statement()
            .await?;
            laravel::db::query!(
                "INSERT INTO agent_permissions (id, agent_id, scope_type, scope_key, permission, requires_approval)
                 VALUES ('ruby-gated', 'runtime-agent', 'tool', 'vfs_write', 'allow', true)"
            ).statement().await?;
        }
        laravel::storage::fake("local")?;
        laravel::db::query!(
            "INSERT INTO public.workspace_files (id, workspace_id, name, owner_id, is_folder)
             VALUES ('ruby-files', {workspace}, 'Shared', 'runtime-human', true)"
        )
        .statement()
        .await?;
        laravel::db::query!(
            "INSERT INTO agent_permissions (id, agent_id, scope_type, scope_key, permission)
             VALUES ('ruby-files-grant', 'runtime-agent', 'file_folder', 'ruby-files', 'allow')"
        )
        .statement()
        .await?;
        let source = if matches!(case, RubyCase::Foreign) {
            "app.vfs.write(path: '/docs/by-id/ruby-local-note', content: 'Staged', mode: 'append')
             app.vfs.write(path: '/files/Shared/result.txt', content: 'Staged')
             begin
               app.vfs.write(path: '/docs/by-id/ruby-foreign-note', content: 'Bad', mode: 'overwrite')
             rescue
             end
             42"
        } else {
            "app.vfs.write(path: '/docs/by-id/ruby-local-note', content: 'Draft', mode: 'append')
             app.vfs.shell(command: \"printf Complete >> /docs/by-id/ruby-local-note\")
             app.vfs.write(path: '/files/Shared/result.txt', content: 'Draft')
             app.vfs.shell(command: \"printf Complete >> /files/Shared/result.txt\")
             [app.vfs.cat(path: '/docs/by-id/ruby-local-note')[:result][:content],
              app.vfs.cat(path: '/files/Shared/result.txt')[:result][:content]]"
        };
        let provider = RubyProvider {
            source: source.into(),
            output: Value::Null.into(),
        };
        let run = runtime::ensure_run(&scope, task, RunKind::AssignedTask, Uuid::new_v4()).await?;
        let Admission::Acquired(lease) = runtime::admit(&scope, run).await? else {
            panic!("initial admission")
        };
        let key = Encrypter::from_config(&App {
            key: Some(Encrypter::generate_key(Cipher::Aes256Cbc)),
            ..App::default()
        })?;
        let mut registry = ToolRegistry::new(scope);
        register_tools(&mut registry, EventLog::default(), key.clone())?;
        code_mode::register(&mut registry, EventLog::default(), key.clone())?;
        let runner = TurnLoop {
            provider: &provider,
            tools: &registry,
            policy: &FakeGovernance,
            approvals: &WorkApprovalHook,
            deltas: &CaptureDeltas::default(),
            encrypter: &key,
            budgets: RunBudgets {
                max_steps: 8,
                max_tool_calls: 8,
                max_output_tokens: 500,
                max_delegation_depth: 2,
            },
        };
        let frame = ChatRequest::new("fixture", vec![Message::user("Work on the documents.")]);
        let outcome = runner
            .execute(&scope, lease, frame.clone())
            .await
            .map_err(failure)?;
        if matches!(case, RubyCase::Review) {
            let TurnOutcome::Parked(ids) = outcome else {
                panic!("one staged set should wait for review")
            };
            assert_eq!(ids.len(), 1);
            let approval = ids[0].to_string();
            assert!(
                foreign
                    .find::<runtime::RuntimeApproval>(approval.clone())
                    .await?
                    .is_none()
            );
            let saved = scope
                .find::<runtime::RuntimeApproval>(approval.clone())
                .await?
                .expect("approval");
            assert_eq!(
                saved.tool_execution_context.unwrap()["vfs_change_set"]["items"]
                    .as_array()
                    .unwrap()
                    .len(),
                4
            );
            assert!(
                app::domains::files::resolve_path(&scope, &["Shared", "result.txt"])
                    .await
                    .is_err()
            );
            let row = laravel::db::query!(
                "SELECT content FROM documents WHERE workspace_id = {workspace} AND id = 'ruby-local-note'"
            ).select_one().await?.expect("fixture row");
            assert_eq!(row.try_get::<String>("content")?, "Original");
            assert!(
                runtime::settle(&scope, lease, RunState::Waiting, Some("approval_required"))
                    .await?
            );
            let path = format!("/api/v1/workspaces/{workspace}/approvals/{approval}/decide");
            let queue = laravel::queue::fake().only::<ProcessAgentRun>();
            app.post(&path)
                .with_session(app::testing::acting_as("runtime-human"))
                .with_session(json!({"_token": "ruby-xsrf"}))
                .header("x-xsrf-token", "ruby-xsrf")
                .json(json!({"decision": "approved"}))
                .await
                .assert_status(200);
            queue.assert_pushed_times::<ProcessAgentRun>(1);
            let Admission::Acquired(lease) = runtime::admit(&scope, run).await? else {
                panic!("approved admission")
            };
            let TurnOutcome::Ready(_) = runner
                .execute(&scope, lease, frame)
                .await
                .map_err(failure)?
            else {
                panic!("approved batch must resume");
            };
        } else {
            assert!(matches!(outcome, TurnOutcome::Ready(_)));
        }
        let output = provider.output.into_inner().expect("Code Mode result");
        let row = laravel::db::query!(
            "SELECT
                (SELECT content FROM documents WHERE workspace_id = {workspace} AND id = 'ruby-local-note') AS local,
                (SELECT content FROM documents WHERE workspace_id = {other} AND id = 'ruby-foreign-note') AS foreign,
                (SELECT count(*) FROM workspace_events WHERE workspace_id = {workspace} AND run_id = {run}
                    AND type = 'vfs.change_set.applied') AS sets,
                (SELECT count(*) FROM workspace_events WHERE workspace_id = {workspace} AND run_id = {run}
                    AND type = 'runtime.code.callback' AND payload->'callback'->>'disposition' = 'denied') AS denials"
        ).select_one().await?.expect("fixture row");
        assert_eq!(row.try_get::<String>("foreign")?, "Private");
        if matches!(case, RubyCase::Foreign) {
            assert_eq!(output["effect_status"], "aborted", "{output}");
            assert_eq!(output["callbacks"][0]["disposition"], "staged", "{output}");
            assert_eq!(output["callbacks"][1]["disposition"], "staged", "{output}");
            assert!(output["callbacks"][2]["reason"].is_string(), "{output}");
            assert!(
                app::domains::files::resolve_path(&scope, &["Shared", "result.txt"])
                    .await
                    .is_err()
            );
            assert_eq!(row.try_get::<String>("local")?, "Original");
            assert_eq!(row.try_get::<i64>("sets")?, 0);
            assert_eq!(row.try_get::<i64>("denials")?, 1);
        } else {
            assert!(output["error"].is_null(), "{output}");
            assert_eq!(output["callbacks"].as_array().unwrap().len(), 6);
            let content = row.try_get::<String>("local")?;
            assert_eq!(content, "OriginalDraftComplete");
            assert_eq!(output["result"], json!([content, "DraftComplete"]));
            let file = app::domains::files::resolve_path(&scope, &["Shared", "result.txt"]).await?;
            let settings = laravel::resolve::<app::config::files::FileSettings>().await?;
            assert_eq!(
                app::domains::files::contents(&scope, &settings, &file).await?,
                b"DraftComplete"
            );
            assert_eq!(row.try_get::<i64>("sets")?, 1);
        }
        Ok(())
    }

    /// Fake streaming provider that sends the real VFS tool and checks its
    /// output after each turn. No provider network or credentials are used.
    struct ShellProvider {
        calls: AtomicUsize,
    }

    #[async_trait]
    impl TurnProvider for ShellProvider {
        fn identity(&self) -> TurnIdentity<'_> {
            TurnIdentity {
                requested_provider: "fake",
                requested_model: "fake-model",
                resolved_provider: "fake",
                resolved_model: "fake-model",
            }
        }

        fn output_limit(&self) -> u32 {
            500
        }

        fn supports_tools(&self) -> bool {
            true
        }

        fn estimate(&self, _: Usage) -> Option<f64> {
            None
        }

        async fn turn(&self, request: &ChatRequest) -> Result<ProviderTurn, AiError> {
            let call = self.calls.fetch_add(1, Ordering::SeqCst);
            let answers = request.messages.last().and_then(|message| match message {
                Message::Tool { results } => results.first().map(|result| &result.output["data"]),
                _ => None,
            });
            let mut tool = "vfs_exec";
            let write = json!({
                "path": "/docs/knowledge/replay-note.md",
                "content": "Written once",
                "idempotency_key": "runtime-test-key",
            });
            let arguments = match call {
                0 => {
                    assert!(request.tools.iter().any(|tool| tool.name == "vfs_exec"));
                    json!({"command": "cd /docs && cat knowledge/guide"})
                }
                1 => {
                    let result = answers.expect("first shell result");
                    assert_eq!(result["cwd"], "/docs", "{result}");
                    assert_eq!(result["stdout"], "Workspace guide");
                    assert!(result["orientation"].is_string());
                    json!({"command": "pwd"})
                }
                2 => {
                    let result = answers.expect("persistent shell result");
                    assert_eq!(result["stdout"], "/docs\n");
                    assert!(result.get("orientation").is_none());
                    json!({"command": "ls /channels"})
                }
                3 => {
                    let result = answers.expect("channel listing");
                    assert!(
                        result["stdout"]
                            .as_str()
                            .unwrap_or_default()
                            .contains("Shared room")
                    );
                    assert!(
                        !result["stdout"]
                            .as_str()
                            .unwrap_or_default()
                            .contains("Agent only")
                    );
                    json!({"command": "cat /channels/by-id/agent-only/messages/2026-01-03.md"})
                }
                4 => {
                    assert_eq!(
                        answers.expect("concealed direct lookup")["error"]["code"],
                        "not_found"
                    );
                    json!({"command": "cat /docs/by-id/foreign-vfs-doc"})
                }
                5 => {
                    assert_eq!(
                        answers.expect("foreign document lookup")["error"]["code"],
                        "not_found"
                    );
                    json!({"command": "cat /channels/by-id/shared-room/messages/2026-01-03.md"})
                }
                6 => {
                    assert_eq!(
                        answers.expect("transcript")["stdout"],
                        "[03:04:05] Runtime Human: Team message"
                    );
                    assert!(request.tools.iter().any(|tool| tool.name == "vfs_write"));
                    tool = "vfs_write";
                    write
                }
                7 => {
                    assert_eq!(answers.expect("document creation")["status"], "created");
                    tool = "vfs_write";
                    write
                }
                8 => {
                    assert_eq!(answers.expect("idempotent replay")["status"], "created");
                    tool = "vfs_write";
                    let mut different = write;
                    different["content"] = json!("Another body");
                    different
                }
                9 => {
                    assert_eq!(
                        answers.expect("conflicting retry")["error"]["code"],
                        "conflict"
                    );
                    tool = "vfs_read";
                    json!({"path": "/docs/knowledge/replay-note", "raw": true})
                }
                10 => {
                    let result = answers.expect("direct document read");
                    assert_eq!(result["content"], "Written once");
                    assert!(result["version"].is_string());
                    json!({"command": "cat /tables/inventory/schema.json; cat /lists/projects/launch/checklist.md"})
                }
                11 => {
                    let result = answers.expect("table and list mounts");
                    let text = result["stdout"].as_str().expect("table and list output");
                    assert!(text.contains("\"name\": \"Inventory\""), "{text}");
                    assert!(text.contains("Launch checklist text"), "{text}");
                    json!({"command": "cat /me/identity/IDENTITY.md; ls /agents; cat /workspace/settings.json; which vfs_read; vfs_read --help"})
                }
                12 => {
                    let result = answers.expect("identity and tool mounts");
                    let text = result["stdout"].as_str().expect("identity and tool output");
                    for wanted in [
                        "Scoped agent identity",
                        "runtime-agent",
                        "workspace_id",
                        "--json -",
                    ] {
                        assert!(text.contains(wanted), "{text}");
                    }
                    json!({"command": "printf preview > /docs/knowledge/preview-note && cat /docs/knowledge/preview-note", "dry_run": true})
                }
                13 => {
                    let result = answers.expect("preview reads staged content");
                    assert_eq!(result["stdout"], "preview", "{result}");
                    assert_eq!(result["intended_changes"].as_array().map(Vec::len), Some(1));
                    json!({"command": "cat /docs/knowledge/preview-note"})
                }
                14 => {
                    assert_eq!(
                        answers.expect("preview left no document")["error"]["code"],
                        "not_found"
                    );
                    tool = "vfs_write";
                    json!({"path": "/me/notes/private-plan.md", "content": "My working note"})
                }
                15 => {
                    let result = answers.expect("working note creation");
                    assert_eq!(result["status"], "created", "{result}");
                    json!({"command": "cat /agents/by-id/runtime-agent/notes/private-plan.md"})
                }
                16 => {
                    assert_eq!(
                        answers.expect("working note alias")["stdout"],
                        "My working note"
                    );
                    tool = "vfs_read";
                    json!({"path": "/workspace/changes.ndjson"})
                }
                17 => {
                    let result = answers.expect("committed workspace changes");
                    let text = result["content"].as_str().expect("change feed NDJSON");
                    assert!(text.contains("vfs.file.created"), "{result}");
                    assert!(text.contains("private-plan.md"));
                    assert!(!text.contains("My working note"));
                    assert!(result["next_cursor"].is_string());
                    assert_eq!(result["truncated"], false);
                    tool = "vfs_read";
                    json!({"path": "/workspace/changes.ndjson", "cursor": result["next_cursor"]})
                }
                18 => {
                    let result = answers.expect("change feed continuation");
                    assert_eq!(result["content"], "", "{result}");
                    assert!(result["next_cursor"].is_string());
                    json!({"command": r#"printf '%s' '{"paths":["/docs/knowledge"],"pattern":"workspace guide","regex":false,"ignoreCase":true}' | vfs_rg --json -"#})
                }
                19 => {
                    let result = answers.expect("indexed text search");
                    let output = result["stdout"].as_str().expect("search output");
                    assert!(output.contains("source_index+live"), "{output}");
                    assert!(output.contains("/docs/knowledge/guide"), "{output}");
                    assert!(output.contains("Workspace guide"), "{output}");
                    assert!(!output.contains("private text"), "{output}");
                    json!({"command": "grep -rn 'Present before indexing' /docs"})
                }
                20 => {
                    let result = answers.expect("searches live documents as well");
                    assert!(
                        result["stdout"]
                            .as_str()
                            .unwrap_or_default()
                            .contains("Present before indexing"),
                        "{result}"
                    );
                    tool = "vfs_edit";
                    json!({
                        "path": "/me/notes/private-plan.md",
                        "edits": [{"old_text": "My working note", "new_text": "Edited working note"}]
                    })
                }
                21 => {
                    let result = answers.expect("working note edit");
                    assert_eq!(result["status"], "updated", "{result}");
                    json!({"command": "cat /workspace/changes.ndjson", "responseFormat": "structured"})
                }
                22 => {
                    let result = answers.expect("polling through the shell");
                    assert!(result["next_cursor"].is_string(), "{result}");
                    // The shell omits a false top-level flag. Structured cat
                    // metadata distinguishes a drained poll from a cut page.
                    assert_eq!(result["data"]["truncated"], false, "{result}");
                    assert!(result.get("truncated").is_none(), "{result}");
                    json!({"command": "/bin/vfs_rm --path /me/notes/private-plan.md"})
                }
                23 => {
                    let result = answers.expect("working note trash");
                    let output: Value =
                        serde_json::from_str(result["stdout"].as_str().expect("trash output"))
                            .expect("trash receipt");
                    assert_eq!(output["status"], "trashed", "{output}");
                    let source = output["canonical_path"].as_str().expect("trash path");
                    assert!(source.starts_with("/agents/by-id/runtime-agent/.trash/"));
                    json!({"command": format!("/bin/vfs_mv --source {source} --destination /me/notes/restored-plan.md")})
                }
                24 => {
                    let result = answers.expect("working note restore");
                    let output: Value =
                        serde_json::from_str(result["stdout"].as_str().expect("restore output"))
                            .expect("restore receipt");
                    assert_eq!(output["status"], "restored", "{output}");
                    json!({"command": "cat /me/notes/restored-plan.md"})
                }
                25 => {
                    assert_eq!(
                        answers.expect("restored note")["stdout"],
                        "Edited working note"
                    );
                    // A read from another mount is valid input to the write
                    // overlay. Subsequent reads see append and rename effects.
                    json!({"command": concat!(
                        "mkdir -p /docs/knowledge/undo-folder > /dev/null; ",
                        "cat /channels/by-id/shared-room/messages/2026-01-03.md > /docs/knowledge/undo-folder/draft; ",
                        "echo staged >> /docs/knowledge/undo-folder/draft; ",
                        "mv /docs/knowledge/undo-folder/draft /docs/knowledge/published; ",
                        "echo 'edited by the agent' >> /docs/knowledge/guide; ",
                        "cat /docs/knowledge/published"
                    )})
                }
                26 => {
                    let result = answers.expect("same-script reads");
                    assert_eq!(result["ok"], true, "{result}");
                    let text = result["stdout"].as_str().expect("shell stdout");
                    assert!(text.contains("Team message") && text.contains("staged"));
                    json!({"command": concat!(
                        "printf '%s' '{\"data\":{\"Label\":\"staged row\"}}' > /tables/inventory/rows/new.json; ",
                        "ls /tables/inventory/rows/by-id; cat /tables/inventory/rows.csv; ",
                        "cat /tables/inventory/rows.ndjson; ",
                        "printf '%s\n' '---' 'title: Overlay note' '---' 'staged item' > /lists/projects/launch/new.md; ",
                        "ls /lists/projects/launch; cat /lists/projects/launch/overlay-note.md"
                    )})
                }
                27 => {
                    let result = answers.expect("record read-your-writes");
                    assert_eq!(result["ok"], true, "{result}");
                    let text = result["stdout"].as_str().expect("shell stdout");
                    assert!(
                        text.contains("staged row")
                            && text.contains("\"id\"")
                            && text.contains("Overlay note")
                            && text.contains("staged item"),
                        "{result}"
                    );
                    json!({"command": concat!(
                        "printf '%s' '{\"data\":{\"Label\":\"preview row\"}}' > /tables/inventory/rows/new.json; ",
                        "cat /tables/inventory/rows.ndjson"
                    ), "dry_run": true, "maxEntries": 1})
                }
                28 => {
                    let result = answers.expect("staged collection exceeds one page");
                    assert_eq!(result["error"]["code"], "staged_read_limit", "{result}");
                    json!({"command": concat!(
                        "printf '%s' '{\"data\":{\"Label\":\"rollback row\"}}' > /tables/inventory/rows/new.json; ",
                        "printf '%s\n' '---' 'title: Rollback note' '---' 'tentative' > /lists/projects/launch/new.md; ",
                        "printf '/docs/knowledge/rollback\n/docs/denied\n' | xargs -I {} touch {}"
                    )})
                }
                29 => {
                    let result = answers.expect("partway denial");
                    assert_eq!(result["error"]["code"], "permission_denied", "{result}");
                    // The agent learns which rule refused it and where it may write.
                    let message = result["error"]["message"].as_str().unwrap_or_default();
                    assert!(message.contains("granted document folder"), "{result}");
                    assert!(message.contains("/docs/knowledge."), "{result}");
                    let receipts = result["receipts"].as_array().expect("batch receipts");
                    assert_eq!(receipts[0]["error_code"], "change_set_aborted");
                    assert_eq!(receipts[1]["error_code"], "permission_denied");
                    let aborted = result["change_set"]["receipts"]
                        .as_array()
                        .expect("change-set receipts");
                    assert_eq!(aborted.len(), 3);
                    assert!(aborted.iter().all(|item| item["status"] == "aborted"
                        && item["error_code"] == "permission_denied"));
                    json!({"command": "rm /docs/knowledge/published > /dev/null; ls /docs/knowledge"})
                }
                30 => {
                    let result = answers.expect("same-script trash");
                    assert_eq!(result["ok"], true, "{result}");
                    assert!(
                        !result["stdout"]
                            .as_str()
                            .expect("list stdout")
                            .contains("published")
                    );
                    json!({"command": concat!(
                        "cat /docs/knowledge/conflict; echo tentative > /docs/knowledge/tentative; ",
                        "inject_human_edit; echo agent >> /docs/knowledge/conflict"
                    )})
                }
                31 => {
                    let result = answers.expect("human wins");
                    assert_eq!(result["error"]["code"], "conflict", "{result}");
                    assert!(
                        result["error"]["context"]["diff"]["patch"]
                            .as_str()
                            .expect("conflict diff")
                            .contains("+Human edited")
                    );
                    return Ok(ProviderTurn::Streaming(Box::pin(
                        futures_util::stream::iter([
                            Ok(Event::TextDelta {
                                index: 0,
                                delta: "Done.".into(),
                            }),
                            Ok(Event::Stop {
                                reason: StopReason::Stop,
                            }),
                        ]),
                    )));
                }
                _ => panic!("unexpected provider turn"),
            };
            Ok(ProviderTurn::Streaming(Box::pin(
                futures_util::stream::iter([
                    Ok(Event::ToolCallEnd {
                        index: 0,
                        call: ToolCall {
                            id: format!("shell_{call}"),
                            name: tool.into(),
                            arguments,
                            signature: None,
                        },
                    }),
                    Ok(Event::Stop {
                        reason: StopReason::ToolCalls,
                    }),
                ]),
            )))
        }
    }

    #[laravel::test]
    async fn model_can_use_a_scoped_vfs_shell_across_turns(
        app: Application,
    ) -> laravel::Result<()> {
        use app::domains::{events::EventLog, vfs::register_tools};
        use laravel::testing::MakesHttpRequests;

        let (scope, foreign, task, _) = fixtures().await?;
        let workspace = scope.id();
        let other = foreign.id();
        laravel::db::query!(
            "INSERT INTO public.documents (id, workspace_id, title, content, author_id, is_folder)
             VALUES ('vfs-knowledge', {workspace}, 'Knowledge', '', 'runtime-human', true)"
        )
        .statement()
        .await?;
        laravel::db::query!(
            "INSERT INTO public.documents (id, workspace_id, title, content, author_id, parent_id)
             VALUES ('vfs-conflict', {workspace}, 'Conflict', 'Original', 'runtime-human', 'vfs-knowledge'),
                    ('vfs-guide', {workspace}, 'Guide', 'Workspace guide', 'runtime-human', 'vfs-knowledge'),
                    ('live-vfs-doc', {workspace}, 'Live text', 'Present before indexing', 'runtime-human', 'vfs-knowledge'),
                    ('foreign-vfs-doc', {other}, 'Foreign', 'Workspace guide private text', 'runtime-human', NULL)"
        ).statement().await?;
        // Seed an authorized and a foreign index candidate.
        laravel::db::query!(
            "INSERT INTO public.document_chunks
                 (id, workspace_id, document_id, content, content_hash, source_fingerprint)
             SELECT gen_random_uuid(), workspace_id, id, content, md5(content),
                    md5(content_format || chr(31) || content)
               FROM public.documents
              WHERE (workspace_id = {workspace} AND id = 'vfs-guide')
                 OR (workspace_id = {other} AND id = 'foreign-vfs-doc')"
        )
        .statement()
        .await?;
        laravel::db::query!(
            "INSERT INTO public.agent_permissions (id, agent_id, scope_type, scope_key, permission)
             VALUES ('vfs-knowledge-rule', 'runtime-agent', 'folder', 'vfs-knowledge', 'allow')"
        )
        .statement()
        .await?;
        // A private room where the agent alone is a member must not be visible
        // through a friendly route, the by-id bypass attempt, or search.
        laravel::db::query!(
            "INSERT INTO public.channels (id, name, type, workspace_id)
             VALUES ('shared-room', 'Shared room', 'private', {workspace}),
                    ('agent-only', 'Agent only', 'private', {workspace})"
        )
        .statement()
        .await?;
        laravel::db::query!(
            "INSERT INTO public.channel_members (id, channel_id, user_id, role)
             VALUES (gen_random_uuid(), 'shared-room', 'runtime-agent', 'member'),
                    (gen_random_uuid(), 'shared-room', 'runtime-human', 'member'),
                    (gen_random_uuid(), 'agent-only', 'runtime-agent', 'member')"
        )
        .statement()
        .await?;
        laravel::db::query!(
            "INSERT INTO public.messages (id, workspace_id, channel_id, author_id, content, timestamp, created_at)
             VALUES ('vfs-message', {workspace}, 'shared-room', 'runtime-human', 'Team message',
                     '2026-01-03 03:04:05', '2026-01-03 03:04:05')"
        ).statement().await?;
        let table = Uuid::new_v4();
        laravel::db::query!(
            "INSERT INTO public.data_tables (id, workspace_id, name) VALUES ({table}, {workspace}, 'Inventory')"
        ).statement().await?;
        let label_column = Uuid::new_v4();
        laravel::db::query!(
            "INSERT INTO public.data_table_columns (id, table_id, name, type)
             VALUES ({label_column}, {table}, 'Label', 'text')"
        )
        .statement()
        .await?;
        laravel::db::query!(
            "INSERT INTO public.list_items (id, workspace_id, title, description, creator_id, is_folder, parent_id)
             VALUES ('vfs-project', {workspace}, 'Launch', '', 'runtime-human', true, NULL),
                    ('vfs-checklist', {workspace}, 'Checklist', 'Launch checklist text', 'runtime-human', false, 'vfs-project')"
        ).statement().await?;
        laravel::db::query!(
            "INSERT INTO public.documents (id, workspace_id, title, content, author_id, parent_id, is_folder, is_system)
             VALUES ('vfs-agent-root', {workspace}, 'runtime-agent', '', 'runtime-agent', NULL, true, true),
                    ('vfs-agent-identity', {workspace}, 'identity', '', 'runtime-agent', 'vfs-agent-root', true, true),
                    ('vfs-agent-identity-leaf', {workspace}, 'IDENTITY.md', 'Scoped agent identity', 'runtime-agent', 'vfs-agent-identity', false, true)"
        ).statement().await?;
        laravel::db::query!(
            "UPDATE public.users SET docs_folder_id = 'vfs-agent-root' WHERE id = 'runtime-agent'"
        )
        .statement()
        .await?;
        let run = runtime::ensure_run(&scope, task, RunKind::AssignedTask, Uuid::new_v4()).await?;
        laravel::db::query!(
            "UPDATE public.agent_runs SET on_behalf_of_user_id = 'runtime-human'
             WHERE workspace_id = {workspace} AND id = {run}"
        )
        .statement()
        .await?;
        let Admission::Acquired(lease) = runtime::admit(&scope, run).await? else {
            panic!("run admission");
        };
        let key = Encrypter::from_config(&App {
            key: Some(Encrypter::generate_key(Cipher::Aes256Cbc)),
            ..App::default()
        })?;
        let mut registry = ToolRegistry::new(scope);
        register_tools(&mut registry, EventLog::default(), key.clone())?;
        registry.register(Arc::new(HumanEdit))?;
        let provider = ShellProvider {
            calls: AtomicUsize::new(0),
        };
        let runner = TurnLoop {
            provider: &provider,
            tools: &registry,
            policy: &FakeGovernance,
            approvals: &WorkApprovalHook,
            deltas: &CaptureDeltas::default(),
            encrypter: &key,
            budgets: RunBudgets {
                max_steps: 40,
                max_tool_calls: 40,
                max_output_tokens: 500,
                max_delegation_depth: 2,
            },
        };
        assert!(matches!(
            runner.execute(&scope, lease, ChatRequest::new("fake-model", vec![Message::user("Browse the workspace.")]))
                .await.map_err(failure)?,
            TurnOutcome::Ready(text) if text == "Done."
        ));

        let audit = laravel::db::query!(
            "SELECT count(*) AS total FROM public.workspace_events
             WHERE workspace_id = {workspace} AND run_id = {run} AND type = 'vfs.tool_call'"
        )
        .select_one()
        .await?
        .expect("audit count")
        .try_get::<i64>("total")?;
        assert_eq!(audit, 34);
        let writes = laravel::db::query!(
            "SELECT count(*) AS total FROM public.workspace_events
             WHERE workspace_id = {workspace} AND run_id = {run}
               AND type = 'vfs.file.created' AND route->>'type' = 'object'
               AND audience->>'type' = 'workspace'"
        )
        .select_one()
        .await?
        .expect("write count")
        .try_get::<i64>("total")?;
        assert_eq!(writes, 2);
        let rows = laravel::db::query!(
            "SELECT title, content, deleted_at IS NOT NULL AS trashed
               FROM public.documents WHERE workspace_id = {workspace} AND parent_id = 'vfs-knowledge' AND id NOT IN ('vfs-guide', 'live-vfs-doc') AND title NOT IN ('replay-note', 'undo-folder')
               ORDER BY title"
        ).select().await?;
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].try_get::<String>("content")?, "Human edited");
        assert_eq!(rows[1].try_get::<String>("title")?, "published");
        assert!(rows[1].try_get::<bool>("trashed")?);
        let table_rows = laravel::db::query!(
            "SELECT id, data::text AS cells FROM public.data_table_rows WHERE table_id = {table}"
        )
        .select()
        .await?;
        // Only the successful script publishes. The preview and denied script
        // each staged a different value and must leave no extra row.
        assert_eq!(table_rows.len(), 1);
        let row_id = table_rows[0].try_get::<Uuid>("id")?.to_string();
        let cells = table_rows[0].try_get::<String>("cells")?;
        assert_eq!(
            serde_json::from_str::<Value>(&cells)?,
            json!({label_column.to_string(): "staged row"})
        );
        let records = laravel::db::query!(
            "SELECT count(*) AS total FROM public.change_records
             WHERE workspace_id = {workspace} AND run_id = {run}
               AND subject_id = {row_id} AND operation = 'created'"
        )
        .select_one()
        .await?
        .expect("row change count")
        .try_get::<i64>("total")?;
        assert_eq!(records, 1, "the journal publishes the row once");
        let receipts = laravel::db::query!(
            "SELECT (receipt.payload->>'mutation_count')::integer AS mutation_count
               FROM public.workspace_events AS mutation
               JOIN public.workspace_events AS receipt
                 ON receipt.workspace_id = mutation.workspace_id AND receipt.run_id = mutation.run_id
                AND receipt.payload->>'change_set_id' = mutation.payload->>'change_set_id'
              WHERE mutation.workspace_id = {workspace} AND mutation.run_id = {run}
                AND mutation.type = 'vfs.record.created' AND mutation.payload->'subject'->>'backend_id' = {row_id}
                AND receipt.type = 'vfs.change_set.applied'"
        ).select().await?;
        assert_eq!(receipts.len(), 1, "the row belongs to one publish receipt");
        assert_eq!(receipts[0].try_get::<i32>("mutation_count")?, 2);

        let list_count = laravel::db::query!(
            "SELECT count(*) AS total FROM public.list_items WHERE workspace_id = {workspace}
             AND parent_id = 'vfs-project' AND title IN ('Overlay note', 'Rollback note')"
        )
        .select_one()
        .await?
        .expect("list count")
        .try_get::<i64>("total")?;
        assert_eq!(list_count, 1, "the denied script leaves no list item");
        let bundles = laravel::db::query!(
            "SELECT count(*) AS total FROM public.workspace_events
             WHERE workspace_id = {workspace} AND run_id = {run} AND type = 'vfs.change_set.applied'"
        ).select_one().await?.expect("bundle count").try_get::<i64>("total")?;
        assert_eq!(
            bundles, 4,
            "three writing scripts and one idempotent direct write"
        );
        let version = laravel::db::query!(
            "SELECT version.content AS previous, note.content AS current
               FROM public.document_versions version
               JOIN public.documents note ON note.id = version.document_id
              WHERE note.workspace_id = {workspace} AND note.title = 'restored-plan.md'
                AND version.change_description = 'VFS agent-area edit'"
        )
        .select_one()
        .await?
        .expect("note version");
        assert_eq!(version.try_get::<String>("previous")?, "My working note");
        assert_eq!(version.try_get::<String>("current")?, "Edited working note");
        // A later human edit defeats exactly that inverse. The same request
        // still unwinds the earlier folder, document, row and item drafts,
        // including the idempotent direct document creation.
        laravel::db::query!(
            "UPDATE public.documents SET content = 'Preserve human guide'
             WHERE workspace_id = {workspace} AND id = 'vfs-guide'"
        )
        .statement()
        .await?;
        let revert_path = format!("/api/v1/workspaces/{workspace}/agent-runs/{run}/revert");
        let undone = app
            .post(&revert_path)
            .with_session(app::testing::acting_as("runtime-human"))
            .with_session(json!({"_token":"vfs-revert-xsrf"}))
            .header("x-xsrf-token", "vfs-revert-xsrf")
            .header("Idempotency-Key", "vfs-revert")
            .await;
        undone.assert_status(200);
        assert_eq!(undone.json()["reverted"], 8, "{}", undone.json());
        assert_eq!(
            undone.json()["conflicts"]
                .as_array()
                .expect("conflicts")
                .len(),
            1
        );
        assert_eq!(undone.json()["conflicts"][0]["subject_id"], "vfs-guide");
        let durable = laravel::db::query!(
            "SELECT
                (SELECT content FROM public.documents WHERE workspace_id = {workspace} AND id = 'vfs-guide') AS guide,
                (SELECT count(*) FROM public.documents WHERE workspace_id = {workspace}
                   AND (title IN ('published', 'draft', 'undo-folder', 'replay-note')) AND deleted_at IS NULL) AS live_docs,
                (SELECT count(*) FROM public.data_table_rows WHERE table_id = {table}
                   AND deleted_at IS NULL) AS live_rows,
                (SELECT count(*) FROM public.list_items WHERE workspace_id = {workspace}
                   AND title = 'Overlay note' AND deleted_at IS NULL) AS live_items"
        ).select_one().await?.expect("revert result");
        assert_eq!(durable.try_get::<String>("guide")?, "Preserve human guide");
        for key in ["live_docs", "live_rows", "live_items"] {
            assert_eq!(durable.try_get::<i64>(key)?, 0, "{key}");
        }
        Ok(())
    }

    #[tokio::test]
    async fn staged_table_write_allows_an_unrelated_workspace_write_before_commit() {
        use crate::support::ScratchDatabase;
        use app::domains::{events::EventLog, vfs::register_tools};

        ScratchDatabase::run(|scratch| async move {
            let migration = scratch.migrate();
            assert!(migration.status.success(), "scratch migration failed");
            let env = app::testing::environment(vec![
                ("APP_ENV".into(), "testing".into()),
                ("DATABASE_URL".into(), scratch.url().into()),
                ("DB_WRITE_URL".into(), String::new()),
                ("DB_READ_HOSTS".into(), String::new()),
            ]);
            let app = app::configure(env).expect("scratch configuration").create();
            app.scope(async || -> laravel::Result<()> {
                let (scope, _, task, _) = fixtures().await?;
                let workspace = scope.id();
                let table = Uuid::new_v4();
                let column = Uuid::new_v4();
                let row = Uuid::new_v4();
                let original = json!({column.to_string(): "original"});
                scratch.connection.query("INSERT INTO data_tables (id, workspace_id, name) VALUES ($1, $2, 'Inventory')")
                    .bind(table).bind(workspace).statement().await?;
                scratch.connection.query("INSERT INTO data_table_columns (id, table_id, name, type) VALUES ($1, $2, 'Label', 'text')")
                    .bind(column).bind(table).statement().await?;
                scratch.connection.query("INSERT INTO data_table_rows (id, table_id, data) VALUES ($1, $2, $3::json)")
                    .bind(row).bind(table).bind(original.to_string()).statement().await?;

                let run = runtime::ensure_run(&scope, task, RunKind::AssignedTask, Uuid::new_v4()).await?;
                scratch.connection.query("UPDATE agent_runs SET on_behalf_of_user_id = 'runtime-human' WHERE id = $1 AND workspace_id = $2")
                    .bind(run).bind(workspace).statement().await?;
                let Admission::Acquired(lease) = runtime::admit(&scope, run).await? else {
                    panic!("run admission");
                };
                let key = Encrypter::from_config(&App {
                    key: Some(Encrypter::generate_key(Cipher::Aes256Cbc)),
                    ..App::default()
                })?;
                let mut registry = ToolRegistry::new(scope);
                register_tools(&mut registry, EventLog::default(), key.clone())?;
                registry.register(Arc::new(ConcurrentWriter { connection: scratch.connection.clone(), row, column }))?;
                let provider = ConflictProvider { row };
                let runner = TurnLoop {
                    provider: &provider, tools: &registry, policy: &FakeGovernance,
                    approvals: &WorkApprovalHook, deltas: &CaptureDeltas::default(), encrypter: &key,
                    budgets: RunBudgets { max_steps: 4, max_tool_calls: 4, max_output_tokens: 500, max_delegation_depth: 2 },
                };
                assert!(matches!(runner.execute(&scope, lease,
                    ChatRequest::new("fake-model", vec![Message::user("Stage a row edit.")]))
                    .await.map_err(failure)?, TurnOutcome::Ready(text) if text == "Done."));
                let actual = scratch.connection.query("SELECT data::text FROM data_table_rows WHERE id = $1")
                    .bind(row).scalar::<String>().await?.unwrap();
                assert_eq!(serde_json::from_str::<Value>(&actual)?, json!({column.to_string(): "human edit"}));
                let writes = scratch.connection.query("SELECT count(*) FROM change_records WHERE run_id = $1")
                    .bind(run).scalar::<i64>().await?.unwrap();
                assert_eq!(writes, 0);
                Ok(())
            }).await.expect("run in scratch workspace");
        }).await;
    }

    /// The shell waits for the separate connection's commit while its row
    /// already has a draft. A workspace lock across execution would time out.
    struct ConcurrentWriter {
        connection: laravel::db::Connection,
        row: Uuid,
        column: Uuid,
    }

    #[async_trait]
    impl Tool for ConcurrentWriter {
        fn spec(&self) -> ToolSpec {
            ToolSpec {
                definition: ToolDefinition {
                    name: "test_concurrent_writer".into(),
                    description: "Test-only synchronization point".into(),
                    parameters: json!({"type": "object"}),
                },
                action_class: ActionClass::Read,
                source: ToolSource::BuiltIn,
                model_visible: false,
                definition_revision: None,
            }
        }

        async fn execute(&self, context: &ToolContext<'_>, _: Value) -> laravel::Result<Value> {
            let workspace = context.scope.id();
            tokio::time::timeout(std::time::Duration::from_secs(3), async {
                self.connection
                    .query("UPDATE workspaces SET name = 'concurrent write' WHERE id = $1")
                    .bind(workspace)
                    .statement()
                    .await?;
                self.connection
                    .query("UPDATE data_table_rows SET data = $1::json WHERE id = $2")
                    .bind(json!({self.column.to_string(): "human edit"}).to_string())
                    .bind(self.row)
                    .statement()
                    .await?;
                Ok::<_, laravel::Error>(())
            })
            .await
            .expect("an unrelated workspace write must commit before the shell ends")?;
            Ok(json!("unrelated write committed"))
        }
    }

    struct ConflictProvider {
        row: Uuid,
    }

    #[async_trait]
    impl TurnProvider for ConflictProvider {
        fn identity(&self) -> TurnIdentity<'_> {
            TurnIdentity {
                requested_provider: "fake",
                requested_model: "fake-model",
                resolved_provider: "fake",
                resolved_model: "fake-model",
            }
        }

        fn output_limit(&self) -> u32 {
            500
        }
        fn supports_tools(&self) -> bool {
            true
        }
        fn estimate(&self, _: Usage) -> Option<f64> {
            None
        }

        async fn turn(&self, request: &ChatRequest) -> Result<ProviderTurn, AiError> {
            let events = if let Some(Message::Tool { results }) = request.messages.last() {
                let result = &results[0].output["data"];
                assert_eq!(result["error"]["code"], "conflict", "{result}");
                let stdout = result["stdout"].as_str().expect("shell stdout");
                assert!(
                    stdout.contains("unrelated write committed")
                        && stdout.contains("agent overlay"),
                    "{result}"
                );
                assert!(
                    result["error"]["context"]["diff"]
                        .to_string()
                        .contains("human edit"),
                    "{result}"
                );
                vec![
                    Event::TextDelta {
                        index: 0,
                        delta: "Done.".into(),
                    },
                    Event::Stop {
                        reason: StopReason::Stop,
                    },
                ]
            } else {
                let path = format!("/tables/inventory/rows/by-id/{}.json", self.row);
                let patch =
                    json!({"data": {"Label": "agent overlay"}, "base": {"Label": "original"}});
                let command =
                    format!("printf '%s' '{patch}' > {path}; test_concurrent_writer; cat {path}");
                vec![
                    Event::ToolCallEnd {
                        index: 0,
                        call: ToolCall {
                            id: "record-conflict".into(),
                            name: "vfs_exec".into(),
                            arguments: json!({"command": command}),
                            signature: None,
                        },
                    },
                    Event::Stop {
                        reason: StopReason::ToolCalls,
                    },
                ]
            };
            Ok(ProviderTurn::Streaming(Box::pin(
                futures_util::stream::iter(events.into_iter().map(Ok)),
            )))
        }
    }

    /// Test-only synchronization point for a human edit after the overlay
    /// captures the old version and before it tries to publish.
    struct HumanEdit;

    #[async_trait]
    impl Tool for HumanEdit {
        fn spec(&self) -> ToolSpec {
            ToolSpec {
                definition: ToolDefinition {
                    name: "inject_human_edit".into(),
                    description: "Test-only synchronization point".into(),
                    parameters: json!({"type": "object"}),
                },
                action_class: ActionClass::Read,
                source: ToolSource::BuiltIn,
                model_visible: false,
                definition_revision: None,
            }
        }

        async fn execute(&self, context: &ToolContext<'_>, _: Value) -> laravel::Result<Value> {
            let workspace = context.scope.id();
            laravel::db::query!(
                "UPDATE public.documents SET content = 'Human edited', updated_at = now()
                 WHERE workspace_id = {workspace} AND id = 'vfs-conflict'"
            )
            .statement()
            .await?;
            Ok(json!(null))
        }
    }

    /// One local live grant authorizes the first side effect. A foreign row
    /// and a local row pinned to different inputs cannot authorize the next run.
    #[laravel::test]
    async fn stored_grant_is_consumed_only_for_its_fresh_execution(
        _app: Application,
    ) -> laravel::Result<()> {
        let (scope, foreign, task, next) = fixtures().await?;
        let owner = scope.id();
        let other = foreign.id();
        let once = Uuid::new_v4();
        let outside_grant = Uuid::new_v4();
        let wrong_pin = Uuid::new_v4();
        let digest = "f".repeat(64);
        laravel::db::query!(
            "INSERT INTO policy_grants (id,workspace_id,agent_id,tool_slug,scope,exact_call,created_at)
             VALUES ({once},{owner},'runtime-agent','needs_approval','once',NULL,now()),
                    ({outside_grant},{other},'runtime-agent','needs_approval','always',NULL,now()),
                    ({wrong_pin},{owner},'runtime-agent','needs_approval','always',{digest},now())"
        ).insert().await?;
        // These once allowed the same call, but neither is in force any more.
        let revoked = Uuid::new_v4();
        let expired = Uuid::new_v4();
        laravel::db::query!(
            "INSERT INTO policy_grants (id,workspace_id,agent_id,tool_slug,scope,created_at,revoked_at,expires_at)
             VALUES ({revoked},{owner},'runtime-agent','needs_approval','always',now(),now(),NULL),
                    ({expired},{owner},'runtime-agent','needs_approval','always',now(),NULL,now() - interval '1 day')"
        ).insert().await?;
        let gated = Arc::new(FakeTool {
            name: "needs_approval",
            class: ActionClass::ExternalSend,
            calls: AtomicUsize::new(0),
        });
        let mut registry = ToolRegistry::new(scope);
        registry.register(gated.clone())?;
        registry.register(Arc::new(FakeTool {
            name: "read_only",
            class: ActionClass::Read,
            calls: AtomicUsize::new(0),
        }))?;
        let encrypter = Encrypter::from_config(&App {
            key: Some(Encrypter::generate_key(Cipher::Aes256Cbc)),
            ..App::default()
        })?;
        let runner = TurnLoop {
            provider: &FakeProvider {
                calls: AtomicUsize::new(0),
                nested: false,
            },
            tools: &registry,
            policy: &FakeGovernance,
            approvals: &WorkApprovalHook,
            deltas: &CaptureDeltas::default(),
            encrypter: &encrypter,
            budgets: RunBudgets {
                max_steps: 4,
                max_tool_calls: 4,
                max_output_tokens: 80,
                max_delegation_depth: 2,
            },
        };
        let frame = ChatRequest::new("fake-model", vec![Message::user("Run both tools.")]);

        let run = runtime::ensure_run(&scope, task, RunKind::AssignedTask, Uuid::new_v4()).await?;
        let Admission::Acquired(first) = runtime::admit(&scope, run).await? else {
            panic!("initial admission");
        };
        let outcome = runner
            .execute(&scope, first, frame.clone())
            .await
            .map_err(failure)?;
        assert!(matches!(outcome, TurnOutcome::Ready(_)));
        assert_eq!(gated.calls.load(Ordering::SeqCst), 1);
        assert!(
            laravel::db::query!(
                "SELECT consumed_at IS NOT NULL FROM policy_grants WHERE id = {once}"
            )
            .scalar::<bool>()
            .await?
            .unwrap_or(false)
        );
        assert!(runtime::settle(&scope, first, RunState::Completed, None).await?);

        let next = runtime::ensure_run(&scope, next, RunKind::AssignedTask, Uuid::new_v4()).await?;
        let Admission::Acquired(second) = runtime::admit(&scope, next).await? else {
            panic!("second admission");
        };
        let outcome = runner
            .execute(&scope, second, frame)
            .await
            .map_err(failure)?;
        assert!(matches!(outcome, TurnOutcome::Parked(_)));
        assert_eq!(gated.calls.load(Ordering::SeqCst), 1);
        Ok(())
    }

    #[derive(Clone, Copy, PartialEq)]
    enum ChangeSetDecision {
        Apply,
        Conflict,
        Reject,
    }

    struct ChangeSetProvider(ChangeSetDecision);

    #[async_trait]
    impl TurnProvider for ChangeSetProvider {
        fn identity(&self) -> TurnIdentity<'_> {
            TurnIdentity {
                requested_provider: "fake",
                requested_model: "fake-model",
                resolved_provider: "fake",
                resolved_model: "fake-model",
            }
        }

        fn output_limit(&self) -> u32 {
            500
        }

        fn supports_tools(&self) -> bool {
            true
        }

        fn estimate(&self, _: Usage) -> Option<f64> {
            None
        }

        async fn turn(&self, request: &ChatRequest) -> Result<ProviderTurn, AiError> {
            let events = if let Some(Message::Tool { results }) = request.messages.last() {
                let output = &results[0].output;
                match self.0 {
                    ChangeSetDecision::Apply => {
                        assert_eq!(output["data"]["ok"], true, "{output}");
                        let stdout = output["data"]["stdout"].as_str().expect("shell stdout");
                        let mut lines = stdout.lines();
                        assert_eq!(lines.next(), Some("trashed /docs/knowledge/review-delete"));
                        assert_eq!(lines.next(), Some("Original Agent edit"));
                        assert_eq!(lines.next(), None);
                        assert_eq!(
                            output["data"]["change_set"]["receipts"]
                                .as_array()
                                .unwrap()
                                .len(),
                            4
                        );
                    }
                    ChangeSetDecision::Conflict => {
                        assert_eq!(output["data"]["error"]["code"], "conflict", "{output}");
                        assert!(
                            output["data"]["error"]["context"]["diff"]
                                .to_string()
                                .contains("Human edit")
                        );
                    }
                    ChangeSetDecision::Reject => {
                        assert!(results[0].is_error, "{output}");
                        assert_eq!(output["error"], "Approval denied.");
                    }
                }
                vec![
                    Event::TextDelta {
                        index: 0,
                        delta: "Done.".into(),
                    },
                    Event::Stop {
                        reason: StopReason::Stop,
                    },
                ]
            } else {
                let command = concat!(
                    // Append reads the current version before editing the existing Doc.
                    "printf ' Agent edit' >> /docs/knowledge/review-base; ",
                    "printf 'Private draft text' > /docs/knowledge/review-new; ",
                    r#"printf '%s' '{"data":{"Label":"Approved row"}}' > /tables/inventory/rows/new.json; "#,
                    "rm /docs/knowledge/review-delete; ",
                    "cat /docs/knowledge/review-base",
                );
                vec![
                    Event::ToolCallEnd {
                        index: 0,
                        call: ToolCall {
                            id: "whole-set-review".into(),
                            name: "vfs_exec".into(),
                            arguments: json!({"command": command}),
                            signature: None,
                        },
                    },
                    Event::Stop {
                        reason: StopReason::ToolCalls,
                    },
                ]
            };
            Ok(ProviderTurn::Streaming(Box::pin(
                futures_util::stream::iter(events.into_iter().map(Ok)),
            )))
        }
    }

    #[laravel::test]
    async fn shell_approval_covers_one_frozen_set_and_reverts_as_a_run(
        app: Application,
    ) -> laravel::Result<()> {
        change_set_review(app, ChangeSetDecision::Apply).await
    }

    #[laravel::test]
    async fn approved_shell_draft_conflicts_after_a_human_edits_its_base(
        app: Application,
    ) -> laravel::Result<()> {
        change_set_review(app, ChangeSetDecision::Conflict).await
    }

    #[laravel::test]
    async fn rejected_shell_draft_leaves_no_changes_and_records_receipts(
        app: Application,
    ) -> laravel::Result<()> {
        change_set_review(app, ChangeSetDecision::Reject).await
    }

    async fn change_set_review(
        app: Application,
        decision: ChangeSetDecision,
    ) -> laravel::Result<()> {
        use app::domains::{
            events::EventLog, runtime::worker::ProcessAgentRun, vfs::register_tools,
        };
        use laravel::testing::{MakesHttpRequests, TestRequest};

        let (scope, foreign, task, _) = fixtures().await?;
        let workspace = scope.id();
        let other = foreign.id();
        let acting = |request: TestRequest| {
            request
                .with_session(app::testing::acting_as("runtime-human"))
                .with_session(json!({"_token": "vfs-review-xsrf"}))
                .header("x-xsrf-token", "vfs-review-xsrf")
        };
        laravel::db::query!(
            "UPDATE workspace_members SET role = 'approver'
             WHERE workspace_id = {workspace} AND user_id = 'runtime-human'"
        )
        .statement()
        .await?;
        laravel::db::query!(
            "INSERT INTO workspace_members (id, workspace_id, user_id, role)
             VALUES (gen_random_uuid(), {other}, 'runtime-human', 'approver')"
        )
        .statement()
        .await?;
        // The Company delete preset and two independent tool rules are folded
        // into one review. Before approval the producer holds only drafts.
        laravel::db::query!(
            "UPDATE workspaces SET governance_preset = 'company' WHERE id = {workspace}"
        )
        .statement()
        .await?;
        laravel::db::query!(
            "INSERT INTO documents (id, workspace_id, title, content, author_id, parent_id, is_folder)
             VALUES ('vfs-review-root', {workspace}, 'Knowledge', '', 'runtime-human', NULL, true),
                    ('vfs-review-base', {workspace}, 'review-base', 'Original', 'runtime-human', 'vfs-review-root', false),
                    ('vfs-review-delete', {workspace}, 'review-delete', 'Restore me', 'runtime-human', 'vfs-review-root', false)"
        ).statement().await?;
        laravel::db::query!(
            "INSERT INTO agent_permissions (id, agent_id, scope_type, scope_key, permission, requires_approval)
             VALUES ('review-folder', 'runtime-agent', 'folder', 'vfs-review-root', 'allow', false),
                    ('review-doc', 'runtime-agent', 'tool', 'update_document', 'allow', true),
                    ('review-row', 'runtime-agent', 'tool', 'add_table_row', 'allow', true)"
        ).statement().await?;
        let table = Uuid::new_v4();
        let column = Uuid::new_v4();
        laravel::db::query!(
            "INSERT INTO data_tables (id, workspace_id, name) VALUES ({table}, {workspace}, 'Inventory')"
        ).statement().await?;
        laravel::db::query!(
            "INSERT INTO data_table_columns (id, table_id, name, type)
             VALUES ({column}, {table}, 'Label', 'text')"
        )
        .statement()
        .await?;
        let run = runtime::ensure_run(&scope, task, RunKind::AssignedTask, Uuid::new_v4()).await?;
        let Admission::Acquired(first) = runtime::admit(&scope, run).await? else {
            panic!("initial admission");
        };
        let key = Encrypter::from_config(&App {
            key: Some(Encrypter::generate_key(Cipher::Aes256Cbc)),
            ..App::default()
        })?;
        let mut registry = ToolRegistry::new(scope);
        register_tools(&mut registry, EventLog::default(), key.clone())?;
        let runner = TurnLoop {
            provider: &ChangeSetProvider(decision),
            tools: &registry,
            policy: &FakeGovernance,
            approvals: &WorkApprovalHook,
            deltas: &CaptureDeltas::default(),
            encrypter: &key,
            budgets: RunBudgets {
                max_steps: 8,
                max_tool_calls: 8,
                max_output_tokens: 500,
                max_delegation_depth: 2,
            },
        };
        let frame = ChatRequest::new(
            "fake-model",
            vec![Message::user("Stage the workspace changes.")],
        );
        let TurnOutcome::Parked(ids) = runner
            .execute(&scope, first, frame.clone())
            .await
            .map_err(failure)?
        else {
            panic!("one staged set should wait for review");
        };
        assert_eq!(ids.len(), 1);
        let id = ids[0].to_string();
        let approval = scope
            .find::<runtime::RuntimeApproval>(id.clone())
            .await?
            .unwrap();
        let stored = approval.tool_execution_context.unwrap();
        let items = stored["vfs_change_set"]["items"]
            .as_array()
            .expect("approval items");
        assert_eq!(items.len(), 4);
        let row_id = items[2]["object_id"].as_str().expect("staged row ID");
        let doc_id = items[1]["object_id"].as_str().expect("staged document ID");
        assert!(!stored.to_string().contains("Private draft text"));
        let path = format!("/api/v1/workspaces/{workspace}/approvals/{id}");
        let foreign_path = format!("/api/v1/workspaces/{other}/approvals/{id}");
        acting(app.get(&foreign_path)).await.assert_status(404);
        let card = acting(app.get(&path)).await;
        crate::openapi::assert_response(
            &card,
            "get",
            "/workspaces/{workspace}/approvals/{approval}",
            200,
        );
        let review = card.json();
        let details = review["details"].as_str().expect("review details");
        assert_eq!(details.lines().count(), 4);
        assert!(details.contains(row_id));
        assert!(!review.to_string().contains("ciphertext"));
        assert!(!review.to_string().contains("Private draft text"));
        let state = async || {
            let row_id = Uuid::parse_str(row_id)?;
            let doc_id = doc_id.to_owned();
            laravel::db::query!(
                "SELECT
                    (SELECT content FROM documents WHERE workspace_id = {workspace} AND id = 'vfs-review-base') AS body,
                    (SELECT deleted_at IS NOT NULL FROM documents WHERE workspace_id = {workspace} AND id = 'vfs-review-delete') AS trashed,
                    (SELECT deleted_at IS NULL FROM documents WHERE workspace_id = {workspace} AND id = {doc_id}) AS active_doc,
                    (SELECT deleted_at IS NULL FROM data_table_rows WHERE table_id = {table} AND id = {row_id}) AS active_row,
                    (SELECT count(*) FROM approval_requests WHERE workspace_id = {workspace}) AS approvals,
                    (SELECT count(*) FROM workspace_events WHERE workspace_id = {workspace} AND run_id = {run} AND type = 'vfs.change_set.applied') AS published"
            ).select_one().await
        };
        let pending = state().await?.unwrap();
        assert_eq!(pending.try_get::<String>("body")?, "Original");
        assert!(!pending.try_get::<bool>("trashed")?);
        assert_eq!(pending.try_get::<Option<bool>>("active_doc")?, None);
        assert_eq!(pending.try_get::<Option<bool>>("active_row")?, None);
        assert_eq!(pending.try_get::<i64>("published")?, 0);
        assert!(
            runtime::settle(&scope, first, RunState::Waiting, Some("approval_required")).await?
        );
        if decision == ChangeSetDecision::Conflict {
            laravel::db::query!(
                "UPDATE documents SET content = 'Human edit', updated_at = now()
                 WHERE workspace_id = {workspace} AND id = 'vfs-review-base'"
            )
            .statement()
            .await?;
        }
        let answer = if decision == ChangeSetDecision::Reject {
            "rejected"
        } else {
            "approved"
        };
        // The resolver must enqueue the original run. The test drives that
        // resumption with its own provider and encryption key.
        let queue = laravel::queue::fake().only::<ProcessAgentRun>();
        let response = acting(app.post(format!("{path}/decide")))
            .json(json!({"decision": answer}))
            .await;
        crate::openapi::assert_response(
            &response,
            "post",
            "/workspaces/{workspace}/approvals/{approval}/decide",
            200,
        );
        queue.assert_pushed_times::<ProcessAgentRun>(1);
        let Admission::Acquired(resumed) = runtime::admit(&scope, run).await? else {
            panic!("approval should resume the original invocation");
        };
        assert!(matches!(
            runner.execute(&scope, resumed, frame).await.map_err(failure)?,
            TurnOutcome::Ready(text) if text == "Done."
        ));
        let applied = decision == ChangeSetDecision::Apply;
        let final_state = state().await?.unwrap();
        assert_eq!(final_state.try_get::<i64>("approvals")?, 1);
        assert_eq!(final_state.try_get::<i64>("published")?, i64::from(applied));
        assert_eq!(final_state.try_get::<bool>("trashed")?, applied);
        assert_eq!(
            final_state.try_get::<Option<bool>>("active_doc")?,
            applied.then_some(true)
        );
        assert_eq!(
            final_state.try_get::<Option<bool>>("active_row")?,
            applied.then_some(true)
        );
        assert_eq!(
            final_state.try_get::<String>("body")?,
            match decision {
                ChangeSetDecision::Apply => "Original Agent edit",
                ChangeSetDecision::Conflict => "Human edit",
                ChangeSetDecision::Reject => "Original",
            }
        );
        let result = acting(app.get(path)).await;
        let details = result.json()["details"].as_str().unwrap().to_owned();
        let disposition = match decision {
            ChangeSetDecision::Apply => "(applied)",
            ChangeSetDecision::Conflict => "(conflict)",
            ChangeSetDecision::Reject => "(approval_denied)",
        };
        assert!(
            details.lines().count() == 4 && details.lines().all(|line| line.ends_with(disposition)),
            "{details}"
        );
        if applied {
            let response = acting(app.post(format!(
                "/api/v1/workspaces/{workspace}/agent-runs/{run}/revert"
            )))
            .header("Idempotency-Key", "review-revert")
            .await;
            response.assert_status(200);
            assert_eq!(response.json(), json!({"reverted":4,"conflicts":[]}));
            let reverted = state().await?.unwrap();
            assert_eq!(reverted.try_get::<String>("body")?, "Original");
            assert!(!reverted.try_get::<bool>("trashed")?);
            assert_eq!(reverted.try_get::<Option<bool>>("active_doc")?, Some(false));
            assert_ne!(reverted.try_get::<Option<bool>>("active_row")?, Some(true));
        }
        Ok(())
    }

    #[laravel::test]
    async fn pending_tool_parks_its_step_and_resumes_with_original_reasoning(
        _app: Application,
    ) -> laravel::Result<()> {
        approval_roundtrip(false).await
    }

    #[laravel::test]
    async fn standalone_bin_tool_parks_and_resumes_the_original_shell_slot(
        _app: Application,
    ) -> laravel::Result<()> {
        approval_roundtrip(true).await
    }

    /// The lease is renewed every 5 seconds, and the renewal needs the workspace lock that this
    /// tool holds. The tool must go on in the meantime, or neither ever finishes.
    #[laravel::test]
    async fn a_slow_workspace_transaction_survives_a_lease_renewal(
        _app: Application,
    ) -> laravel::Result<()> {
        let (scope, _, task, _) = fixtures().await?;
        let id = runtime::ensure_run(&scope, task, RunKind::AssignedTask, Uuid::new_v4()).await?;
        let Admission::Acquired(lease) = runtime::admit(&scope, id).await? else {
            panic!("admission");
        };
        let provider = FakeProvider {
            calls: AtomicUsize::new(0),
            nested: false,
        };
        let mut registry = ToolRegistry::new(scope);
        registry.register(Arc::new(SlowTransaction))?;
        registry.register(Arc::new(FakeTool {
            name: "read_only",
            class: ActionClass::Read,
            calls: AtomicUsize::new(0),
        }))?;
        let key = Encrypter::from_config(&App {
            key: Some(Encrypter::generate_key(Cipher::Aes256Cbc)),
            ..App::default()
        })?;
        let runner = TurnLoop {
            provider: &provider,
            tools: &registry,
            policy: &FakeGovernance,
            approvals: &WorkApprovalHook,
            deltas: &CaptureDeltas::default(),
            encrypter: &key,
            budgets: RunBudgets {
                max_steps: 4,
                max_tool_calls: 4,
                max_output_tokens: 500,
                max_delegation_depth: 2,
            },
        };
        let frame = ChatRequest::new("fake-model", vec![Message::user("Take your time.")]);
        let outcome = runner
            .execute(&scope, lease, frame)
            .await
            .map_err(failure)?;
        assert!(matches!(outcome, TurnOutcome::Ready(text) if text == "Done."));
        Ok(())
    }

    /// Holds the workspace row for longer than the time between two renewals.
    struct SlowTransaction;

    #[async_trait]
    impl Tool for SlowTransaction {
        fn spec(&self) -> ToolSpec {
            ToolSpec {
                definition: ToolDefinition {
                    // `FakeProvider` calls a tool by this name.
                    name: "needs_approval".into(),
                    description: "Hold a workspace transaction".into(),
                    parameters: json!({"type": "object", "additionalProperties": false}),
                },
                action_class: ActionClass::Read,
                source: ToolSource::BuiltIn,
                model_visible: true,
                definition_revision: None,
            }
        }

        async fn execute(&self, context: &ToolContext<'_>, _: Value) -> laravel::Result<Value> {
            let workspace = context.scope.id();
            laravel::db::transaction(async |tx| {
                laravel::db::query!(
                    tx,
                    "SELECT id FROM public.workspaces WHERE id = {workspace} FOR NO KEY UPDATE"
                )
                .select_one()
                .await?;
                tokio::time::sleep(std::time::Duration::from_secs(6)).await;
                Ok(())
            })
            .await?;
            Ok(json!("saved"))
        }
    }

    async fn approval_roundtrip(nested: bool) -> laravel::Result<()> {
        let (scope, foreign, task, _) = fixtures().await?;
        let id = runtime::ensure_run(&scope, task, RunKind::AssignedTask, Uuid::new_v4()).await?;
        let Admission::Acquired(first) = runtime::admit(&scope, id).await? else {
            panic!("initial admission");
        };
        // Approval comes from an exact persisted tool rule rather than the
        // workspace default for this reversible action.
        laravel::db::query!(
            "INSERT INTO agent_permissions (id, agent_id, scope_type, scope_key, permission, requires_approval)
             VALUES ('runtime-tool-rule', 'runtime-agent', 'tool', 'needs_approval', 'allow', true)"
        )
        .statement()
        .await?;
        // A deny on a different workspace's agent must leave this read alone.
        let outside = foreign.id();
        laravel::db::query!(
            "INSERT INTO users (id, name, type, status, workspace_id)
             VALUES ('runtime-outside', 'Foreign agent', 'agent', 'idle', {outside})"
        )
        .statement()
        .await?;
        laravel::db::query!(
            "INSERT INTO agent_permissions (id, agent_id, scope_type, scope_key, permission)
             VALUES ('runtime-outside-rule', 'runtime-outside', 'tool', 'read_only', 'deny')"
        )
        .statement()
        .await?;
        let provider = FakeProvider {
            calls: AtomicUsize::new(0),
            nested,
        };
        let gated = Arc::new(FakeTool {
            name: "needs_approval",
            class: ActionClass::ReversibleEdit,
            calls: AtomicUsize::new(0),
        });
        let read = Arc::new(FakeTool {
            name: "read_only",
            class: ActionClass::Read,
            calls: AtomicUsize::new(0),
        });
        let mut registry = ToolRegistry::new(scope);
        registry.register(gated.clone())?;
        registry.register(read.clone())?;
        assert!(registry.register(read.clone()).is_err());
        let governance = FakeGovernance;
        let key = Encrypter::from_config(&App {
            key: Some(Encrypter::generate_key(Cipher::Aes256Cbc)),
            ..App::default()
        })?;
        if nested {
            app::domains::vfs::register_tools(
                &mut registry,
                app::domains::events::EventLog::default(),
                key.clone(),
            )?;
        }
        let deltas = CaptureDeltas::default();
        let runner = TurnLoop {
            provider: &provider,
            tools: &registry,
            policy: &governance,
            approvals: &WorkApprovalHook,
            deltas: &deltas,
            encrypter: &key,
            budgets: RunBudgets {
                max_steps: 4,
                max_tool_calls: 4,
                max_output_tokens: 80,
                max_delegation_depth: 2,
            },
        };
        let frame = ChatRequest::new("fake-model", vec![Message::user("Run both tools.")]);

        assert!(!runtime::save_journal(&foreign, first, "foreign".into(), None).await?);
        let parked = runner
            .execute(&scope, first, frame.clone())
            .await
            .map_err(failure)?;
        let TurnOutcome::Parked(ids) = parked else {
            panic!("pending approval");
        };
        assert_eq!(ids.len(), 1);
        let approval_id = ids[0].to_string();
        assert!(
            foreign
                .find::<runtime::RuntimeApproval>(approval_id.clone())
                .await?
                .is_none()
        );
        assert_eq!(gated.calls.load(Ordering::SeqCst), 0);
        assert_eq!(read.calls.load(Ordering::SeqCst), 1);
        let ciphertext = runtime::find_run(&scope, id)
            .await?
            .unwrap()
            .runtime_journal
            .unwrap();
        assert!(!ciphertext.contains("signed-reasoning"));
        assert!(
            runtime::settle(&scope, first, RunState::Waiting, Some("approval_required")).await?
        );

        // A human resolution can resume this step without repeating its sibling
        // or losing the signature carried by the assistant's reasoning block.
        let owner = scope.id();
        let now = laravel::time::Timestamp::now();
        laravel::db::query!(
            "INSERT INTO users (id, name, type, status) VALUES ('runtime-approver', 'Reviewer', 'human', 'idle')"
        ).statement().await?;
        laravel::db::query!(
            "INSERT INTO workspace_members (id, workspace_id, user_id, role)
             VALUES (gen_random_uuid(), {owner}, 'runtime-approver', 'approver')"
        )
        .statement()
        .await?;
        laravel::db::query!(
            "UPDATE approval_requests SET status = 'approved', responded_by_id = 'runtime-approver',
             responded_at = {now} WHERE id = {approval_id}"
        )
        .statement()
        .await?;
        assert!(runtime::resume_approval(&scope, id).await?);
        let Admission::Acquired(resumed) = runtime::admit(&scope, id).await? else {
            panic!("resumed admission");
        };
        assert_eq!(resumed.attempt(), first.attempt());
        assert!(matches!(
            runner.execute(&scope, resumed, frame).await.map_err(failure)?,
            TurnOutcome::Ready(text) if text == "Done."
        ));
        assert_eq!(gated.calls.load(Ordering::SeqCst), 1);
        assert_eq!(read.calls.load(Ordering::SeqCst), 1);
        assert_eq!(provider.calls.load(Ordering::SeqCst), 2);
        assert_eq!(deltas.reasoning.load(Ordering::SeqCst), 1);
        assert_eq!(deltas.text.load(Ordering::SeqCst), 1);
        let workspace = scope.id();
        let usage = laravel::db::query!(
            "SELECT count(*) AS total FROM llm_usage_events WHERE workspace_id = {workspace} AND estimated_cost_usd IS NOT NULL"
        ).select_one().await?.unwrap().try_get::<i64>("total")?;
        assert_eq!(usage, 2);
        Ok(())
    }
}

#[laravel::test]
async fn delegation_rejects_cycles_depth_and_foreign_targets(
    _app: Application,
) -> laravel::Result<()> {
    let (scope, foreign, task, next) = fixtures().await?;
    let owner = scope.id();
    let outside = foreign.id();
    laravel::db::query!(
        "INSERT INTO users (id, name, type, status, workspace_id) VALUES
        ('runtime-child', 'Child Agent', 'agent', 'idle', {owner}),
        ('runtime-foreign', 'Foreign Agent', 'agent', 'idle', {outside})"
    )
    .statement()
    .await?;
    let id = runtime::ensure_run(&scope, task, RunKind::AssignedTask, Uuid::new_v4()).await?;
    let run = runtime::find_run(&scope, id).await?.unwrap();
    // Agent-target workspace ownership and cycles are checked before the caller
    // can create any descendant. Depth derives from durable task relationships.
    assert!(
        runtime::check_delegation(&scope, &run, "runtime-agent", 2)
            .await
            .is_err()
    );
    assert!(
        runtime::check_delegation(&scope, &run, "runtime-foreign", 2)
            .await
            .is_err()
    );
    assert!(
        runtime::check_delegation(&foreign, &run, "runtime-foreign", 2)
            .await
            .is_err()
    );
    assert!(
        runtime::check_delegation(&scope, &run, "runtime-child", 0)
            .await
            .is_err()
    );
    let child = runtime::check_delegation(&scope, &run, "runtime-child", 2).await?;
    assert_eq!(child.depth, 1);
    assert_eq!(child.principal.as_deref(), Some("runtime-human"));
    let chain = child.causality_id;
    laravel::db::query!(
        "UPDATE tasks SET agent_id = 'runtime-child', parent_task_id = {task},
        causality_id = {chain}, causality_depth = 1 WHERE id = {next}"
    )
    .statement()
    .await?;
    let child_id = runtime::ensure_run(&scope, next, RunKind::Subagent, Uuid::new_v4()).await?;
    let child_run = runtime::find_run(&scope, child_id).await?.unwrap();
    assert_eq!(
        child_run.on_behalf_of_user_id.as_deref(),
        Some("runtime-human")
    );
    assert!(
        runtime::check_delegation(&scope, &child_run, "runtime-agent", 2)
            .await
            .is_err()
    );
    Ok(())
}

#[laravel::test]
async fn identity_prompt_cannot_follow_a_foreign_folder(_app: Application) -> laravel::Result<()> {
    let (scope, foreign, task, _) = fixtures().await?;
    let owner = scope.id();
    let outside = foreign.id();
    laravel::db::query!(
        "INSERT INTO documents (id, title, content, parent_id, is_folder, is_system, workspace_id, author_id)
         VALUES ('foreign-root', 'Foreign agent', '', NULL, true, true, {outside}, 'runtime-human'),
         ('foreign-identity', 'identity', '', 'foreign-root', true, true, {outside}, 'runtime-human'),
         ('foreign-doc', 'IDENTITY.md', 'foreign identity', 'foreign-identity', false, true, {outside}, 'runtime-human'),
         ('owner-root', 'Local agent', '', NULL, true, true, {owner}, 'runtime-human'),
         ('owner-identity', 'identity', '', 'owner-root', true, true, {owner}, 'runtime-human'),
         ('owner-doc', 'IDENTITY.md', 'local identity', 'owner-identity', false, true, {owner}, 'runtime-human')"
    ).statement().await?;
    laravel::db::query!(
        "UPDATE users SET docs_folder_id = 'foreign-root' WHERE id = 'runtime-agent'"
    )
    .statement()
    .await?;
    let id = runtime::ensure_run(&scope, task, RunKind::AssignedTask, Uuid::new_v4()).await?;
    let run = runtime::find_run(&scope, id).await?.unwrap();
    // An imported agent setting can contain a globally valid foreign folder
    // key. Neither selecting the foreign scope nor a foreign root leaks it.
    assert!(runtime::agent_identity(&foreign, &run).await.is_err());
    assert!(
        runtime::agent_identity(&scope, &run)
            .await?
            .documents
            .is_empty()
    );
    laravel::db::query!(
        "UPDATE users SET docs_folder_id = 'owner-root' WHERE id = 'runtime-agent'"
    )
    .statement()
    .await?;
    assert_eq!(
        runtime::agent_identity(&scope, &run).await?.documents,
        vec!["local identity"]
    );
    Ok(())
}

/// OAuth is not under test here, so no workspace has a Codex sign-in.
struct Disconnected;

#[async_trait::async_trait]
impl app::domains::runtime::providers::CodexCredentials for Disconnected {
    async fn credentials(
        &self,
        _: &WorkspaceScope,
    ) -> laravel::Result<Option<opencompany_ai::Credentials>> {
        Ok(None)
    }
}

/// Encrypt provider settings with a key that only the calling test knows.
fn test_encrypter() -> laravel::Result<laravel::crypt::Encrypter> {
    use laravel::{
        config::app::App,
        crypt::{Cipher, Encrypter},
    };
    Ok(Encrypter::from_config(&App {
        key: Some(Encrypter::generate_key(Cipher::Aes256Cbc)),
        ..App::default()
    })?)
}

#[laravel::test]
async fn provider_settings_never_fall_back_to_another_workspace(
    _app: Application,
) -> laravel::Result<()> {
    use app::domains::runtime::providers::{ProviderDefaults, ProviderResolver};
    use laravel::config::Env;
    use net::{NetPolicy, SafeClient};
    use opencompany_ai::Catalog;
    use serde_json::json;

    let (scope, foreign, _, _) = fixtures().await?;
    let owner = scope.id();
    let outside = foreign.id();
    let encrypter = test_encrypter()?;
    let config = encrypter.encrypt_string(
        &json!({
            "api_key": "test-provider-key",
            "default_model": "local-custom",
        })
        .to_string(),
    )?;
    laravel::db::query!(
        "INSERT INTO integration_settings (id, workspace_id, integration_id, config, enabled)
         VALUES ('runtime-local-provider', {owner}, 'z', {config}, true),
                ('runtime-other-provider', {outside}, 'z', 'invalid encrypted value', false)"
    )
    .statement()
    .await?;

    // Both rows use the same provider ID, yet only the selected workspace's
    // own enabled setting may supply credentials or model metadata.
    let catalog = Catalog::bundled()?;
    let defaults = ProviderDefaults::from_env(&Env::from_iter([("AI_DEFAULT_FOR_AGENTS", "z")]));
    let network = SafeClient::new(NetPolicy::new())?;
    let resolver = ProviderResolver {
        catalog: &catalog,
        defaults: &defaults,
        encrypter: &encrypter,
        network: &network,
        codex: &Disconnected,
    };
    assert_eq!(resolver.resolve(&scope, None).await?.model, "local-custom");
    assert!(resolver.resolve(&foreign, None).await.is_err());
    Ok(())
}

/// One resolver serves both workspaces, as in a queue worker. Alternate between
/// them to show that neither keeps the other's key or endpoint.
#[laravel::test]
async fn each_workspace_calls_its_own_provider_account(_app: Application) -> laravel::Result<()> {
    use app::domains::runtime::providers::{ProviderDefaults, ProviderResolver};
    use axum::{Json, Router, extract::Path, http::HeaderMap, routing::post};
    use laravel::config::Env;
    use net::{NetPolicy, SafeClient};
    use opencompany_ai::{Catalog, ChatRequest, Message};
    use serde_json::{Value, json};

    /// Answer with the account and the credential that the request used.
    async fn echo(Path(account): Path<String>, headers: HeaderMap) -> Json<Value> {
        let credential = headers["authorization"].to_str().unwrap();
        Json(json!({
            "choices": [{
                "index": 0,
                "message": {"role": "assistant", "content": format!("{account}: {credential}")},
                "finish_reason": "stop"
            }],
            "usage": {"prompt_tokens": 1, "completion_tokens": 1, "total_tokens": 2}
        }))
    }

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let address = listener.local_addr()?;
    let router = Router::new().route("/{account}/chat/completions", post(echo));
    let server = tokio::spawn(async move { axum::serve(listener, router).await });

    let (first, second, _, _) = fixtures().await?;
    let encrypter = test_encrypter()?;
    for (scope, account) in [(&first, "first"), (&second, "second")] {
        let workspace = scope.id();
        let config = encrypter.encrypt_string(
            &json!({
                "api_key": format!("key-{account}"),
                "url": format!("http://{address}/{account}"),
                "default_model": "local-custom",
            })
            .to_string(),
        )?;
        laravel::db::query!(
            "INSERT INTO integration_settings (id, workspace_id, integration_id, config, enabled)
             VALUES ({account}, {workspace}, 'z', {config}, true)"
        )
        .statement()
        .await?;
    }

    let mut policy = NetPolicy::new();
    policy
        .allow_private_hosts(["127.0.0.1"])
        .unwrap()
        .ports([address.port()]);
    let catalog = Catalog::bundled()?;
    let defaults = ProviderDefaults::from_env(&Env::from_iter([("AI_DEFAULT_FOR_AGENTS", "z")]));
    let network = SafeClient::new(policy)?;
    let resolver = ProviderResolver {
        catalog: &catalog,
        defaults: &defaults,
        encrypter: &encrypter,
        network: &network,
        codex: &Disconnected,
    };
    for (scope, expected) in [
        (&first, "first: Bearer key-first"),
        (&second, "second: Bearer key-second"),
        (&first, "first: Bearer key-first"),
    ] {
        let provider = resolver.resolve(scope, None).await?;
        let turn = ChatRequest::new(provider.model, vec![Message::user("Which account?")]);
        assert_eq!(provider.client.generate(&turn).await?.text(), expected);
    }
    server.abort();
    Ok(())
}

#[laravel::test]
async fn chat_cursors_page_dated_scoped_rows(_app: Application) -> laravel::Result<()> {
    let (scope, foreign, task, undated) = fixtures().await?;
    let owner = scope.id();
    let now = Timestamp::now();
    laravel::db::query!(
        "INSERT INTO channels (id, name, workspace_id) VALUES ('runtime-channel', 'Runtime channel', {owner})"
    ).statement().await?;
    laravel::db::query!(
        "UPDATE tasks SET source = 'chat', channel_id = 'runtime-channel' WHERE id IN ({task}, {undated})"
    ).statement().await?;
    laravel::db::query!("UPDATE tasks SET created_at = {now} WHERE id = {task}")
        .statement()
        .await?;
    laravel::db::query!(
        "INSERT INTO approval_requests (id, workspace_id, type, title, description, requester_id, channel_id, created_at)
         VALUES ('dated-approval', {owner}, 'action', 'Dated', 'Request', 'runtime-agent', 'runtime-channel', {now}),
                ('undated-approval', {owner}, 'action', 'Undated', 'Request', 'runtime-agent', 'runtime-channel', NULL)"
    ).statement().await?;

    // A real paginator must accept the timestamp sort and keep workspace
    // ownership and the legacy NULL filter throughout the query.
    let tasks = runtime::response_tasks(&scope, "runtime-channel", 10).await?;
    assert_eq!(
        tasks.items().iter().map(|row| row.id).collect::<Vec<_>>(),
        vec![task]
    );
    let approvals = runtime::approval_cards(&scope, "runtime-channel", 10).await?;
    assert_eq!(
        approvals
            .items()
            .iter()
            .map(|row| row.id.as_str())
            .collect::<Vec<_>>(),
        vec!["dated-approval"]
    );
    assert!(
        runtime::response_tasks(&foreign, "runtime-channel", 10)
            .await?
            .items()
            .is_empty()
    );
    assert!(
        runtime::approval_cards(&foreign, "runtime-channel", 10)
            .await?
            .items()
            .is_empty()
    );
    Ok(())
}
