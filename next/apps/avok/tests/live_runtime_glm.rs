//! Opt-in DM run with the actual Laravel queue worker, scoped runtime state,
//! and live Z.ai transport. Messenger and policy facts use scratch fixtures.

mod support;

use std::{
    env,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use app::{
    domains::runtime::{
        chat_tools::{ChatToolAccess, register_chat_tools},
        providers::{CodexCredentials, ProviderDefaults, ProviderResolver},
        tools::{
            Approval, ApprovalHook, CallSlot, RunBudgets, ToolContext, ToolPolicy, ToolRegistry,
            ToolSpec,
        },
        turns::{DeltaKind, DeltaSink},
        worker::{PreparedRun, ProcessAgentRun, RuntimeHost, RuntimeWorker},
    },
    models::{
        runtime::{AgentRun, ChatTrigger},
        workspace_scope::WorkspaceScope,
    },
};
use async_trait::async_trait;
use laravel::{
    config::{Env, app::App},
    crypt::{Cipher, Encrypter},
    str::Uuid,
    testing::MakesConsoleRequests,
    time::Timestamp,
};
use net::{NetPolicy, SafeClient};
use opencompany_ai::{Catalog, ChatRequest, Credentials, Message, Thinking, ToolCall};
use opencompany_authz::{
    Decision, Facts, Request,
    facts::{Actor, Agent, Context, Human, MemberRole, ToolContext as PolicyContext, Workspace},
};
use serde_json::{Value, json};

const MODEL_PROVIDER: &str = "z";
const TOKEN: &str = "AVOK-QUEUE-6472";
const QUESTION: &str = "First call read_channel with empty arguments. Then reply with the     verification code you read from the tool output. Use the tool even if you think you know the code.";

/// Test fixture that validates the scoped runtime against a real provider and
/// a real queue without relying on the messenger/policy workers' fixtures.
struct LiveHost {
    catalog: Catalog,
    defaults: ProviderDefaults,
    network: SafeClient,
    encrypter: Encrypter,
    deltas: Arc<AtomicUsize>,
}

struct LiveChat;

#[async_trait]
impl ChatToolAccess for LiveChat {
    async fn read_current_channel(&self, context: &ToolContext<'_>) -> laravel::Result<Value> {
        let workspace = context.scope.id();
        let channel = context.run.channel_id.as_deref().unwrap_or_default();
        let trigger = context
            .run
            .trigger_message_id
            .as_deref()
            .unwrap_or_default();
        let rows = laravel::db::query!(
            "SELECT messages.content FROM messages
             JOIN channels ON channels.id = messages.channel_id
             WHERE channels.workspace_id = {workspace} AND channels.id = {channel}
               AND messages.id <> {trigger}
             ORDER BY messages.timestamp DESC LIMIT 10"
        )
        .select()
        .await?;
        let messages: Vec<String> = rows
            .iter()
            .map(|row| row.try_get("content"))
            .collect::<laravel::Result<_>>()?;
        Ok(json!(messages))
    }

    async fn send_current_channel(&self, _: &ToolContext<'_>, _: &str) -> laravel::Result<Value> {
        Err(laravel::Error::msg(
            "This verification adapter only permits channel reads.",
        ))
    }
}

#[async_trait]
impl CodexCredentials for LiveHost {
    async fn credentials(&self, _: &WorkspaceScope) -> laravel::Result<Option<Credentials>> {
        Ok(None)
    }
}

impl DeltaSink for LiveHost {
    fn publish(&self, _: &AgentRun, _: u32, kind: DeltaKind, delta: &str) {
        if kind == DeltaKind::Text && !delta.is_empty() {
            self.deltas.fetch_add(1, Ordering::SeqCst);
        }
    }
}

#[async_trait]
impl ToolPolicy for LiveHost {
    async fn facts(
        &self,
        context: &ToolContext<'_>,
        _: &ToolSpec,
        _: &ToolCall,
    ) -> laravel::Result<Facts> {
        let workspace_id = context.scope.id().to_string();
        Ok(Facts {
            now: None,
            workspace: Workspace {
                id: workspace_id.clone(),
                ..Workspace::default()
            },
            actors: [
                (
                    "glm-agent".into(),
                    Actor::Agent(Agent {
                        name: None,
                        workspace_id: Some(workspace_id),
                        manager_id: None,
                        channel_grants: None,
                        contact_rules: Default::default(),
                    }),
                ),
                (
                    "glm-human".into(),
                    Actor::Human(Human {
                        workspace_role: Some(MemberRole::Member),
                        ..Human::default()
                    }),
                ),
            ]
            .into(),
            resource: None,
            context: Context::Tool(PolicyContext::default()),
        })
    }

    async fn record(&self, _: &ToolContext<'_>, _: &Request, _: &Decision) -> laravel::Result<()> {
        Ok(())
    }
}

#[async_trait]
impl ApprovalHook for LiveHost {
    async fn resolve(
        &self,
        _: &ToolContext<'_>,
        _: &CallSlot,
        _: &ToolCall,
        _: &str,
        _: &Decision,
    ) -> laravel::Result<Approval> {
        Ok(Approval::Denied)
    }
}

#[async_trait]
impl RuntimeHost for LiveHost {
    async fn prepare(
        &self,
        scope: &WorkspaceScope,
        run: &AgentRun,
    ) -> laravel::Result<PreparedRun> {
        let resolver = ProviderResolver {
            catalog: &self.catalog,
            defaults: &self.defaults,
            encrypter: &self.encrypter,
            network: &self.network,
            codex: self,
        };
        let provider = resolver.resolve(scope, Some(MODEL_PROVIDER)).await?;
        let workspace = scope.id();
        let channel = run.channel_id.as_deref().unwrap_or_default();
        let trigger = run.trigger_message_id.as_deref().unwrap_or_default();
        let row = laravel::db::query!(
            "SELECT messages.content FROM messages
             JOIN channels ON channels.id = messages.channel_id
             WHERE channels.workspace_id = {workspace} AND channels.id = {channel} AND messages.id = {trigger}"
        ).select_one().await?.ok_or_else(|| laravel::Error::msg("DM prompt fixture missing."))?;
        let prompt: String = row.try_get("content")?;
        let mut frame = ChatRequest::new(&provider.model, vec![Message::user(prompt)]);
        frame.options.thinking = Some(Thinking::Disabled);
        frame.options.temperature = Some(0.0);
        let mut registry = ToolRegistry::new(*scope);
        register_chat_tools(&mut registry, Arc::new(LiveChat))?;
        Ok(PreparedRun {
            provider: Box::new(provider),
            registry,
            frame,
            budgets: RunBudgets {
                max_steps: 4,
                max_output_tokens: 512,
                max_delegation_depth: 2,
            },
        })
    }

    async fn delivered(
        &self,
        scope: &WorkspaceScope,
        run: &AgentRun,
    ) -> laravel::Result<Option<String>> {
        let workspace = scope.id();
        let run_id = run.id;
        let row = laravel::db::query!(
            "SELECT messages.content FROM messages
             JOIN channels ON channels.id = messages.channel_id
             WHERE channels.workspace_id = {workspace} AND messages.agent_run_id = {run_id}"
        )
        .select_one()
        .await?;
        row.map(|row| row.try_get("content")).transpose()
    }

    async fn deliver(
        &self,
        scope: &WorkspaceScope,
        run: &AgentRun,
        text: &str,
    ) -> laravel::Result<()> {
        let workspace = scope.id();
        let message = Uuid::new_v4().to_string();
        let now = Timestamp::now();
        let channel = run.channel_id.as_deref().unwrap_or_default();
        let agent = run.agent_id.as_deref().unwrap_or_default();
        let run_id = run.id;
        laravel::db::query!(
            "INSERT INTO messages (id, content, author_id, channel_id, timestamp, agent_run_id)
             SELECT {message}, {text}, {agent}, id, {now}, {run_id} FROM channels
             WHERE channels.id = {channel} AND channels.workspace_id = {workspace}
             ON CONFLICT (agent_run_id) DO NOTHING"
        )
        .statement()
        .await?;
        Ok(())
    }
}

#[tokio::test]
#[ignore = "requires GLM_API_KEY and GLM_URL for the approved provider endpoint"]
async fn streamed_dm_tool_call_through_database_worker() {
    let key = env::var("GLM_API_KEY").expect("GLM_API_KEY required");
    let url = env::var("GLM_URL").expect("GLM_URL required");
    assert!(!key.trim().is_empty(), "GLM_API_KEY must be configured");
    let catalog = Catalog::bundled().unwrap();
    let endpoint = catalog
        .provider(MODEL_PROVIDER)
        .unwrap()
        .default_url
        .as_deref()
        .unwrap();
    assert!(
        url.trim_end_matches('/') == endpoint.trim_end_matches('/'),
        "GLM_URL differs from the coding endpoint"
    );

    support::ScratchDatabase::run(move |db| async move {
        assert!(db.migrate().status.success(), "Scratch database migrations failed");
        let key_material = Encrypter::generate_key(Cipher::Aes256Cbc);
        let encrypter = Encrypter::from_config(&App { key: Some(key_material.clone()), ..App::default() }).unwrap();
        let credentials = encrypter.encrypt_string(&json!({"api_key": key, "url": url}).to_string()).unwrap();
        let workspace = Uuid::new_v4();
        sql_seed(&db, workspace, credentials).await;
        let delta_count = Arc::new(AtomicUsize::new(0));
        let env = Env::from_iter([
            ("APP_ENV", "testing"),
            ("APP_URL", "http://localhost"),
            ("APP_KEY", key_material.as_str()),
            ("CACHE_STORE", "memory"),
            ("DATABASE_URL", db.database_url()),
            ("QUEUE_CONNECTION", "database"),
        ]);
        let worker = RuntimeWorker {
            host: Arc::new(LiveHost {
                catalog,
                defaults: ProviderDefaults::from_env(&env),
                network: SafeClient::new(NetPolicy::new()).unwrap(),
                encrypter: encrypter.clone(),
                deltas: Arc::clone(&delta_count),
            }),
            encrypter,
        };
        let app = app::app::configure(env).unwrap()
            .with_services(move |services| { services.instance(worker); })
            .create();
        let scope = WorkspaceScope::new(workspace);
        let trigger = ChatTrigger {
            message: QUESTION,
            message_id: "glm-trigger",
            channel_id: "glm-dm",
            author_id: "glm-human",
            agent_id: "glm-agent",
        };
        let run = app.scope(async || ProcessAgentRun::queue_chat(&scope, &trigger).await).await.unwrap();
        let duplicate = app.scope(async || ProcessAgentRun::queue_chat(&scope, &trigger).await).await.unwrap();
        assert_eq!(duplicate, run);
        let queued: i64 = laravel::db::sqlx::query_scalar("SELECT count(*) FROM web_jobs")
            .fetch_one(&db.pool).await.unwrap();
        assert_eq!(queued, 1, "Duplicate dispatch creates just one physical job");
        tokio::time::timeout(Duration::from_secs(180), app.command("queue:work --stop-when-empty"))
            .await.expect("runtime worker deadline").assert_successful();

        use laravel::db::sqlx;
        let status: String = sqlx::query_scalar("SELECT status FROM agent_runs WHERE id = $1")
            .bind(run).fetch_one(&db.pool).await.unwrap();
        assert_eq!(status, "completed");
        let content: String = sqlx::query_scalar("SELECT content FROM messages WHERE agent_run_id = $1")
            .bind(run).fetch_one(&db.pool).await.unwrap();
        assert!(content.contains(TOKEN), "The delivered DM must use the tool's verified content");
        assert!(delta_count.load(Ordering::SeqCst) > 0, "Text streamed incrementally");
        let tool_completed: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM agent_tool_executions WHERE agent_run_id = $1 AND tool_name = 'read_channel' AND status = 'completed')"
        ).bind(run).fetch_one(&db.pool).await.unwrap();
        assert!(tool_completed, "The model's read_channel call must pass the durable tool ledger");
        let usage_rows: i64 = sqlx::query_scalar("SELECT count(*) FROM llm_usage_events WHERE task_id = (SELECT task_id::text FROM agent_runs WHERE id = $1)")
            .bind(run).fetch_one(&db.pool).await.unwrap();
        assert!(usage_rows >= 2, "The tool turn and the answer both incur usage");
    }).await;
}

/// Seed an isolated, existing-schema DM with a trigger and an earlier message.
async fn sql_seed(db: &support::ScratchDatabase, workspace: Uuid, credentials: String) {
    use laravel::db::sqlx;
    sqlx::query(
        "INSERT INTO workspaces (id, name, slug) VALUES ($1, 'Runtime live', 'runtime-live')",
    )
    .bind(workspace)
    .execute(&db.pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO users (id, name, type, status, workspace_id) VALUES
        ('glm-agent', 'Runtime Agent', 'agent', 'idle', $1),
        ('glm-human', 'Runtime Human', 'human', 'idle', NULL)",
    )
    .bind(workspace)
    .execute(&db.pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO workspace_members (id, workspace_id, user_id)
        VALUES (gen_random_uuid(), $1, 'glm-human')",
    )
    .bind(workspace)
    .execute(&db.pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO channels (id, name, type, workspace_id)
        VALUES ('glm-dm', 'Runtime DM', 'dm', $1)",
    )
    .bind(workspace)
    .execute(&db.pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO messages (id, content, author_id, channel_id, timestamp)
        VALUES ('glm-code', $1, 'glm-human', 'glm-dm', now() - interval '1 minute'),
               ('glm-trigger', $2, 'glm-human', 'glm-dm', now())",
    )
    .bind(TOKEN)
    .bind(QUESTION)
    .execute(&db.pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO integration_settings (id, workspace_id, integration_id, config, enabled)
        VALUES ('glm-provider', $1, $2, $3, true)",
    )
    .bind(workspace)
    .bind(MODEL_PROVIDER)
    .bind(credentials)
    .execute(&db.pool)
    .await
    .unwrap();
}
