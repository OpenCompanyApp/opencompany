//! Exercise WS and SSE on a real HTTP connection, with the production identity
//! and authorization adapters and independent transactions for log writes.

#[path = "support/openapi.rs"]
mod openapi;
mod support;

use std::{convert::Infallible, sync::Arc, time::Duration};

use app::{
    domains::events::{Actor, ActorType, EventAudience, EventEnvelope, EventLog, EventRoute, Gateway},
    models::workspace_scope::WorkspaceScope,
};
use futures_util::{SinkExt, StreamExt};
use laravel::{
    crypt::{Cipher, Encrypter},
    foundation::Application,
    testing::MakesConsoleRequests,
};
use net::{NetPolicy, SafeClient};
use opencompany_stream::{
    ClientFrame, Cursor, Ephemeral, ErrorCode, EventPage, Id, PresenceMember, ServerFrame, Topic, VERSION,
    WEBSOCKET_SUBPROTOCOL, decode_server, decode_sse_event, encode_client,
};
use reqwest::{Client, Method, Response, StatusCode};
use serde_json::{Value, json};
use tokio::{net::TcpListener, sync::Notify, time::timeout};
use tokio_tungstenite::{
    connect_async,
    tungstenite::{Message, client::IntoClientRequest},
};
use uuid::Uuid;

use support::ScratchDatabase;

const HTTP_TIMEOUT: Duration = Duration::from_secs(8);
const DM_TIMEOUT: Duration = Duration::from_secs(45);
const SECRET: &str = "Local-fixture-Password-2831!";
const DM_PROMPT: &str = "Check this message with the read_channel tool.";
const DM_ANSWER: &str = "I read your message.";
type Socket = tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

struct Web {
    client: Client,
    origin: String,
    path: String,
    cookie: String,
    xsrf: String,
    workspace: Uuid,
    user: String,
}

struct Running {
    application: Application,
    gateway: Gateway,
    task: tokio::task::JoinHandle<()>,
    origin: String,
}

impl Drop for Running {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl Running {
    /// Start the production request router with a scratch DB and local port.
    async fn start(db: &ScratchDatabase) -> Self {
        Self::start_with_provider(db, None).await
    }

    /// With a provider fixture, share one app and gateway with the database
    /// worker and permit the fixture's loopback address and port.
    async fn start_with_provider(db: &ScratchDatabase, provider: Option<&FakeProvider>) -> Self {
        let migration = db.migrate();
        assert!(
            migration.status.success(),
            "{}",
            String::from_utf8_lossy(&migration.stderr)
        );
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let mut vars = vec![
            ("DATABASE_URL".into(), db.url().into()),
            ("APP_URL".into(), origin.clone()),
            ("APP_ENV".into(), "testing".into()),
            ("BCRYPT_ROUNDS".into(), "4".into()),
            ("APP_KEY".into(), Encrypter::generate_key(Cipher::Aes256Cbc)),
            ("SESSION_DRIVER".into(), "database".into()),
            ("CACHE_STORE".into(), "memory".into()),
        ];
        if let Some(provider) = provider {
            vars.extend([
                ("QUEUE_CONNECTION".into(), "database".into()),
                ("AI_DEFAULT_FOR_AGENTS".into(), "z:glm-5.1".into()),
                ("ZAI_API_KEY".into(), "fixture-key".into()),
                ("Z_URL".into(), provider.origin.clone()),
            ]);
        } else {
            vars.push(("QUEUE_CONNECTION".into(), "sync".into()));
        }
        let env = app::testing::environment(vars);
        let app = {
            let builder = app::configure(env).unwrap();
            if let Some(provider) = provider {
                let client = provider.client.clone();
                builder
                    .with_services(move |services| {
                        services.instance(client);
                    })
                    .create()
            } else {
                builder.create()
            }
        };
        let gateway = (*app.resolve::<Gateway>().await).clone();
        let router = app.clone().into_router();
        let task = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        Self {
            application: app,
            gateway,
            origin,
            task,
        }
    }

    /// Set up a workspace through the actual API, carrying the browser's
    /// session cookie and CSRF header through subsequent requests.
    async fn setup(&self, db: &ScratchDatabase) -> Web {
        let client = Client::builder().connect_timeout(HTTP_TIMEOUT).build().unwrap();
        let mut cookies = std::collections::BTreeMap::new();
        let csrf = client
            .get(format!("{}/api/v1/auth/csrf", self.origin))
            .send()
            .await
            .unwrap();
        assert!(csrf.status().is_success());
        read_cookies(&csrf, &mut cookies);
        let setup = client
            .post(format!("{}/api/v1/setup", self.origin))
            .header("Cookie", cookie_header(&cookies))
            .header("Origin", &self.origin)
            .header("Accept", "application/json")
            .header("X-XSRF-TOKEN", xsrf(&cookies))
            .json(&json!({
                "name": "Stream tester", "email": "stream@example.test", "workspace_name": "Stream tests",
                "password": SECRET, "password_confirmation": SECRET
            }))
            .send()
            .await
            .unwrap();
        let status = setup.status();
        read_cookies(&setup, &mut cookies);
        assert!(
            status.is_success(),
            "setup status {status}: {}",
            setup.text().await.unwrap()
        );
        let (workspace, user): (Uuid, String) = db
            .connection
            .query("SELECT id, owner_id FROM public.workspaces")
            .select_one_as()
            .await
            .unwrap()
            .unwrap();
        Web {
            client,
            origin: self.origin.clone(),
            path: format!("/api/v1/workspaces/{workspace}"),
            cookie: cookie_header(&cookies),
            xsrf: xsrf(&cookies),
            workspace,
            user,
        }
    }
}

/// Serve two Chat Completions turns over SSE. Production still parses the
/// provider stream and invokes the real registered tool between turns.
struct FakeProvider {
    origin: String,
    client: SafeClient,
    finish_reply: Arc<Notify>,
    task: tokio::task::JoinHandle<()>,
}

impl Drop for FakeProvider {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl FakeProvider {
    async fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let mut policy = NetPolicy::new();
        policy
            .allow_private_hosts(["127.0.0.1"])
            .unwrap()
            .ports([address.port()])
            .connect_timeout(DM_TIMEOUT)
            .total_timeout(DM_TIMEOUT);
        let finish_reply = Arc::new(Notify::new());
        let router = axum::Router::new()
            .route("/chat/completions", axum::routing::post(fake_turn))
            .with_state(Arc::clone(&finish_reply));
        Self {
            origin: format!("http://{address}"),
            client: SafeClient::new(policy).unwrap(),
            finish_reply,
            task: tokio::spawn(async move { axum::serve(listener, router).await.unwrap() }),
        }
    }
}

/// Require the tool's actual DM content. Hold the end of the answer until the
/// client receives its first text delta over the application's WebSocket.
async fn fake_turn(
    axum::extract::State(finish_reply): axum::extract::State<Arc<Notify>>,
    axum::Json(request): axum::Json<Value>,
) -> ([(&'static str, &'static str); 1], axum::body::Body) {
    assert_eq!(request["stream"], true);
    let messages = request["messages"].as_array().unwrap();
    let last = messages.last().unwrap();
    let answer = last["role"] == "tool";
    let first = if answer {
        assert_eq!(last["tool_call_id"], "fixture-read");
        assert!(last["content"].as_str().unwrap().contains(DM_PROMPT));
        json!({"content": "I read "})
    } else {
        assert!(last["content"].to_string().contains(DM_PROMPT));
        assert!(
            request["tools"]
                .as_array()
                .unwrap()
                .iter()
                .any(|tool| { tool["function"]["name"] == "read_channel" })
        );
        json!({
            "reasoning_content": "Reading the DM.",
            "tool_calls": [{
                "index": 0, "id": "fixture-read", "type": "function",
                "function": {"name": "read_channel", "arguments": "{}"}
            }]
        })
    };
    let delta = |delta: Value| format!("data: {}\n\n", json!({"choices": [{"index": 0, "delta": delta}]}));
    let first = delta(first);
    let finish = if answer { "stop" } else { "tool_calls" };
    let done = format!(
        "data: {}\n\ndata: [DONE]\n\n",
        json!({
            "choices": [{"index": 0, "delta": {}, "finish_reason": finish}],
            "usage": {"prompt_tokens": 10, "completion_tokens": 5, "total_tokens": 15}
        })
    );
    let body = futures_util::stream::iter([Ok::<_, Infallible>(first)]).chain(futures_util::stream::once(async move {
        if answer {
            finish_reply.notified().await;
            Ok(delta(json!({"content": "your message."})) + &done)
        } else {
            Ok(done)
        }
    }));
    (
        [("content-type", "text/event-stream")],
        axum::body::Body::from_stream(body),
    )
}

impl Web {
    /// The same human signs in through a separate credential, which must
    /// never be able to issue controls to the first browser session.
    async fn another_session(&self) -> Self {
        let mut credentials = std::collections::BTreeMap::new();
        let csrf = self
            .client
            .get(format!("{}/api/v1/auth/csrf", self.origin))
            .send()
            .await
            .unwrap();
        read_cookies(&csrf, &mut credentials);
        let login = self
            .client
            .post(format!("{}/api/v1/auth/login", self.origin))
            .header("Cookie", cookie_header(&credentials))
            .header("Origin", &self.origin)
            .header("Accept", "application/json")
            .header("X-XSRF-TOKEN", xsrf(&credentials))
            .json(&json!({"email": "stream@example.test", "password": SECRET}))
            .send()
            .await
            .unwrap();
        assert!(login.status().is_success());
        read_cookies(&login, &mut credentials);
        Self {
            client: self.client.clone(),
            origin: self.origin.clone(),
            path: self.path.clone(),
            cookie: cookie_header(&credentials),
            xsrf: xsrf(&credentials),
            workspace: self.workspace,
            user: self.user.clone(),
        }
    }

    async fn connect_ws(&self, bearer: Option<&str>) -> Socket {
        let uri = format!("{}{}/stream", self.origin.replacen("http:", "ws:", 1), self.path);
        let mut request = uri.into_client_request().unwrap();
        request
            .headers_mut()
            .insert("Sec-WebSocket-Protocol", WEBSOCKET_SUBPROTOCOL.parse().unwrap());
        if let Some(bearer) = bearer {
            request
                .headers_mut()
                .insert("Authorization", format!("Bearer {bearer}").parse().unwrap());
        } else {
            request.headers_mut().insert("Origin", self.origin.parse().unwrap());
            request.headers_mut().insert("Cookie", self.cookie.parse().unwrap());
        }
        let (socket, response) = timeout(HTTP_TIMEOUT, connect_async(request)).await.unwrap().unwrap();
        assert_eq!(response.headers()["Sec-WebSocket-Protocol"], WEBSOCKET_SUBPROTOCOL);
        socket
    }

    async fn connect_sse(&self) -> Response {
        let mut url = url::Url::parse(&format!("{}{}/stream", self.origin, self.path)).unwrap();
        url.query_pairs_mut().append_pair("protocol", VERSION);
        self.client
            .get(url)
            .header("Accept", "text/event-stream")
            .header("Cookie", &self.cookie)
            .send()
            .await
            .unwrap()
    }

    async fn command(&self, id: &Id, frame: ClientFrame) -> Response {
        self.client
            .post(format!("{}{}/stream/{}/commands", self.origin, self.path, id.as_str()))
            .header("Cookie", &self.cookie)
            .header("Origin", &self.origin)
            .header("X-XSRF-TOKEN", &self.xsrf)
            .json(&frame)
            .send()
            .await
            .unwrap()
    }

    async fn replay(&self, topic: &Topic, after: Cursor, through: Cursor, limit: u8) -> Response {
        let mut url = url::Url::parse(&format!("{}{}/events", self.origin, self.path)).unwrap();
        url.query_pairs_mut()
            .append_pair("topic", &serde_json::to_string(topic).unwrap())
            .append_pair("after", &after.to_string())
            .append_pair("through", &through.to_string())
            .append_pair("limit", &limit.to_string());
        self.client
            .get(url)
            .header("Cookie", &self.cookie)
            .send()
            .await
            .unwrap()
    }
}

fn read_cookies(response: &Response, jar: &mut std::collections::BTreeMap<String, String>) {
    for cookie in response.headers().get_all("Set-Cookie") {
        let mut fields = cookie.to_str().unwrap().split(';');
        if let Some((name, value)) = fields.next().and_then(|field| field.split_once('=')) {
            jar.insert(name.into(), value.into());
        }
    }
}

fn xsrf(jar: &std::collections::BTreeMap<String, String>) -> String {
    percent_encoding::percent_decode_str(&jar["XSRF-TOKEN"])
        .decode_utf8()
        .unwrap()
        .into_owned()
}

fn cookie_header(jar: &std::collections::BTreeMap<String, String>) -> String {
    jar.iter()
        .map(|(name, value)| format!("{name}={value}"))
        .collect::<Vec<_>>()
        .join("; ")
}

fn id(value: &str) -> Id {
    value.parse().unwrap()
}

fn topic(value: &str) -> Topic {
    Topic::WorkspaceEvent {
        event_type: value.parse().unwrap(),
    }
}

fn event(kind: &str, audience: EventAudience) -> EventEnvelope {
    EventEnvelope::new(
        kind.parse().unwrap(),
        id("stream-test"),
        Actor {
            kind: ActorType::System,
            id: None,
        },
        audience,
    )
}

fn subscribe(lane: &str, topic: Topic, after: Option<Cursor>) -> ClientFrame {
    ClientFrame::Subscribe {
        subscription_id: id(lane),
        topic,
        after,
    }
}

async fn send(socket: &mut Socket, frame: ClientFrame) {
    socket
        .send(Message::Text(encode_client(&frame).unwrap().into()))
        .await
        .unwrap();
}

async fn recv(socket: &mut Socket) -> ServerFrame {
    timeout(HTTP_TIMEOUT, recv_ws(socket)).await.expect("WebSocket frame")
}

/// Read application frames until the caller's deadline, answering heartbeats.
async fn recv_ws(socket: &mut Socket) -> ServerFrame {
    loop {
        let message = socket.next().await.unwrap().unwrap();
        let frame = decode_server(message.to_text().unwrap()).unwrap();
        if let ServerFrame::Ping { nonce } = frame {
            send(socket, ClientFrame::Pong { nonce }).await;
        } else {
            return frame;
        }
    }
}

async fn recv_sse(response: &mut Response, buffer: &mut String) -> ServerFrame {
    while !buffer.contains("\n\n") {
        let fragment = timeout(HTTP_TIMEOUT, response.chunk()).await.unwrap().unwrap().unwrap();
        buffer.push_str(std::str::from_utf8(&fragment).unwrap());
    }
    let end = buffer.find("\n\n").unwrap() + 2;
    let record: String = buffer.drain(..end).collect();
    decode_sse_event(&record).unwrap()
}

fn fence(frame: ServerFrame, lane: &str) -> Cursor {
    match frame {
        ServerFrame::Subscribed {
            subscription_id,
            through: Some(through),
        } if subscription_id == id(lane) => through,
        other => panic!("expected subscribed fence: {other:?}"),
    }
}

/// A durable chat lane carries checkpoints between its message invalidations.
/// The public payload supplies the bare message ID. The gateway only projects
/// a subject when it is a canonical workspace API path.
async fn recv_message(socket: &mut Socket) -> (String, opencompany_stream::EventEnvelope) {
    loop {
        match recv_ws(socket).await {
            ServerFrame::Event {
                subscription_id, event, ..
            } => {
                assert_eq!(subscription_id, id("messages"));
                assert_eq!(event.event_type.as_str(), "message.posted");
                let message_id = event
                    .payload
                    .as_ref()
                    .and_then(|payload| payload["message_id"].as_str())
                    .expect("message.posted public payload contains message_id")
                    .to_owned();
                return (message_id, *event);
            }
            ServerFrame::Checkpoint { subscription_id, .. } => {
                assert_eq!(subscription_id, id("messages"));
            }
            frame => panic!("expected a durable chat message, got {frame:?}"),
        }
    }
}

#[tokio::test]
async fn human_dm_streams_a_worker_reply_and_persists_it_in_chat() {
    use Ephemeral::{ReasoningDelta, StreamEnd, StreamStart, TextDelta, TextEnd, TextStart};

    ScratchDatabase::run(|db| async move {
        let provider = FakeProvider::start().await;
        let app = Running::start_with_provider(&db, Some(&provider)).await;
        let web = app.setup(&db).await;
        let agent = id("realtime-dm-agent");
        db.connection
            .query("INSERT INTO users (id,name,type,status,workspace_id) VALUES ($1,'Relay','agent','idle',$2)")
            .bind(agent.as_str())
            .bind(web.workspace)
            .statement()
            .await
            .unwrap();
        let chat = |method, path: &str| {
            web.client
                .request(method, format!("{}{}{path}", web.origin, web.path))
                .header("Cookie", &web.cookie)
                .header("Origin", &web.origin)
                .header("X-XSRF-TOKEN", &web.xsrf)
                .header("Accept", "application/json")
                .timeout(HTTP_TIMEOUT)
        };
        let direct = chat(Method::PUT, &format!("/direct-messages/{}", agent.as_str()))
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap()
            .json::<Value>()
            .await
            .unwrap();
        let channel = id(direct["id"].as_str().unwrap());
        let messages = format!("/channels/{}/messages", channel.as_str());

        let mut preview = web.connect_ws(None).await;
        assert!(matches!(recv(&mut preview).await, ServerFrame::Hello { .. }));
        send(
            &mut preview,
            subscribe(
                "reply",
                Topic::ChatReplyStream {
                    channel_id: channel.clone(),
                },
                None,
            ),
        )
        .await;
        assert_eq!(
            recv(&mut preview).await,
            ServerFrame::Subscribed {
                subscription_id: id("reply"),
                through: None
            }
        );
        let mut durable = web.connect_ws(None).await;
        assert!(matches!(recv(&mut durable).await, ServerFrame::Hello { .. }));
        send(
            &mut durable,
            subscribe("messages", Topic::ChatMessageCreated { channel_id: channel }, None),
        )
        .await;
        fence(recv(&mut durable).await, "messages");

        // The signed-in human's POST is the only trigger. The native worker
        // consumes that job and uses the same Gateway as the live connections.
        let posted = chat(Method::POST, &messages)
            .json(&json!({"content": DM_PROMPT}))
            .send()
            .await
            .unwrap();
        assert_eq!(posted.status(), StatusCode::CREATED, "{}", posted.text().await.unwrap());
        let posted = posted.json::<Value>().await.unwrap();
        let trigger = posted["id"].as_str().unwrap();
        let (human_message, event) = timeout(DM_TIMEOUT, recv_message(&mut durable))
            .await
            .expect("human DM event before starting worker");
        assert_eq!(human_message, trigger);
        assert_eq!(event.actor.id.as_ref(), Some(&id(&web.user)));
        let worker = async {
            app.application
                .command("queue:work --max-jobs=1 --stop-when-empty")
                .await
                .assert_successful();
            let (status, error): (String, Option<String>) = db
                .connection
                .query("SELECT status, last_error FROM agent_runs WHERE workspace_id = $1 AND trigger_message_id = $2")
                .bind(web.workspace)
                .bind(trigger)
                .select_one_as()
                .await
                .unwrap()
                .unwrap();
            assert_eq!(status, "completed", "queued DM turn did not complete: {error:?}");
        };
        let reply_stream = async {
            let first = recv_ws(&mut preview).await;
            let ServerFrame::Ephemeral {
                subscription_id,
                stream_id,
                seq,
                update: StreamStart { run_id, agent_id },
            } = first
            else {
                panic!("expected an agent preview, got {first:?}");
            };
            assert_eq!(subscription_id, id("reply"));
            assert_eq!(seq.get(), 1);
            assert_eq!(agent_id, agent);
            let segment = id("turn-1");
            let updates = [
                ReasoningDelta {
                    segment_id: id("turn-0"),
                    delta: "Reading the DM.".into(),
                },
                TextStart {
                    segment_id: segment.clone(),
                },
                TextDelta {
                    segment_id: segment.clone(),
                    delta: "I read ".into(),
                },
                TextDelta {
                    segment_id: segment.clone(),
                    delta: "your message.".into(),
                },
                TextEnd { segment_id: segment },
                StreamEnd,
            ];
            for (index, update) in updates.into_iter().enumerate() {
                let frame = recv_ws(&mut preview).await;
                assert!(
                    matches!(&frame,
                    ServerFrame::Ephemeral { subscription_id, stream_id: stream, seq, update: actual }
                    if *subscription_id == id("reply") && *stream == stream_id
                        && seq.get() == index as u32 + 2 && *actual == update),
                    "got {frame:?}, expected {update:?}"
                );
                if matches!(update, TextDelta { ref delta, .. } if delta == "I read ") {
                    provider.finish_reply.notify_one();
                }
            }
            run_id
        };
        let ((), run_id) = timeout(DM_TIMEOUT, async { tokio::join!(worker, reply_stream) })
            .await
            .expect("DM worker and preview must complete");

        let (reply_id, event) = timeout(DM_TIMEOUT, recv_message(&mut durable))
            .await
            .expect("durable reply event");
        assert_eq!(event.run_id.as_ref(), Some(&run_id));
        assert_eq!(event.actor.id.as_ref(), Some(&agent));
        let reply = chat(Method::GET, &format!("{messages}/{reply_id}"))
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap()
            .json::<Value>()
            .await
            .unwrap();
        openapi::assert_json_body(
            "get",
            "/workspaces/{workspace}/channels/{channel}/messages/{message}",
            200,
            &reply,
        );
        assert_eq!(reply["content"], DM_ANSWER);
        assert_eq!(reply["run_id"], run_id.as_str());
        assert_eq!(reply["author"]["id"], agent.as_str());
    })
    .await;
}

#[tokio::test]
async fn websocket_fences_do_not_lose_racing_commits_and_replay_pages_through_the_fence() {
    ScratchDatabase::run(|db| async move {
        let app = Running::start(&db).await;
        let web = app.setup(&db).await;
        let log = EventLog::default();
        let scope = WorkspaceScope::new(web.workspace);
        let connection = db.connection.clone();
        let topic = topic("task.updated");
        let mut tx = connection.begin().await.unwrap();
        let seed = log
            .append(&scope, event("task.updated", EventAudience::Workspace), &mut tx)
            .await
            .unwrap();
        tx.commit().await.unwrap();

        // The write holds the position lock before fresh subscribe, so a
        // fence must exclude it even though it started before this upgrade.
        let mut racing = connection.begin().await.unwrap();
        let next = log
            .append(&scope, event("task.updated", EventAudience::Workspace), &mut racing)
            .await
            .unwrap();
        let mut ws = web.connect_ws(None).await;
        assert!(matches!(recv(&mut ws).await, ServerFrame::Hello { .. }));
        send(&mut ws, subscribe("fresh", topic.clone(), None)).await;
        assert_eq!(fence(recv(&mut ws).await, "fresh"), seed.cursor);
        racing.commit().await.unwrap();
        assert!(matches!(recv(&mut ws).await, ServerFrame::Event { cursor, .. } if cursor == next.cursor));
        assert!(matches!(recv(&mut ws).await, ServerFrame::Checkpoint { cursor, .. } if cursor == next.cursor));
        send(
            &mut ws,
            ClientFrame::Unsubscribe {
                subscription_id: id("fresh"),
            },
        )
        .await;
        assert_eq!(
            recv(&mut ws).await,
            ServerFrame::Unsubscribed {
                subscription_id: id("fresh")
            }
        );

        // A resumed subscription has a new live fence. The racing third event
        // arrives live and cannot appear in the replay through that fence.
        let zero = Cursor::new(seed.cursor.namespace(), 0);
        let mut racing = connection.begin().await.unwrap();
        let third = log
            .append(&scope, event("task.updated", EventAudience::Workspace), &mut racing)
            .await
            .unwrap();
        send(&mut ws, subscribe("resume", topic.clone(), Some(zero))).await;
        let through = fence(recv(&mut ws).await, "resume");
        assert_eq!(through, next.cursor);
        racing.commit().await.unwrap();
        assert!(matches!(recv(&mut ws).await, ServerFrame::Event { cursor, .. } if cursor == third.cursor));
        let response = web.replay(&topic, zero, through, 1).await;
        assert_eq!(response.status(), StatusCode::OK);
        let value: Value = response.json().await.unwrap();
        openapi::assert_json_body("get", "/workspaces/{workspace}/events", 200, &value);
        let page: EventPage = serde_json::from_value(value).unwrap();
        assert_eq!(page.data[0].cursor, seed.cursor);
        assert_eq!(page.meta.next_cursor.0, Some(seed.cursor));
        let page: EventPage = web.replay(&topic, seed.cursor, through, 1).await.json().await.unwrap();
        assert_eq!(page.data[0].cursor, next.cursor);
        assert!(!page.meta.has_more);
        drop(ws);

        let mut tx = connection.begin().await.unwrap();
        assert!(log.prune_through(&scope, next.cursor, &mut tx).await.unwrap());
        tx.commit().await.unwrap();
        let replay = web.replay(&topic, seed.cursor, through, 25).await;
        assert_eq!(replay.status(), StatusCode::GONE);
        let error: Value = replay.json().await.unwrap();
        assert_eq!(error["code"], "cursor_expired");
        openapi::assert_json_body("get", "/workspaces/{workspace}/events", 410, &error);
        let foreign_id = Uuid::new_v4();
        db.connection
            .query("INSERT INTO workspaces (id,name,slug) VALUES ($1,'Other','other')")
            .bind(foreign_id)
            .statement()
            .await
            .unwrap();
        let other_namespace: Uuid = db
            .connection
            .query("SELECT namespace FROM workspace_event_logs WHERE workspace_id = $1")
            .bind(foreign_id)
            .scalar()
            .await
            .unwrap()
            .unwrap();
        let foreign = Cursor::new(*other_namespace.as_bytes(), 0);
        let replay = web.replay(&topic, foreign, through, 25).await;
        assert_eq!(replay.status(), StatusCode::UNPROCESSABLE_ENTITY);
        assert_eq!(replay.json::<Value>().await.unwrap()["code"], "invalid_cursor");

        let mut tx = connection.begin().await.unwrap();
        let new_fence = log.rotate_generation(&scope, &mut tx).await.unwrap();
        tx.commit().await.unwrap();
        assert_ne!(new_fence.namespace(), through.namespace());
        let retired = web.replay(&topic, next.cursor, through, 25).await;
        assert_eq!(retired.status(), StatusCode::GONE);
        let fresh: EventPage = web
            .replay(
                &topic,
                Cursor::new(new_fence.namespace(), next.cursor.position()),
                new_fence,
                25,
            )
            .await
            .json()
            .await
            .unwrap();
        assert_eq!(fresh.data[0].event.id, id(&third.id.to_string()));

        // Filtering an entire raw scan still yields an advancing next cursor.
        let mut tx = connection.begin().await.unwrap();
        for _ in 0..65 {
            log.append(&scope, event("task.updated", EventAudience::Internal), &mut tx)
                .await
                .unwrap();
        }
        let visible = log
            .append(&scope, event("task.updated", EventAudience::Workspace), &mut tx)
            .await
            .unwrap();
        tx.commit().await.unwrap();
        let empty: EventPage = web
            .replay(&topic, new_fence, visible.cursor, 25)
            .await
            .json()
            .await
            .unwrap();
        assert!(empty.data.is_empty());
        let next = empty.meta.next_cursor.0.unwrap();
        assert!(new_fence < next && next < visible.cursor);
        let last: EventPage = web.replay(&topic, next, visible.cursor, 25).await.json().await.unwrap();
        assert_eq!(last.data.len(), 1);
        assert_eq!(last.data[0].event.id, id(&visible.id.to_string()));
    })
    .await;
}

#[tokio::test]
async fn sse_controls_and_volatile_frames_and_per_recipient_filtering() {
    ScratchDatabase::run(|db| async move {
        let app = Running::start(&db).await;
        let web = app.setup(&db).await;
        let mut response = web.connect_sse().await;
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(response.headers()["x-accel-buffering"], "no");
        let mut buffer = String::new();
        let ServerFrame::Hello { connection_id, .. } = recv_sse(&mut response, &mut buffer).await
            else { panic!("missing SSE hello"); };
        let another = web.another_session().await;
        let concealed = another.command(
            &connection_id, subscribe("foreign-session", Topic::WorkspacePresence, None),
        ).await;
        assert_eq!(concealed.status(), StatusCode::NOT_FOUND);
        let missing_csrf = web.client.post(format!("{}{}/stream/{}/commands", web.origin, web.path, connection_id.as_str()))
            .header("Cookie", &web.cookie)
            .header("Origin", &web.origin)
            .json(&subscribe("missing-csrf", Topic::WorkspacePresence, None))
            .send().await.unwrap();
        assert_eq!(missing_csrf.status().as_u16(), 419);

        let notification = Topic::NotificationCreated;
        let command = web.command(&connection_id, subscribe("notifications", notification.clone(), None)).await;
        assert_eq!(command.status(), StatusCode::ACCEPTED);
        let before = fence(recv_sse(&mut response, &mut buffer).await, "notifications");

        let log = EventLog::default();
        let connection = db.connection.clone();
        let scope = WorkspaceScope::new(web.workspace);
        let mut tx = connection.begin().await.unwrap();
        let mut hidden = event("notification.created", EventAudience::Recipient { user_id: id("other-user") });
        hidden.route = Some(EventRoute::Notification);
        let hidden = log.append(&scope, hidden, &mut tx).await.unwrap();
        let mut own = event("notification.created", EventAudience::Recipient { user_id: id(&web.user) });
        own.route = Some(EventRoute::Notification);
        own.public_payload = Some(json!({"notification": {"id": "safe"}}));
        own.payload = Some(json!({"private": "fixture secret"}));
        own.idempotency_key = Some("private-key".into());
        let own = log.append(&scope, own, &mut tx).await.unwrap();
        tx.commit().await.unwrap();
        let first = recv_sse(&mut response, &mut buffer).await;
        assert!(matches!(first, ServerFrame::Event { cursor, event, .. }
            if cursor == own.cursor && event.idempotency_key.is_none() && event.payload.as_ref().is_some_and(|payload| payload["notification"]["id"] == "safe")));
        assert!(matches!(recv_sse(&mut response, &mut buffer).await, ServerFrame::Checkpoint { cursor, .. } if cursor == own.cursor));
        let page: EventPage = web.replay(&notification, before, own.cursor, 25).await.json().await.unwrap();
        assert_eq!(page.data.len(), 1);
        assert_ne!(page.data[0].cursor, hidden.cursor);

        let command = web.command(&connection_id, subscribe("presence", Topic::WorkspacePresence, None)).await;
        assert_eq!(command.status(), StatusCode::ACCEPTED);
        assert!(matches!(recv_sse(&mut response, &mut buffer).await, ServerFrame::Subscribed { through: None, .. }));
        let ServerFrame::Ephemeral { stream_id, seq, update: Ephemeral::PresenceSnapshot { members, complete: true }, .. } =
            recv_sse(&mut response, &mut buffer).await else { panic!("missing presence snapshot"); };
        assert!(members.is_empty());
        assert_eq!(seq.get(), 1);
        let pulse = |presence: &str| web.client
            .put(format!("{}{}/people/me/presence", web.origin, web.path))
            .header("Cookie", &web.cookie)
            .header("Origin", &web.origin)
            .header("X-XSRF-TOKEN", &web.xsrf)
            .json(&json!({"presence": presence}))
            .send();
        let member = PresenceMember { user_id: id(&web.user), name: "Stream tester".into(), presence: id("online") };
        assert_eq!(pulse("online").await.unwrap().status(), StatusCode::NO_CONTENT);
        assert!(matches!(recv_sse(&mut response, &mut buffer).await,
            ServerFrame::Ephemeral { stream_id: stream, seq, update: Ephemeral::PresenceUpsert { member: received }, .. }
            if stream == stream_id && seq.get() == 2 && member == received));
        assert_eq!(pulse("online").await.unwrap().status(), StatusCode::NO_CONTENT);
        assert_eq!(pulse("offline").await.unwrap().status(), StatusCode::NO_CONTENT);
        assert!(matches!(recv_sse(&mut response, &mut buffer).await,
            ServerFrame::Ephemeral { stream_id: stream, seq, update: Ephemeral::PresenceRemove { user_id }, .. }
            if stream == stream_id && seq.get() == 3 && user_id == id(&web.user)));

        let channel = id("private-stream-channel");
        db.connection.query("INSERT INTO public.channels (id, name, type, workspace_id) VALUES ($1,'Private','private',$2)")
            .bind(channel.as_str()).bind(scope.id()).statement().await.unwrap();
        let unavailable = web.command(&connection_id, subscribe(
            "private-denied", Topic::ChatTyping { channel_id: channel.clone() }, None,
        )).await;
        assert_eq!(unavailable.status(), StatusCode::ACCEPTED);
        assert!(matches!(recv_sse(&mut response, &mut buffer).await, ServerFrame::Error {
            subscription_id: Some(lane), code: ErrorCode::Forbidden, ..
        } if lane == id("private-denied")));

        db.connection.query("INSERT INTO public.channel_members (id, channel_id, user_id, role) VALUES ($1,$2,$3,'member')")
            .bind(Uuid::new_v4()).bind(channel.as_str()).bind(&web.user).statement().await.unwrap();
        // A personal credential's workspace read scope still intersects
        // with current private-channel membership in the shared engine.
        {
            use sha2::{Digest, Sha256};

            let token = format!("oc_pat_{}", laravel_core::str::try_random(48).unwrap());
            let hash = hex::encode(Sha256::digest(token.as_bytes()));
            db.connection.query("INSERT INTO identity_tokens (id,workspace_id,user_id,kind,name,secret_hash,scopes,expires_at)
                VALUES ($1,$2,$3,'personal','stream fixture',$4,to_jsonb(ARRAY['workspace.read']::text[]),now() + interval '1 minute')")
                .bind(Uuid::new_v4()).bind(scope.id()).bind(&web.user).bind(hash)
                .statement().await.unwrap();
            let mut native = web.connect_ws(Some(&token)).await;
            assert!(matches!(recv(&mut native).await, ServerFrame::Hello { .. }));
            send(&mut native, subscribe("native-channel", Topic::ChatTyping { channel_id: channel.clone() }, None)).await;
            assert!(matches!(recv(&mut native).await, ServerFrame::Subscribed { through: None, .. }));
        }

        let typing_topic = Topic::ChatTyping { channel_id: channel.clone() };
        let request = web.command(&connection_id, subscribe("typing", typing_topic.clone(), None)).await;
        assert_eq!(request.status(), StatusCode::ACCEPTED);
        assert!(matches!(recv_sse(&mut response, &mut buffer).await, ServerFrame::Subscribed { through: None, .. }));
        let typing_audience = EventAudience::Channel { channel_id: channel };
        for (index, is_typing) in [true, false].into_iter().enumerate() {
            app.gateway.publish(
                &scope, typing_topic.clone(), id(&web.user), typing_audience.clone(),
                Ephemeral::Typing { user_id: id(&web.user), user_name: "Stream tester".into(), is_typing },
            ).unwrap();
            assert!(matches!(recv_sse(&mut response, &mut buffer).await,
                ServerFrame::Ephemeral { subscription_id, seq, update: Ephemeral::Typing { is_typing: value, .. }, .. }
                if subscription_id == id("typing") && seq.get() == index as u32 + 1 && value == is_typing));
        }

        let EventAudience::Channel { channel_id } = &typing_audience else { panic!("channel audience"); };
        let task = Uuid::new_v4();
        let run = Uuid::new_v4();
        db.connection.query("INSERT INTO tasks (id,title,description,requester_id,channel_id,workspace_id) VALUES ($1,'Run task','Fixture',$2,$3,$4)")
            .bind(task).bind(&web.user).bind(channel_id.as_str()).bind(scope.id()).statement().await.unwrap();
        db.connection.query("INSERT INTO agent_runs (id,workspace_id,task_id,channel_id,kind) VALUES ($1,$2,$3,$4,'chat')")
            .bind(run).bind(scope.id()).bind(task).bind(channel_id.as_str()).statement().await.unwrap();
        let reply_topic = Topic::ChatReplyStream { channel_id: channel_id.clone() };
        let accepted = web.command(&connection_id, subscribe("reply", reply_topic.clone(), None)).await;
        assert_eq!(accepted.status(), StatusCode::ACCEPTED);
        assert!(matches!(recv_sse(&mut response, &mut buffer).await, ServerFrame::Subscribed { through: None, .. }));
        let summary = Ephemeral::ReasoningDelta { segment_id: id("summary"), delta: "Checking the context.".into() };
        for (index, update) in [
            Ephemeral::StreamStart { run_id: id(&run.to_string()), agent_id: id("preview-agent") },
            summary,
            Ephemeral::TextStart { segment_id: id("answer") },
            Ephemeral::TextDelta { segment_id: id("answer"), delta: "Ready.".into() },
            Ephemeral::TextEnd { segment_id: id("answer") },
            Ephemeral::StreamEnd,
        ].into_iter().enumerate() {
            app.gateway.publish(
                &scope, reply_topic.clone(), id("attempt"), typing_audience.clone(), update.clone(),
            ).unwrap();
            assert!(matches!(recv_sse(&mut response, &mut buffer).await,
                ServerFrame::Ephemeral { subscription_id, seq, update: received, .. }
                if subscription_id == id("reply") && seq.get() == index as u32 + 1 && received == update));
        }

        // A previously authorized exact lane can receive the deletion
        // after its task row disappears, using the retained channel audience.
        let task_topic = Topic::TaskUpdated { task_id: Some(id(&task.to_string())) };
        let accepted = web.command(&connection_id, subscribe("task", task_topic, None)).await;
        assert_eq!(accepted.status(), StatusCode::ACCEPTED);
        fence(recv_sse(&mut response, &mut buffer).await, "task");
        let mut tx = connection.begin().await.unwrap();
        tx.query("DELETE FROM tasks WHERE id = $1 AND workspace_id = $2")
            .bind(task).bind(scope.id()).statement().await.unwrap();
        let mut removed = event("task.deleted", typing_audience);
        removed.route = Some(EventRoute::Task { task_id: id(&task.to_string()) });
        let removed = log.append(&scope, removed, &mut tx).await.unwrap();
        tx.commit().await.unwrap();
        // Lanes can advance in either order. The exact lane must receive
        // its event before its own checkpoint.
        let mut advanced = 0;
        loop {
            let frame = recv_sse(&mut response, &mut buffer).await;
            if matches!(frame, ServerFrame::Event { ref subscription_id, cursor, .. }
                if subscription_id == &id("task") && cursor == removed.cursor)
            {
                break;
            }
            assert!(matches!(frame, ServerFrame::Checkpoint { ref subscription_id, .. } if subscription_id != &id("task")));
            advanced += 1;
        }
        while advanced < 2 {
            assert!(matches!(recv_sse(&mut response, &mut buffer).await,
                ServerFrame::Checkpoint { cursor, .. } if cursor == removed.cursor));
            advanced += 1;
        }

        let unknown = web.command(&id("unknown-connection"), subscribe("missing", notification, None)).await;
        assert_eq!(unknown.status(), StatusCode::NOT_FOUND);
        let duplicate = web.command(&connection_id, subscribe("presence", Topic::WorkspacePresence, None)).await;
        assert_eq!(duplicate.status(), StatusCode::ACCEPTED);
        assert!(matches!(recv_sse(&mut response, &mut buffer).await,
            ServerFrame::Error { code: ErrorCode::DuplicateSubscription, .. }));
        // A committed event wakes the gateway after session revocation.
        // The stream closes before a queued projection can be dispatched.
        db.connection.query("DELETE FROM web_sessions WHERE user_id = $1")
            .bind(&web.user).statement().await.unwrap();
        let mut tx = connection.begin().await.unwrap();
        let mut private = event("notification.created", EventAudience::Recipient { user_id: id(&web.user) });
        private.route = Some(EventRoute::Notification);
        log.append(&scope, private, &mut tx).await.unwrap();
        tx.commit().await.unwrap();
        assert!(matches!(recv_sse(&mut response, &mut buffer).await, ServerFrame::Error {
            code: ErrorCode::Unauthorized, ..
        }));
    }).await;
}

#[tokio::test]
async fn websocket_subscription_cap_keeps_existing_lanes_active() {
    ScratchDatabase::run(|db| async move {
        let app = Running::start(&db).await;
        let web = app.setup(&db).await;
        let mut ws = web.connect_ws(None).await;
        assert!(matches!(recv(&mut ws).await, ServerFrame::Hello { .. }));
        let topic = topic("limits.test");

        // Let the token bucket refill so the subscription cap is exercised
        // independently of the per-second command limit.
        let mut initial_fence = None;
        for index in 0..128 {
            let lane = format!("lane-{index}");
            send(&mut ws, subscribe(&lane, topic.clone(), None)).await;
            let position = fence(recv(&mut ws).await, &lane);
            assert_eq!(position, *initial_fence.get_or_insert(position));
            tokio::time::sleep(Duration::from_millis(55)).await;
        }
        send(&mut ws, subscribe("above-cap", topic, None)).await;
        assert!(matches!(recv(&mut ws).await, ServerFrame::Error {
            subscription_id: Some(lane), code: ErrorCode::SubscriptionLimit, ..
        } if lane == id("above-cap")));
        send(
            &mut ws,
            ClientFrame::Unsubscribe {
                subscription_id: id("lane-0"),
            },
        )
        .await;
        assert_eq!(
            recv(&mut ws).await,
            ServerFrame::Unsubscribed {
                subscription_id: id("lane-0")
            }
        );
    })
    .await;
}

/// Optional cross-language smoke test for the actual SPA transport and parser.
/// The Rust fixture does its own setup and uses the same mounted stream route
/// as the browser. The Node subprocess needs the web workspace dependencies.
#[tokio::test]
#[ignore = "requires the SPA's npm dependencies"]
async fn spa_adapter_applies_a_committed_event_from_avok() {
    use std::{path::Path, process::Stdio};
    use tokio::{
        io::{AsyncBufReadExt, BufReader},
        process::Command,
    };

    ScratchDatabase::run(|db| async move {
        let app = Running::start(&db).await;
        let web = app.setup(&db).await;
        let crate_path = Path::new(env!("CARGO_MANIFEST_DIR"));
        let web_path = crate_path.join("../../clients/web");
        let fixture = crate_path.join("tests/fixtures/spa_stream_smoke.ts");
        let mut adapter = Command::new("node")
            .current_dir(&web_path)
            .arg(crate_path.join("../../node_modules/vite-node/vite-node.mjs"))
            .args(["--config", "vite.config.ts"])
            .arg(fixture)
            .env("AVOK_STREAM_TEST_ORIGIN", &web.origin)
            .env("AVOK_STREAM_TEST_COOKIE", &web.cookie)
            .env("AVOK_STREAM_TEST_WORKSPACE", web.workspace.to_string())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .expect("start the installed SPA adapter smoke client");
        let mut output = BufReader::new(adapter.stdout.take().unwrap()).lines();
        timeout(Duration::from_secs(30), async {
            while let Some(line) = output.next_line().await.unwrap() {
                if line == "AVOK_STREAM_SUBSCRIBED" {
                    return;
                }
            }
            panic!("SPA client exited before its subscription fence");
        })
        .await
        .expect("wait for the live SPA subscription fence");

        let connection = db.connection.clone();
        let mut tx = connection.begin().await.unwrap();
        let scope = WorkspaceScope::new(web.workspace);
        let mut notification = event(
            "notification.created",
            EventAudience::Recipient { user_id: id(&web.user) },
        );
        notification.route = Some(EventRoute::Notification);
        notification.public_payload = Some(json!({
            "notification": {"id": "avok-live-stream-fixture", "workspace_id": web.workspace}
        }));
        EventLog::default().append(&scope, notification, &mut tx).await.unwrap();
        tx.commit().await.unwrap();

        let status = timeout(HTTP_TIMEOUT, adapter.wait()).await.unwrap().unwrap();
        assert!(status.success(), "SPA adapter did not apply the committed notification");
    })
    .await;
}
