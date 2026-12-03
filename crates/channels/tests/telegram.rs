//! Conformance inputs and expectations are recorded by PHP's actual wire pieces.

#![cfg(feature = "telegram")]

use std::time::Duration;

use http::{HeaderMap, HeaderValue, Method};
use opencompany_channels::{
    Adapter, Block, Button, ButtonAction, Card, CardKind, Content, ConversationKind, Destination,
    Error, EventKind, FileRef, MessageRef, Outbound, RichText, SendOptions, Span, StreamPhase,
    Upload, Webhook,
    telegram::{
        Config, SECRET_HEADER, Telegram, legacy_card_html, legacy_markdown_html, mini_app,
        render_html, render_markdown_v2,
    },
};
use serde_json::{Value, json};

const SECRET: &str = "fixture-secret";

fn adapter() -> Telegram {
    Telegram::new(Config::hosted("123:fixture-token".into(), SECRET.into()).unwrap()).unwrap()
}

fn fixture(name: &str) -> Value {
    // Read from the checkout so an isolated Cargo workspace may symlink the crate.
    let crate_dir = std::fs::canonicalize(env!("CARGO_MANIFEST_DIR")).unwrap();
    let path = crate_dir.join(format!("../../../tests/conformance/telegram/{name}.json"));
    serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap()
}

async fn receive(
    adapter: &dyn Adapter,
    headers: &HeaderMap,
    body: &[u8],
) -> Result<opencompany_channels::Inbound, Error> {
    adapter
        .verify_and_parse(Webhook {
            method: &Method::POST,
            headers,
            body,
            received_at: 1780000000,
        })
        .await
}

#[tokio::test]
async fn validates_secret_before_accepting_the_original_update() {
    // Missing, mismatched and repeated header values must fail even for valid JSON.
    let adapter = adapter();
    let mut headers = HeaderMap::new();
    let bytes = br#"{"update_id":42,"future_update":{"x":1}}"#;
    assert!(matches!(
        receive(&adapter, &headers, bytes).await,
        Err(Error::Unauthorized)
    ));
    headers.insert(SECRET_HEADER, HeaderValue::from_static("wrong"));
    assert!(matches!(
        receive(&adapter, &headers, b"?").await,
        Err(Error::Unauthorized)
    ));
    headers.insert(SECRET_HEADER, HeaderValue::from_static(SECRET));
    assert!(matches!(
        receive(&adapter, &headers, b"?").await,
        Err(Error::Invalid(_))
    ));
    assert_eq!(
        receive(&adapter, &headers, bytes).await.unwrap().events[0].idempotency_key,
        "42"
    );
    headers.append(SECRET_HEADER, HeaderValue::from_static(SECRET));
    assert!(matches!(
        receive(&adapter, &headers, bytes).await,
        Err(Error::Unauthorized)
    ));
}

#[tokio::test]
async fn reproduces_php_webhook_projections() {
    // The same provider retry always yields the same connection-local receipt key.
    let adapter = adapter();
    let mut headers = HeaderMap::new();
    headers.insert(SECRET_HEADER, HeaderValue::from_static(SECRET));
    let fixture = fixture("inbound");
    let cases = fixture.as_array().unwrap();
    assert!(cases.len() >= 18);
    for case in cases {
        let wire = serde_json::to_vec(&case["update"]).unwrap();
        let event = receive(&adapter, &headers, &wire)
            .await
            .unwrap()
            .events
            .remove(0);
        let redelivery = receive(&adapter, &headers, &wire)
            .await
            .unwrap()
            .events
            .remove(0);
        assert_eq!(event, redelivery);
        let expected = &case["php"];
        assert_eq!(
            event.idempotency_key,
            case["update"]["update_id"].to_string()
        );
        assert_eq!(event.provider_kind, expected["update_kind"]);
        let message = match &event.kind {
            EventKind::Message { message }
            | EventKind::Edit { message }
            | EventKind::File { message } => {
                assert_eq!(expected["is_command"], false);
                Some(message)
            }
            EventKind::Command {
                name,
                addressed_to,
                argument,
                message,
            } => {
                assert_eq!(expected["is_command"], true);
                assert_eq!(
                    (name.as_str(), addressed_to.as_deref(), argument.as_str()),
                    ("/topic", Some("ExampleBot"), "agent Iris")
                );
                Some(message)
            }
            _ => None,
        };
        if let Some(message) = message {
            assert_eq!(message.text, expected["text"]);
            let files = message.files.iter().map(|file| json!({
                "kind": file.kind, "file_id": file.file_id, "file_unique_id": file.file_unique_id,
                "file_name": file.file_name, "mime_type": file.mime_type,
            })).collect::<Vec<_>>();
            assert_eq!(json!(files), expected["media"]);
            let destination = event.destination.unwrap();
            assert_eq!(destination.thread.as_deref(), Some("4"));
            assert_eq!(destination.channel, "-1006123000042");
            assert_eq!(event.actor.unwrap().id, "3750000001");
        } else {
            // Validate semantics where PHP's receipt classifier only records the update kind.
            let projected = serde_json::to_value(&event.kind).unwrap();
            match event.provider_kind.as_str() {
                "message" => assert_eq!(
                    projected,
                    json!({"type":"thread_change","action":"created","title":"Planning"})
                ),
                "callback_query" => {
                    assert_eq!(projected["type"], "button");
                    assert_eq!(projected["interaction_id"], event.payload["id"]);
                    assert_eq!(
                        projected["inline_message_id"],
                        event.payload["inline_message_id"]
                    );
                }
                "message_reaction" => assert_eq!(projected["added"], json!(["👍"])),
                "message_reaction_count" => {
                    assert_eq!(projected["counts"], json!([{"reaction":"👍", "count":4}]))
                }
                "my_chat_member" => assert_eq!(projected["own_bot"], true),
                "chat_member" => assert_eq!(projected["new_status"], "left"),
                "deleted_business_messages" => {
                    assert_eq!(projected["message_ids"], json!(["31", "32"]))
                }
                _ => assert_eq!(projected["type"], "provider"),
            }
        }
    }
}

fn line(spans: Vec<Span>) -> Block {
    Block::Paragraph(spans)
}
fn text(value: &str) -> Span {
    Span::Text(value.into())
}

/// PHP populates nested Bot API parameters using serialized JSON strings. Compare
/// decoded structures so object ordering does not affect the wire assertions.
fn nested_json(mut call: Value) -> Value {
    for name in ["reply_parameters", "reply_markup", "link_preview_options"] {
        if let Some(value) = call["payload"][name].as_str() {
            call["payload"][name] = serde_json::from_str(value).unwrap();
        }
    }
    call
}

#[test]
fn reproduces_php_renderers_and_bot_api_calls() {
    let fixture = fixture("outbound");
    let calls = fixture["calls"].as_array().unwrap();
    assert_eq!(
        legacy_card_html(fixture["legacy_card"].as_str().unwrap()),
        calls[0]["payload"]["text"]
    );
    assert_eq!(
        legacy_markdown_html(fixture["markdown"].as_str().unwrap()),
        calls[2]["payload"]["text"]
    );
    let adapter = adapter();
    let to = Destination {
        channel: "-1006123000042".into(),
        thread: Some("4".into()),
        kind: ConversationKind::Group,
    };
    let dm = Destination {
        channel: "3750000001".into(),
        thread: Some("4".into()),
        kind: ConversationKind::Direct,
    };
    let root = Destination {
        thread: None,
        ..to.clone()
    };
    let message = MessageRef {
        destination: to.clone(),
        id: "31".into(),
    };
    let record = Content::Card(Card {
        kind: CardKind::Record,
        title: "Table row draft".into(),
        fields: vec![
            ("Table".into(), "Research & <Ops>".into()),
            ("Owner".into(), "O'Reilly".into()),
        ],
        body: RichText(vec![
            Block::Bullet(vec![text("Review the draft")]),
            line(vec![text("Confirm before OpenCompany creates this row.")]),
        ]),
        buttons: vec![],
        fallback_url: None,
    });
    let approval = Content::Card(Card {
        kind: CardKind::Approval {
            source: "Iris & Forge".into(),
            reason: "Share the approved incident summary.".into(),
            expires_in: Some("30 minutes".into()),
        },
        title: "Send <status> update".into(),
        fields: [
            ("Workspace", "R&D"),
            ("Type", "Access"),
            ("Tool", "send_status"),
            ("Arguments", "api_key=[redacted], channel=ops"),
            ("Risk", "high"),
        ]
        .into_iter()
        .map(|(key, value)| (key.into(), value.into()))
        .collect(),
        body: RichText::default(),
        buttons: vec![vec![
            Button {
                label: "Approve once".into(),
                action: ButtonAction::Callback("approve:fixture".into()),
            },
            Button {
                label: "Reject".into(),
                action: ButtonAction::Callback("reject:fixture".into()),
            },
        ]],
        fallback_url: None,
    });
    let reply = Content::Text(RichText(vec![
        Block::Heading(vec![text("Results")]),
        line(vec![]),
        line(vec![Span::Bold("Check".into()), text(" & <raw>")]),
        Block::Bullet(vec![text("a "), Span::Code("code<>".into()), text(" line")]),
        Block::Quote(vec![text("quoted")]),
        line(vec![]),
        line(vec![Span::Link {
            label: "View".into(),
            url: "https://example.test/?a=1&b=2".into(),
        }]),
    ]));
    let draft = RichText(vec![Block::Heading(vec![text("Working")])]);
    let operations = [
        Outbound::Send {
            to: &to,
            content: &record,
            options: SendOptions {
                reply_to: Some("31"),
                silent: true,
                ..SendOptions::default()
            },
        },
        Outbound::Send {
            to: &root,
            content: &approval,
            options: SendOptions::default(),
        },
        Outbound::Edit {
            message: &message,
            content: &reply,
        },
        Outbound::Delete { message: &message },
        Outbound::Typing { to: &to },
        Outbound::Stream {
            to: &dm,
            id: "17",
            phase: StreamPhase::Draft,
            text: &draft,
        },
        Outbound::Acknowledge {
            interaction_id: "callback-1",
            text: None,
        },
    ];
    assert_eq!(operations.len(), calls.len());
    for (operation, expected) in operations.iter().zip(calls) {
        let actual = serde_json::to_value(adapter.prepare(operation).unwrap()).unwrap();
        assert_eq!(nested_json(actual), nested_json(expected.clone()));
    }
}

#[test]
fn mini_app_signature_tampering_and_time_windows() {
    let fixture = fixture("mini-app");
    let input = fixture["input"].as_str().unwrap();
    let token = fixture["token"].as_str().unwrap();
    let now = fixture["now"].as_i64().unwrap();
    let max_age = Duration::from_secs(86_400);
    assert_eq!(
        mini_app::verify_hmac(input, token, now, max_age).unwrap(),
        fixture["verified"]
    );
    assert_eq!(
        mini_app::verify_hmac(input, token, now + 86_401, max_age),
        Err(Error::Unauthorized)
    );
    assert_eq!(
        mini_app::verify_hmac(input, token, now - 31, max_age),
        Err(Error::Unauthorized)
    );
    assert_eq!(
        mini_app::verify_hmac(&input.replace("Iris", "Eve"), token, now, max_age),
        Err(Error::Unauthorized)
    );
    assert!(matches!(
        mini_app::verify_hmac(&format!("{input}&auth_date={now}"), token, now, max_age),
        Err(Error::Invalid(_))
    ));
}

#[test]
fn telegram_escaping_and_callback_limits() {
    // MarkdownV2 escapes punctuation in text, but code and links use separate contexts.
    let rich = RichText(vec![line(vec![
        text("a.b! [x] "),
        Span::Code("a`\\*".into()),
        text(" "),
        Span::Link {
            label: "x_y".into(),
            url: "https://example.test/a)b".into(),
        },
    ])]);
    assert_eq!(
        render_markdown_v2(&rich),
        r"a\.b\! \[x\] `a\`\\*` [x\_y](https://example.test/a\)b)"
    );
    assert_eq!(
        render_html(&RichText::text("<b>& \" '")),
        "&lt;b&gt;&amp; &quot; &#039;"
    );
    assert_eq!(
        render_html(&RichText(vec![line(vec![Span::Link {
            label: "<x>".into(),
            url: "javascript:alert(1)".into()
        }])])),
        "&lt;x&gt;"
    );
    let to = Destination {
        channel: "3750000001".into(),
        thread: None,
        kind: ConversationKind::Direct,
    };
    let content = Content::Card(Card {
        kind: CardKind::Task,
        title: "Pending".into(),
        fields: vec![],
        body: RichText::default(),
        buttons: vec![vec![Button {
            label: "Choose".into(),
            action: ButtonAction::Callback("🎉".repeat(17)),
        }]],
        fallback_url: None,
    });
    assert!(matches!(
        adapter().prepare(&Outbound::Send {
            to: &to,
            content: &content,
            options: SendOptions::default()
        }),
        Err(Error::Invalid(_))
    ));
}

#[tokio::test]
async fn optional_live_telegram_identity() {
    // Read-only, opt-in and safe to run against any deliberately supplied test bot.
    let Ok(token) = std::env::var("OPENCOMPANY_TELEGRAM_TEST_BOT_TOKEN") else {
        return;
    };
    let adapter = Telegram::new(Config::hosted(token, SECRET.into()).unwrap()).unwrap();
    assert!(adapter.identity().await.unwrap().is_bot);
}

#[tokio::test]
async fn routes_direct_message_topics_and_validates_upload_limits() {
    // The same thread number on a regular forum and a channel direct-message
    // topic belongs in different Bot API fields. Reject oversize bytes before I/O.
    let mut config = Config::hosted("123:fixture-token".into(), SECRET.into()).unwrap();
    config.file_limits.upload = Some(2);
    let adapter = Telegram::new(config).unwrap();
    let to = Destination {
        channel: "-1006123000042".into(),
        thread: Some("direct:1".into()),
        kind: ConversationKind::Group,
    };
    let file = FileRef {
        kind: "document".into(),
        file_id: "fixture-document".into(),
        file_unique_id: None,
        file_name: None,
        mime_type: None,
        size: None,
    };
    let caption = RichText::text("Safety & security");
    let operation = Outbound::Upload {
        to: &to,
        file: Upload::Existing(&file),
        caption: Some(&caption),
        options: SendOptions::default(),
    };
    let call = adapter.prepare(&operation).unwrap();
    assert_eq!(call.method, "sendDocument");
    assert_eq!(
        call.payload,
        json!({
            "chat_id": "-1006123000042",
            "direct_messages_topic_id": 1,
            "document": "fixture-document",
            "caption": "Safety &amp; security",
            "parse_mode": "HTML",
        })
    );
    assert_eq!(
        adapter
            .deliver(Outbound::Upload {
                to: &to,
                file: Upload::Bytes {
                    name: "notes.txt",
                    data: b"xyz"
                },
                caption: None,
                options: SendOptions::default()
            })
            .await,
        Err(Error::Invalid("Telegram upload limit"))
    );
}

/// Serve a single Bot API response over loopback and capture the JSON request.
fn serve_once(
    status: &'static str,
    response: Value,
) -> (reqwest::Url, std::thread::JoinHandle<(String, Value)>) {
    use std::{
        io::{BufRead, BufReader, Read, Write},
        net::TcpListener,
        thread,
    };
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let url = reqwest::Url::parse(&format!("http://{}", listener.local_addr().unwrap())).unwrap();
    let worker = thread::spawn(move || {
        let until = std::time::Instant::now() + Duration::from_secs(5);
        let mut stream = loop {
            match listener.accept() {
                Ok((stream, _)) => break stream,
                Err(error)
                    if error.kind() == std::io::ErrorKind::WouldBlock
                        && std::time::Instant::now() < until =>
                {
                    thread::sleep(Duration::from_millis(5))
                }
                Err(error) => panic!("test server failed to accept connection: {error}"),
            }
        };
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let mut reader = BufReader::new(&stream);
        let mut request_line = String::new();
        reader.read_line(&mut request_line).unwrap();
        let mut length = 0;
        loop {
            let mut line = String::new();
            if reader.read_line(&mut line).unwrap() == 0 || line == "\r\n" {
                break;
            }
            if let Some(value) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                length = value.trim().parse().unwrap();
            }
        }
        let mut request = vec![0; length];
        reader.read_exact(&mut request).unwrap();
        let body = response.to_string();
        write!(stream, "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
        (request_line, serde_json::from_slice(&request).unwrap())
    });
    (url, worker)
}

#[tokio::test]
async fn exposes_php_rate_limit_delay_without_retrying() {
    // Test the actual HTTP client and response classification on the same
    // acknowledgement PHP records. The fake server accepts exactly one request.
    let fixture = fixture("outbound");
    let retry = fixture["retry_after"].as_u64().unwrap();
    let (api_base, worker) = serve_once(
        "429 Too Many Requests",
        json!({
            "ok": false, "error_code": 429, "description": "Too Many Requests",
            "parameters": { "retry_after": retry },
        }),
    );
    let mut config = Config::hosted("123:fixture-token".into(), SECRET.into()).unwrap();
    config.api_base = api_base;
    let adapter = Telegram::new(config).unwrap();
    assert_eq!(
        adapter
            .deliver(Outbound::Acknowledge {
                interaction_id: "callback-1",
                text: None
            })
            .await,
        Err(Error::RateLimited {
            retry_after: Some(Duration::from_secs(retry))
        }),
    );
    let (request, payload) = worker.join().unwrap();
    assert_eq!(
        request,
        "POST /bot123:fixture-token/answerCallbackQuery HTTP/1.1\r\n"
    );
    assert_eq!(payload, fixture["calls"][6]["payload"]);
}
