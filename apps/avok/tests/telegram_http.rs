//! Exercise the real Avok webhook, receipt state, queue and Mini App contract
//! with a deterministic model and a loopback Bot API.

mod support;

#[path = "support/openapi.rs"]
mod openapi;

use std::{
    sync::{Arc, Mutex},
    time::Duration,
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
            worker::{PreparedRun, RuntimeHost, RuntimeWorker},
        },
    },
    models::{
        chat as store,
        runtime::{AgentRun, ToolPosition},
        workspace_scope::WorkspaceScope,
    },
};
use async_trait::async_trait;
use laravel::{
    config::{Env, app::App},
    crypt::{Cipher, Encrypter},
    testing::{MakesConsoleRequests, MakesHttpRequests},
    time::Timestamp,
};
use opencompany_ai::{
    AiError, ChatRequest, Event, Message, StopReason, ToolCall, ToolDefinition, Usage,
};
use opencompany_authz::{Decision, facts::ToolContext as PolicyContext, policy::ActionClass};
use serde_json::{Value, json};
use uuid::Uuid;

const BOT: &str = "123456:avok_fixture_token";
const SECRET: &str = "avok_test_webhook";
const HOOK: &str = "/api/webhooks/chat/telegram";
const WORKSPACES: &str = "/telegram/mini-app/workspaces";
const CONTEXT: &str = "/telegram/mini-app/workspaces/{workspace}/context";
const PANEL: &str = "/telegram/mini-app/workspaces/{workspace}/panels/{panel}";
const RECEIPTS: &str = "/workspaces/{workspace}/telegram/receipts";
const REPLAY: &str = "/workspaces/{workspace}/telegram/receipts/{receipt}/replay";

struct EchoHost;

#[async_trait]
impl ToolPolicy for EchoHost {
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
impl ApprovalHook for EchoHost {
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

struct GatedTool;

#[async_trait]
impl Tool for GatedTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            definition: ToolDefinition {
                name: "telegram_fixture_gate".into(),
                description: "Test a governed Telegram approval.".into(),
                parameters: json!({"type": "object", "additionalProperties": false}),
            },
            action_class: ActionClass::ReversibleEdit,
            source: ToolSource::BuiltIn,
            model_visible: true,
            definition_revision: None,
        }
    }

    async fn execute(&self, _: &ToolContext<'_>, _: Value) -> laravel::Result<Value> {
        Ok(json!({"result": "approved"}))
    }
}

impl DeltaSink for EchoHost {
    fn publish(&self, _: &AgentRun, _: u32, _: DeltaKind, _: &str) {}
}

#[async_trait]
impl RuntimeHost for EchoHost {
    async fn prepare(
        &self,
        scope: &WorkspaceScope,
        run: &AgentRun,
    ) -> laravel::Result<PreparedRun> {
        let channel = run.channel_id.as_deref().ok_or_else(chat::not_found)?;
        let trigger = run
            .trigger_message_id
            .as_deref()
            .ok_or_else(chat::not_found)?;
        let row = store::message(scope, channel, trigger)
            .await?
            .ok_or_else(chat::not_found)?;
        let mut registry = ToolRegistry::new(*scope);
        registry.register(Arc::new(GatedTool))?;
        Ok(PreparedRun {
            provider: Box::new(EchoProvider(row.content.clone())),
            registry,
            frame: ChatRequest::new("fixture", vec![Message::user(row.content)]),
            budgets: RunBudgets {
                max_steps: 2,
                max_tool_calls: 2,
                max_output_tokens: 512,
                max_delegation_depth: 1,
            },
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

struct EchoProvider(String);

#[async_trait]
impl TurnProvider for EchoProvider {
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
        let gated = self.0 == "ask approval"
            && !matches!(request.messages.last(), Some(Message::Tool { .. }));
        let (output, reason) = if gated {
            (
                Event::ToolCallEnd {
                    index: 0,
                    call: ToolCall {
                        id: "fixture-approve".into(),
                        name: "telegram_fixture_gate".into(),
                        arguments: json!({}),
                        signature: None,
                    },
                },
                StopReason::ToolCalls,
            )
        } else {
            (
                Event::TextDelta {
                    index: 0,
                    delta: format!("Echo: {}", self.0),
                },
                StopReason::Stop,
            )
        };
        Ok(ProviderTurn::Streaming(Box::pin(
            futures_util::stream::iter([Ok(output), Ok(Event::Stop { reason })]),
        )))
    }
}

/// The first authenticated reply send hits a Telegram rate limit. The durable
/// row should hold its delay and the next attempt should record the message ID.
async fn fake_bot() -> (String, Arc<Mutex<Vec<Value>>>, tokio::task::JoinHandle<()>) {
    use axum::{Json, Router, extract::State, http::StatusCode, routing::post};

    async fn send(
        State(writes): State<Arc<Mutex<Vec<Value>>>>,
        Json(body): Json<Value>,
    ) -> (StatusCode, Json<Value>) {
        let mut writes = writes.lock().unwrap();
        writes.push(body);
        if writes.len() == 1 {
            (
                StatusCode::TOO_MANY_REQUESTS,
                Json(
                    json!({"ok":false,"error_code":429,"description":"Too Many Requests", "parameters":{"retry_after":2}}),
                ),
            )
        } else {
            (
                StatusCode::OK,
                Json(json!({"ok":true,"result":{"message_id":88}})),
            )
        }
    }

    async fn set_webhook(
        State(writes): State<Arc<Mutex<Vec<Value>>>>,
        Json(body): Json<Value>,
    ) -> (StatusCode, Json<Value>) {
        let mut writes = writes.lock().unwrap();
        let first = writes.iter().all(|body| body.get("secret_token").is_none());
        writes.push(body);
        if first {
            // The provider may have accepted the update before the failure.
            return (
                StatusCode::BAD_GATEWAY,
                Json(json!({"ok":false,"error_code":502,"description":"Uncertain registration"})),
            );
        }
        (StatusCode::OK, Json(json!({"ok":true,"result":true})))
    }

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = format!("http://{}", listener.local_addr().unwrap());
    let writes = Arc::new(Mutex::new(Vec::new()));
    // axum path parameters must occupy a full segment. Keep the fixture generic
    // and assert the resulting wire destination in the test.
    let routes = Router::new()
        .route("/{bot}/sendMessage", post(send))
        .route(
            "/{bot}/answerCallbackQuery",
            post(|| async { Json(json!({"ok":true, "result":true})) }),
        )
        .route("/{bot}/setWebhook", post(set_webhook))
        .route("/{bot}/setMyCommands", post(|| async { Json(json!({"ok":true, "result":true})) }))
        .route("/{bot}/getWebhookInfo", post(|| async { Json(json!({"ok":true, "result":{
            "url":"http://localhost/api/webhooks/chat/telegram", "pending_update_count":0
        }})) }))
        .route("/{bot}/getMe", post(|| async { Json(json!({"ok":true, "result":{
            "id":123456, "is_bot":true, "first_name":"Test", "username":"test_bot",
            "can_join_groups":true, "can_read_all_group_messages":false, "supports_guest_queries":false,
            "supports_inline_queries":false, "needs_inline_query_location":false, "can_connect_to_business":false,
            "has_main_web_app":false, "has_topics_enabled":false, "allows_users_to_create_topics":false,
            "has_topic_sidebar":false, "can_manage_bots":false, "supports_join_request_queries":false
        }})) }))
        .with_state(Arc::clone(&writes));
    let task = tokio::spawn(async move { axum::serve(listener, routes).await.unwrap() });
    (address, writes, task)
}

async fn seed(
    db: &support::ScratchDatabase,
    workspace: Uuid,
    other: Uuid,
    encrypted: &str,
    other_encrypted: &str,
) {
    db.connection.query("INSERT INTO workspaces (id,name,slug,governance_preset) VALUES ($1,'Primary','primary-team','personal'),($2,'Other','other','personal')")
        .bind(workspace).bind(other).statement().await.unwrap();
    // The historical users table defaults to offline. This agent must be
    // available so the worker can admit its queued Telegram run.
    db.connection.query(
        "INSERT INTO users (id,name,type,status,workspace_id) VALUES
        ('tg-human','Telegram Human','human','offline',NULL),('tg-foreign','Other Human','human','offline',NULL),
        ('tg-member','Telegram Member','human','offline',NULL),
        ('tg-agent','Telegram Agent','agent','idle',$1)",
    )
    .bind(workspace)
    .statement()
    .await
    .unwrap();
    db.connection
        .query(
            "INSERT INTO workspace_members (id,workspace_id,user_id,role) VALUES
        (gen_random_uuid(),$1,'tg-human','admin'),(gen_random_uuid(),$2,'tg-foreign','admin'),
        (gen_random_uuid(),$1,'tg-member','member')",
        )
        .bind(workspace)
        .bind(other)
        .statement()
        .await
        .unwrap();
    db.connection
        .query(
            "INSERT INTO integration_settings (id,workspace_id,integration_id,config,enabled)
        VALUES ('tg-setting',$1,'telegram',$2,true),('tg-other-setting',$3,'telegram',$4,true)",
        )
        .bind(workspace)
        .bind(encrypted)
        .bind(other)
        .bind(other_encrypted)
        .statement()
        .await
        .unwrap();
    db.connection
        .query("UPDATE users SET email_verified_at = timezone('UTC', now()) WHERE type = 'human'")
        .statement()
        .await
        .unwrap();
    db.connection.query("INSERT INTO agent_permissions (id,agent_id,scope_type,scope_key,permission,requires_approval)
        VALUES ('tg-fixture-gate','tg-agent','tool','telegram_fixture_gate','allow',true)")
        .statement().await.unwrap();
    db.connection.query(
        "INSERT INTO user_external_identities (id,user_id,provider,external_id)
        VALUES ('tg-link','tg-human','telegram','12'),('tg-member-link','tg-member','telegram','14')",
    )
    .statement()
    .await
    .unwrap();
}

fn init_data() -> String {
    use laravel_core::crypt::hmac;
    let user = r#"{"id":12,"username":"linked"}"#;
    let date = Timestamp::now().as_second().to_string();
    let key = hex::decode(hmac::sign(b"WebAppData", [BOT])).unwrap();
    let body = format!("auth_date={date}\nuser={user}");
    let signature = hmac::sign(&key, [&body]);
    url::form_urlencoded::Serializer::new(String::new())
        .append_pair("auth_date", &date)
        .append_pair("user", user)
        .append_pair("hash", &signature)
        .finish()
}

fn telegram_message(update_id: u64, message_id: u64, actor: u64, text: &str) -> Value {
    json!({"update_id": update_id, "message":{
        "message_id":message_id,"from":{"id":actor,"is_bot":false,"first_name":"Person"},
        "chat":{"id":actor,"type":"private"}, "date":Timestamp::now().as_second(),"text":text}})
}

/// Wait for the expected jobs to be reservable and for any scheduled
/// delivery to have passed its own retry deadline.
async fn wait_for_queue(db: &support::ScratchDatabase, expected: i64) {
    tokio::time::timeout(Duration::from_secs(15), async {
        let mut tick = tokio::time::interval(Duration::from_millis(50));
        loop {
            tick.tick().await;
            let (queued, due, deferred): (i64, i64, bool) = db
                .connection
                .query(
                    "SELECT count(*), count(*) FILTER (
                    WHERE reserved_at IS NULL AND available_at <= timezone('UTC', now())
                 ), EXISTS (
                    SELECT 1 FROM telegram_deliveries
                    WHERE status = 'pending' AND available_at > timezone('UTC', now())
                 ) FROM web_jobs",
                )
                .select_one_as()
                .await
                .unwrap()
                .unwrap();
            assert_eq!(
                queued, expected,
                "Expected durable queue jobs before draining"
            );
            if due == expected && !deferred {
                return;
            }
        }
    })
    .await
    .expect("queued Telegram jobs must become due");
}

/// Capture committed progress without printing job payloads, message text,
/// signed link URLs or callback tokens.
async fn pipeline_state(db: &support::ScratchDatabase) -> String {
    db.connection
        .query(
            "SELECT jsonb_build_object(
            'agent_status', (SELECT status FROM users WHERE id = 'tg-agent'),
            'runs', (SELECT jsonb_agg(run) FROM (
                SELECT id, status FROM agent_runs ORDER BY created_at, id
            ) run),
            'queued_jobs', (SELECT jsonb_agg(job) FROM (
                SELECT id, queue, attempts, available_at, reserved_at
                FROM web_jobs ORDER BY id
            ) job),
            'failed_job_count', (SELECT count(*) FROM web_failed_jobs),
            'deliveries', (SELECT jsonb_agg(delivery) FROM (
                SELECT chat_id, avok_key, status, attempts, available_at
                FROM telegram_deliveries ORDER BY created_at, id
            ) delivery),
            'receipts', (SELECT jsonb_agg(receipt) FROM (
                SELECT update_id, status, retry_count, available_at
                FROM telegram_update_receipts ORDER BY update_id
            ) receipt)
        )::text",
        )
        .scalar::<String>()
        .await
        .map_or_else(
            |error| format!("Pipeline state unavailable ({error})"),
            Option::unwrap_or_default,
        )
}

#[tokio::test]
async fn webhook_runtime_and_bot_retry_share_durable_receipts() {
    support::ScratchDatabase::run(|db| async move {
        assert!(db.migrate().status.success());
        let (bot_api, writes, bot) = fake_bot().await;
        let key = Encrypter::generate_key(Cipher::Aes256Cbc);
        let encrypter = Encrypter::from_config(&App { key: Some(key.clone()), ..Default::default() }).unwrap();
        let encrypted = encrypter.encrypt_string(&json!({"api_key":BOT,"webhook_secret":SECRET,
            "default_agent_id":"tg-agent","bot_username":"test_bot"}).to_string()).unwrap();
        let workspace = Uuid::new_v4();
        let other = Uuid::new_v4();
        let other_encrypted = encrypter.encrypt_string(&json!({"api_key":BOT,
            "webhook_secret":"other_workspace_secret","bot_username":"test_bot"}).to_string()).unwrap();
        seed(&db, workspace, other, &encrypted, &other_encrypted).await;
        let env = Env::from_iter([
            ("APP_ENV","testing"), ("APP_URL","http://localhost"), ("APP_KEY",key.as_str()),
            ("CACHE_STORE","memory"), ("SESSION_DRIVER","memory"), ("DATABASE_URL",db.url()),
            ("QUEUE_CONNECTION","database"), ("TELEGRAM_BOT_API_BASE_URL",bot_api.as_str()),
            ("TELEGRAM_TEXT_BATCH_WINDOW_SECONDS","3"),
        ]);
        let worker = RuntimeWorker { host: Arc::new(EchoHost), encrypter };
        let app = app::app::configure(env).unwrap().with_services(move |services| {
            services.instance(worker);
        }).create();

        // A bad proof cannot create a receipt. A redelivery increments only
        // the duplicate counter, and adjacent plain text is one prompt.
        app.post(HOOK).header("x-telegram-bot-api-secret-token", "wrong")
            .json(telegram_message(99, 99, 12, "invalid secret")).await.assert_status(401);
        let first = telegram_message(100, 1, 12, "hello");
        for update in [first.clone(), first, telegram_message(101, 2, 12, "world"),
            telegram_message(102, 3, 13, "untrusted")] {
            app.post(HOOK).header("x-telegram-bot-api-secret-token", SECRET)
                .json(update).await.assert_status(200);
        }
        let count: i64 = db.connection.query("SELECT count(*) FROM telegram_update_receipts")
            .scalar().await.unwrap().unwrap();
        assert_eq!(count, 3);
        wait_for_queue(&db, 3).await;
        // Three receipt jobs, one model run and one delivery attempt. Stop
        // before consuming the retry, even if the CI runner stalls.
        let worker = app.command("queue:work --stop-when-empty --max-jobs=5").await;
        worker.assert_successful();
        let runs: Vec<(String, Option<String>)> = db.connection.query(
            "SELECT status,last_error FROM agent_runs ORDER BY created_at",
        ).select_as().await.unwrap();
        assert_eq!(
            runs, [("completed".into(), None)],
            "Telegram run did not complete. Worker stdout: {}. Worker stderr: {}",
            worker.output(), worker.error_output(),
        );
        let delivery: Option<(String, i32, bool)> = db.connection.query(
            "SELECT status,attempts,available_at IS NOT NULL FROM telegram_deliveries",
        ).select_one_as().await.unwrap();
        assert_eq!(delivery, Some(("pending".into(), 1, true)), "First Bot API send must persist a retry");
        wait_for_queue(&db, 1).await;
        app.command("queue:work --stop-when-empty").await.assert_successful();

        let sent: (String, i32, Option<String>) = db.connection.query(
            "SELECT status,attempts,telegram_message_id FROM telegram_deliveries",
        ).select_one_as().await.unwrap().unwrap();
        assert_eq!(sent, ("sent".into(), 2, Some("88".into())));
        let reply_alias: i64 = db.connection.query(
            "SELECT count(*) FROM telegram_message_mappings WHERE telegram_message_id='88' AND mapping_type='avok_outbound'",
        ).scalar().await.unwrap().unwrap();
        assert_eq!(reply_alias, 1, "The successful reply is a Telegram thread anchor");
        let receipts: Vec<(String, String, i32)> = db.connection.query(
            "SELECT update_id,status,duplicate_count FROM telegram_update_receipts ORDER BY update_id",
        ).select_as().await.unwrap();
        assert_eq!(receipts, [("100".into(),"processed".into(),1),("101".into(),"processed".into(),0),("102".into(),"untrusted".into(),0)]);
        let messages: i64 = db.connection.query("SELECT count(*) FROM messages")
            .scalar().await.unwrap().unwrap();
        assert_eq!(messages, 2);
        {
            let writes = writes.lock().unwrap();
            assert_eq!(writes.len(), 2);
            assert_eq!(writes[0], writes[1]);
            assert_eq!(writes[1]["chat_id"], "12");
            let reply: Value = serde_json::from_str(writes[1]["reply_parameters"].as_str().unwrap()).unwrap();
            assert_eq!(reply["message_id"], 1);
            assert_eq!(writes[1]["text"], "Echo: hello\nworld");
        }

        // A workspace or browser session cannot substitute for Mini App proof.
        let launch = json!({"init_data":init_data()});
        let prefix = "/api/v1/telegram/mini-app/workspaces";
        let result = app.post(prefix).json(launch.clone()).await;
        openapi::assert_response(&result, "post", WORKSPACES, 200);
        assert_eq!(result.json()["data"].as_array().unwrap().len(), 1);
        let context = app.post(format!("{prefix}/{workspace}/context")).json(launch.clone()).await;
        openapi::assert_response(&context, "post", CONTEXT, 200);
        assert!(context.json()["panels"].as_array().unwrap().contains(&json!("docs")));
        let panel = app.post(format!("{prefix}/{workspace}/panels/identity")).json(launch.clone()).await;
        openapi::assert_response(&panel, "post", PANEL, 200);

        // The signed actor sees the same documents as Docs, with a bounded
        // plain-text detail and a workspace bookmark. A foreign ID is hidden.
        db.connection.query("INSERT INTO documents (id, workspace_id, title, content, content_format, author_id)
            VALUES ('tg-doc', $1, 'Telegram document', '<p>Review notes</p>', 'html', 'tg-human'),
                   ('tg-other-doc', $2, 'Other document', '', 'markdown', 'tg-foreign')")
            .bind(workspace).bind(other).statement().await.unwrap();
        let docs = format!("{prefix}/{workspace}/panels/docs");
        let listed = app.post(&docs).json(launch.clone()).await;
        openapi::assert_response(&listed, "post", PANEL, 200);
        assert_eq!(listed.json()["total_count"], 1);
        assert_eq!(listed.json()["items"][0]["id"], "tg-doc");
        assert_eq!(listed.json()["items"][0]["type"], "html");
        let detail = app.post(&docs).json(json!({"init_data":init_data(), "target_id":"tg-doc"})).await;
        openapi::assert_response(&detail, "post", PANEL, 200);
        assert_eq!(detail.json()["content_excerpt"], "Review notes");
        assert_eq!(detail.json()["web_url"], "/w/primary-team/docs?document=tg-doc");
        let foreign = app.post(&docs).json(json!({"init_data":init_data(), "target_id":"tg-other-doc"})).await;
        openapi::assert_response(&foreign, "post", PANEL, 404);

        let denied = app.post(format!("{prefix}/{other}/context")).json(launch).await;
        openapi::assert_response(&denied, "post", CONTEXT, 404);
        let bad = app.post(prefix).json(json!({"init_data":"hash=bad"})).await;
        openapi::assert_response(&bad, "post", WORKSPACES, 401);

        let receipt_id: Uuid = db.connection.query(
            "SELECT id FROM telegram_update_receipts WHERE update_id='100'",
        ).scalar().await.unwrap().unwrap();
        let listed = app.get(format!("/api/v1/workspaces/{workspace}/telegram/receipts"))
            .with_session(app.scope(async || app::testing::acting_as("tg-human")).await).await;
        openapi::assert_response(&listed, "get", RECEIPTS, 200);
        let denied = app.post(format!("/api/v1/workspaces/{other}/telegram/receipts/{receipt_id}/replay"))
            .with_session(app.scope(async || app::testing::acting_as("tg-foreign")).await)
            .with_session(json!({"_token":"telegram-xsrf"}))
            .header("x-xsrf-token","telegram-xsrf").header("idempotency-key","retry-a")
            .await;
        openapi::assert_response(&denied, "post", REPLAY, 404);
        // A private member sees a read-only card. An eligible approver
        // receives buttons, and copying one to another user cannot consume it.
        for (update, actor) in [(103, 12), (104, 14)] {
            app.post(HOOK).header("x-telegram-bot-api-secret-token", SECRET)
                .json(telegram_message(update, 5, actor, "ask approval")).await.assert_status(200);
        }
        wait_for_queue(&db, 2).await;
        app.command("queue:work --stop-when-empty").await.assert_successful();
        // #65 and this backend change merge independently. The same test
        // checks the new schema as soon as the bundle is available.
        let normalized_contract = openapi::operations(&["Integrations"])
            .contains(&("post", "/workspaces/{workspace}/telegram/check-health"));
        let approvals = app.post(format!("{prefix}/{workspace}/panels/approvals"))
            .json(json!({"init_data":init_data()})).await;
        approvals.assert_status(200);
        if normalized_contract {
            openapi::assert_response(&approvals, "post", PANEL, 200);
        }
        assert_eq!(approvals.json()["web_url"], "/w/primary-team/approvals");
        assert_eq!(approvals.json()["items"].as_array().unwrap().len(), 1);
        let token = {
            let writes = writes.lock().unwrap();
            let approval = writes.iter().find(|call| call["chat_id"] == "12" && call.get("reply_markup").is_some()).expect("approver's card");
            let member_card = writes.iter().find(|call| call["chat_id"] == "14").expect("member's card");
            assert!(member_card.get("reply_markup").is_none());
            let markup: Value = serde_json::from_str(approval["reply_markup"].as_str().unwrap()).unwrap();
            markup["inline_keyboard"][0][0]["callback_data"].as_str().unwrap().to_owned()
        };
        for (update, actor, expected) in [(105, 14, "pending"), (106, 12, "approved")] {
            app.post(HOOK).header("x-telegram-bot-api-secret-token", SECRET).json(json!({
                "update_id": update,
                "callback_query": {
                    "id": format!("{update}"), "from": {"id": actor, "is_bot": false, "first_name": "Person"},
                    "data": token, "message": {"message_id":88, "chat":{"id":actor,"type":"private"}}
                }
            })).await.assert_status(200);
            app.command("queue:work --stop-when-empty").await.assert_successful();
            let (state, exception): (String, Option<String>) = db.connection.query(
                "SELECT a.status, a.tool_execution_context->>'decision_scope'
                 FROM approval_requests a JOIN agent_runs r
                 ON a.tool_execution_context->'runtime'->>'run_id' = r.id::text
                 WHERE r.on_behalf_of_user_id = 'tg-human'",
            ).select_one_as().await.unwrap().unwrap();
            assert_eq!(state, expected);
            assert_eq!(exception, None, "Telegram answers must not persist a reusable exception");
        }
        // A genuine link round-trips through the private Bot API outbox. A
        // foreign workspace member and a tampered query cannot claim it.
        app.post(HOOK).header("x-telegram-bot-api-secret-token", SECRET)
            .json(telegram_message(107, 6, 15, "/link")).await.assert_status(200);
        app.command("queue:work --stop-when-empty").await.assert_successful();
        let link_text = writes.lock().unwrap().iter()
            .find(|call| call["chat_id"] == "15")
            .and_then(|call| call["text"].as_str())
            .map(str::to_owned);
        let Some(link_text) = link_text else {
            panic!("/link produced no Bot API message. {}", pipeline_state(&db).await);
        };
        let (_, url) = link_text.split_once(": ").expect("Expected the account link notice");
        let link = url::Url::parse(&url.replace("&amp;", "&"))
            .expect("Expected an absolute account link");
        let path = format!("{}?{}", link.path(), link.query().unwrap());
        let human_session = app.scope(async || app::testing::acting_as("tg-human")).await;
        let foreign_session = app.scope(async || app::testing::acting_as("tg-foreign")).await;
        app.get(&path).with_session(foreign_session).await.assert_status(404);
        app.get(format!("{path}&tampered=1")).with_session(human_session.clone())
            .await.assert_status(403);
        app.get(&path).with_session(human_session).await.assert_status(302);
        let owner: String = db.connection.query(
            "SELECT user_id FROM user_external_identities WHERE provider='telegram' AND external_id='15'"
        ).scalar().await.unwrap().unwrap();
        assert_eq!(owner, "tg-human");
        // #65's normalized operations return the shared timestamp shape.
        let human_session = app.scope(async || app::testing::acting_as("tg-human")).await;
        let command = |path: &str, key: &str| app.post(format!("/api/v1/workspaces/{workspace}/telegram/{path}"))
            .with_session(human_session.clone())
            .with_session(json!({"_token": "telegram-xsrf"}))
            .header("x-xsrf-token", "telegram-xsrf").header("idempotency-key", key);
        for path in ["check-health", "sync-profile", "repair"] {
            let response = command(path, path).await;
            response.assert_status(200);
            if normalized_contract {
                openapi::assert_response(&response, "post", &format!("/workspaces/{{workspace}}/telegram/{path}"), 200);
            }
        }
        let rotation = "webhook/rotate-secret";
        command(rotation, "fixture-rotation").await.assert_status(422);
        let staged = writes.lock().unwrap().last().unwrap()["secret_token"].as_str().unwrap().to_owned();
        assert!(staged != SECRET, "Rotate to a new credential");
        for (index, secret) in [SECRET, staged.as_str()].into_iter().enumerate() {
            app.post(HOOK).header("x-telegram-bot-api-secret-token", secret)
                .json(telegram_message(108 + index as u64, 10 + index as u64, 13, "untrusted")).await.assert_status(200);
        }
        // The retry reuses the candidate, and subsequent replays never set the webhook again.
        for _ in 0..2 {
            let response = command(rotation, "fixture-rotation").await;
            response.assert_status(200);
            if normalized_contract {
                openapi::assert_response(&response, "post",
                    "/workspaces/{workspace}/telegram/webhook/rotate-secret", 200);
            }
        }
        {
            let sent = writes.lock().unwrap();
            let tokens: Vec<_> = sent.iter().filter_map(|row| row["secret_token"].as_str()).collect();
            assert!(tokens.len() == 2 && tokens.iter().all(|token| *token == staged));
        }
        app.post(HOOK).header("x-telegram-bot-api-secret-token", SECRET)
            .json(telegram_message(110, 12, 13, "untrusted")).await.assert_status(401);
        app.post(HOOK).header("x-telegram-bot-api-secret-token", staged)
            .json(telegram_message(110, 12, 13, "untrusted")).await.assert_status(200);
        bot.abort();
    }).await;
}
