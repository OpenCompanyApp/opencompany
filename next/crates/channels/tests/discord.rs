//! Conformance inputs and expectations are recorded by PHP's actual wire pieces:
//! Chatogrator's Discord adapter verifying signatures, acknowledging
//! interactions, normalizing messages and calling the REST API.

#![cfg(feature = "discord")]

use std::{
    io::{BufRead, BufReader, Read, Write},
    net::TcpListener,
    thread,
    time::Duration,
};

use http::{HeaderMap, HeaderName, HeaderValue, Method};
use opencompany_channels::{
    Adapter, Block, Button, ButtonAction, Card, CardKind, Content, ConversationKind, Delivered,
    Destination, Error, Event, EventKind, FileRef, MessageRef, Outbound, RichText, SendOptions,
    Span, Upload, Webhook,
    discord::{
        Config, Discord, DiscordCall, GATEWAY_SECRET_HEADER, GATEWAY_SOURCE, GATEWAY_SOURCE_HEADER,
        RateLimit, RateLimitScope, SIGNATURE_HEADER, TIMESTAMP_HEADER, components, embeds,
        escape_markdown, plain_text, render_markdown, verify_signature,
    },
};
use serde_json::{Value, json};

const TOKEN: &str = "fixture-bot-token";
const APPLICATION_ID: &str = "1100000000000000001";
const INTERACTION_TOKEN: &str = "fixture-interaction-token";
const GUILD: &str = "2900000000000000001";
const CHANNEL: &str = "3100000000000000001";
const THREAD: &str = "3100000000000000002";
const DM: &str = "3400000000000000001";
const MESSAGE: &str = "1300000000000000001";
const API: &str = "https://discord.com/api/v10";
const NOW: i64 = 1_796_223_600;
const USER_AGENT: &str = concat!(
    "DiscordBot (https://github.com/OpenCompanyApp/opencompany, ",
    env!("CARGO_PKG_VERSION"),
    ")"
);

fn fixture(name: &str) -> Value {
    // Read from the checkout so an isolated Cargo workspace may symlink the crate.
    let path = std::fs::canonicalize(env!("CARGO_MANIFEST_DIR"))
        .unwrap()
        .join(format!("../../../tests/conformance/discord/{name}.json"));
    serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap()
}

fn file(name: &str) -> Vec<u8> {
    let path = std::fs::canonicalize(env!("CARGO_MANIFEST_DIR"))
        .unwrap()
        .join(format!("../../../tests/conformance/discord/{name}"));
    std::fs::read(path).unwrap()
}

/// Rust corrections stay outside the PHP recorder's byte-for-byte snapshots.
fn expected_fixes() -> Value {
    serde_json::from_str(include_str!("fixtures/discord/expected_fix.json")).unwrap()
}

/// A fix is a partial tree laid over the recorded PHP output: objects merge
/// key by key and everything else replaces.
fn merge(base: &Value, fix: &Value) -> Value {
    match (base, fix) {
        (Value::Object(base), Value::Object(fix)) => {
            let mut merged = base.clone();
            let null = Value::Null;
            for (key, value) in fix {
                merged.insert(key.clone(), merge(base.get(key).unwrap_or(&null), value));
            }
            Value::Object(merged)
        }
        (_, Value::Null) => base.clone(),
        _ => fix.clone(),
    }
}

fn public_key(fixture: &Value) -> String {
    fixture["keys"]["public_key"].as_str().unwrap().to_owned()
}

fn adapter(public_key: &str) -> Discord {
    let mut config =
        Config::hosted(TOKEN.into(), APPLICATION_ID.into(), public_key.into()).unwrap();
    config.gateway_secret = Some("fixture-gateway-secret".into());
    Discord::new(config).unwrap()
}

/// The same connection pointed at the loopback server for API and CDN alike.
fn local(public_key: &str, base: &reqwest::Url) -> Discord {
    let mut config =
        Config::hosted(TOKEN.into(), APPLICATION_ID.into(), public_key.into()).unwrap();
    config.api_base = base.clone();
    config.attachment_base = base.clone();
    Discord::new(config).unwrap()
}

fn headers(value: &Value) -> HeaderMap {
    let mut headers = HeaderMap::new();
    for (name, value) in value.as_object().into_iter().flatten() {
        headers.insert(
            HeaderName::from_bytes(name.as_bytes()).unwrap(),
            HeaderValue::from_str(value.as_str().unwrap()).unwrap(),
        );
    }
    headers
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
            received_at: NOW,
        })
        .await
}

fn hex32(value: &str) -> Option<[u8; 32]> {
    (value.len() == 64)
        .then(|| {
            let mut bytes = [0u8; 32];
            for (index, byte) in bytes.iter_mut().enumerate() {
                *byte = u8::from_str_radix(&value[index * 2..index * 2 + 2], 16).ok()?;
            }
            Some(bytes)
        })
        .flatten()
}

#[test]
fn reproduces_php_signature_verification() {
    // PHP verifies with libsodium; one vector was signed by ed25519-dalek, so
    // both implementations agree in both directions.
    for vector in fixture("crypto")["vectors"].as_array().unwrap() {
        let name = vector["name"].as_str().unwrap();
        let verified = hex32(vector["public_key"].as_str().unwrap()).is_some_and(|key| {
            verify_signature(
                &key,
                vector["signature"].as_str().unwrap(),
                vector["timestamp"].as_str().unwrap(),
                vector["body"].as_str().unwrap().as_bytes(),
            )
            .is_ok()
        });
        assert_eq!(verified, vector["php"] == true, "{name}");
    }
}

fn thread_id(event: &Event) -> String {
    let destination = event.destination.as_ref().unwrap();
    let guild = match destination.kind {
        ConversationKind::Direct => "@me",
        _ => GUILD,
    };
    format!("discord:{guild}:{}", destination.channel)
}

#[tokio::test]
async fn reproduces_php_webhook_dispatches_and_acknowledgements() {
    let fixture = fixture("inbound");
    let adapter = adapter(&public_key(&fixture));
    let cases = fixture["cases"].as_array().unwrap();
    assert_eq!(cases.len(), 27);
    let fixes = expected_fixes();
    for case in cases {
        let name = case["name"].as_str().unwrap();
        let bytes = match (case["body"].as_str(), case["body_file"].as_str()) {
            (Some(body), _) => body.as_bytes().to_vec(),
            (None, Some(path)) => file(path),
            (None, None) => panic!("{name}: no request body"),
        };
        let headers = headers(&case["headers"]);
        let php = merge(&case["php"], &fixes["inbound"][name]["php"]);
        let dispatched = merge(&case["dispatched"], &fixes["inbound"][name]["dispatched"]);
        let nothing = dispatched
            .as_object()
            .is_none_or(|dispatched| dispatched.is_empty());
        let inbound = match (
            php["status"].as_u64(),
            receive(&adapter, &headers, &bytes).await,
        ) {
            (Some(401), Err(Error::Unauthorized)) => {
                assert!(nothing, "{name}: a rejected request must not dispatch");
                continue;
            }
            (Some(400), Err(Error::Invalid(_))) => {
                assert!(nothing, "{name}: a rejected request must not dispatch");
                continue;
            }
            (Some(status), Ok(inbound)) => {
                assert_eq!(
                    u64::from(inbound.response.status().as_u16()),
                    status,
                    "{name}"
                );
                inbound
            }
            (_, other) => panic!("{name}: unexpected result {other:?}"),
        };
        let acknowledged = inbound.response.body();
        let json: Value = if acknowledged.is_empty() {
            Value::Null
        } else {
            assert_eq!(
                inbound
                    .response
                    .headers()
                    .get("content-type")
                    .and_then(|value| value.to_str().ok()),
                Some("application/json"),
                "{name}"
            );
            serde_json::from_slice(acknowledged).unwrap()
        };
        assert_eq!(json, php["json"], "{name}");
        // A provider retry or a gateway replay must produce the same receipt key.
        let again = receive(&adapter, &headers, &bytes).await.unwrap();
        assert_eq!(
            serde_json::to_value(&inbound.events).unwrap(),
            serde_json::to_value(&again.events).unwrap(),
            "{name}"
        );
        let Some((handler, expected)) = dispatched.as_object().and_then(|d| d.iter().next()) else {
            assert!(
                inbound.events.is_empty(),
                "{name}: nothing should be dispatched"
            );
            continue;
        };
        assert_eq!(dispatched.as_object().unwrap().len(), 1, "{name}");
        assert_eq!(inbound.events.len(), 1, "{name}");
        let event = &inbound.events[0];
        let request: Value = serde_json::from_slice(&bytes).unwrap();
        let data = if request.get("event").is_some() {
            &request["data"]
        } else {
            &request
        };
        let (id, provider_kind) = match handler.as_str() {
            "message" => {
                let message = match &event.kind {
                    EventKind::Message { message } | EventKind::File { message } => message,
                    other => panic!("{name}: {other:?}"),
                };
                assert_eq!(message.id, expected["id"], "{name}");
                assert_eq!(message.text, expected["text"], "{name}");
                assert_eq!(thread_id(event), expected["thread_id"], "{name}");
                let actor = event.actor.as_ref().unwrap();
                assert_eq!(actor.id, expected["author"]["userId"], "{name}");
                assert_eq!(
                    actor.username.as_deref(),
                    expected["author"]["userName"].as_str(),
                    "{name}"
                );
                assert_eq!(
                    Value::Bool(actor.is_bot),
                    expected["author"]["isBot"],
                    "{name}"
                );
                assert!(!actor.is_chat);
                let files: Vec<Value> = message
                    .files
                    .iter()
                    .map(|file| {
                        json!({"type": file.kind, "url": file.file_id, "name": file.file_name, "mimeType": file.mime_type})
                    })
                    .collect();
                // PHP also keeps the pixel size of images; the neutral file does not.
                let recorded: Vec<Value> = expected
                    .get("attachments")
                    .and_then(Value::as_array)
                    .map_or(&[][..], Vec::as_slice)
                    .iter()
                    .map(|file| json!({"type": file["type"], "url": file["url"], "name": file["name"], "mimeType": file["mimeType"]}))
                    .collect();
                assert_eq!(Value::Array(files), Value::Array(recorded), "{name}");
                assert_eq!(
                    message.reply_to.as_deref(),
                    data["message_reference"]["message_id"].as_str(),
                    "{name}"
                );
                (format!("message_create:{}", message.id), "message_create")
            }
            "message_edited" => {
                let EventKind::Edit { message } = &event.kind else {
                    panic!("{name}: {:?}", event.kind)
                };
                assert_eq!(message.id, expected["messageId"], "{name}");
                assert_eq!(thread_id(event), expected["threadId"], "{name}");
                let content = expected["content"].as_str().unwrap();
                assert_eq!(data["content"], content, "{name}");
                assert_eq!(message.text, plain_text(content), "{name}");
                (
                    format!(
                        "message_update:{}:{}",
                        message.id,
                        data["edited_timestamp"].as_str().unwrap()
                    ),
                    "message_update",
                )
            }
            "message_deleted" => {
                let EventKind::Delete { message_ids } = &event.kind else {
                    panic!("{name}: {:?}", event.kind)
                };
                assert_eq!(
                    serde_json::to_value(message_ids).unwrap(),
                    json!([expected["messageId"]]),
                    "{name}"
                );
                assert_eq!(thread_id(event), expected["threadId"], "{name}");
                assert!(event.actor.is_none());
                (
                    format!("message_delete:{}", message_ids[0]),
                    "message_delete",
                )
            }
            "slash_command" => {
                let EventKind::Command {
                    name,
                    addressed_to,
                    argument,
                    message,
                } = &event.kind
                else {
                    panic!("{name}: {:?}", event.kind)
                };
                assert_eq!(format!("/{name}"), expected["command"], "{name}");
                assert_eq!(message.text, expected["text"], "{name}");
                assert_eq!(
                    argument.as_str(),
                    expected["text"]
                        .as_str()
                        .unwrap()
                        .strip_prefix(&format!("/{name}"))
                        .unwrap()
                        .trim_start()
                );
                assert_eq!(addressed_to.as_deref(), None);
                assert_eq!(message.id, request["id"].as_str().unwrap(), "{name}");
                assert_eq!(thread_id(event), expected["threadId"], "{name}");
                assert_eq!(
                    event.actor.as_ref().unwrap().id,
                    expected["userId"],
                    "{name}"
                );
                assert_eq!(
                    Discord::interaction_token(event),
                    expected["interactionToken"].as_str(),
                    "{name}"
                );
                (format!("interaction:{}", message.id), "application_command")
            }
            "action" => {
                let EventKind::Button {
                    interaction_id,
                    action,
                    message_id,
                    inline_message_id,
                } = &event.kind
                else {
                    panic!("{name}: {:?}", event.kind)
                };
                assert_eq!(action.as_deref(), expected["actionId"].as_str(), "{name}");
                // The token is the handle for follow-ups; the numeric id is in the payload.
                assert_eq!(
                    interaction_id.as_str(),
                    expected["interactionToken"].as_str().unwrap(),
                    "{name}"
                );
                assert_eq!(
                    event.idempotency_key,
                    format!("interaction:{}", request["id"].as_str().unwrap())
                );
                assert_eq!(
                    message_id.as_deref(),
                    request["message"]["id"].as_str(),
                    "{name}"
                );
                assert_eq!(inline_message_id.as_deref(), None);
                // Select values have no neutral field and stay in the payload.
                assert_eq!(
                    event.payload["data"]["values"], request["data"]["values"],
                    "{name}"
                );
                assert_eq!(thread_id(event), expected["threadId"], "{name}");
                assert_eq!(
                    event.actor.as_ref().unwrap().id,
                    expected["user"]["userId"],
                    "{name}"
                );
                (
                    format!("interaction:{}", request["id"].as_str().unwrap()),
                    "message_component",
                )
            }
            "modal_submit" => {
                assert!(matches!(event.kind, EventKind::Provider), "{name}");
                assert_eq!(
                    event.payload["data"]["custom_id"], expected["callbackId"],
                    "{name}"
                );
                assert_eq!(thread_id(event), expected["threadId"], "{name}");
                assert_eq!(
                    Discord::interaction_token(event),
                    expected["interactionToken"].as_str(),
                    "{name}"
                );
                (
                    format!("interaction:{}", request["id"].as_str().unwrap()),
                    "modal_submit",
                )
            }
            "reaction_added" | "reaction_removed" => {
                let provider = if handler == "reaction_added" {
                    "message_reaction_add"
                } else {
                    "message_reaction_remove"
                };
                let EventKind::Reaction {
                    message_id,
                    added,
                    removed,
                    counts,
                } = &event.kind
                else {
                    panic!("{name}: {:?}", event.kind)
                };
                assert_eq!(
                    message_id,
                    expected["messageId"].as_str().unwrap(),
                    "{name}"
                );
                let added_or_removed = if handler == "reaction_added" {
                    added
                } else {
                    removed
                };
                let empty = if handler == "reaction_added" {
                    removed
                } else {
                    added
                };
                assert_eq!(
                    added_or_removed.as_slice(),
                    [expected["emoji"].as_str().unwrap()],
                    "{name}"
                );
                assert!(empty.is_empty() && counts.is_empty(), "{name}");
                assert_eq!(thread_id(event), expected["threadId"], "{name}");
                assert_eq!(
                    event.actor.as_ref().unwrap().id,
                    expected["user"]["userId"],
                    "{name}"
                );
                (
                    format!(
                        "{provider}:{message_id}:{}:{}",
                        expected["user"]["userId"].as_str().unwrap(),
                        expected["emoji"].as_str().unwrap()
                    ),
                    provider,
                )
            }
            other => panic!("unknown fixture handler {other}"),
        };
        assert_eq!(event.provider_kind, provider_kind, "{name}");
        assert_eq!(event.idempotency_key, id, "{name}");
    }
}

fn line(spans: Vec<Span>) -> Block {
    Block::Paragraph(spans)
}

fn text(value: &str) -> Span {
    Span::Text(value.into())
}

/// The provider-neutral card an app composes from the recorded descriptor.
fn neutral_card(spec: &Value) -> Card {
    let divider = "───────────────────────";
    let mut body = Vec::new();
    if let Some(subtitle) = spec["subtitle"].as_str() {
        body.push(line(vec![text(subtitle)]));
    }
    let mut fields = Vec::new();
    let mut buttons = Vec::new();
    for element in spec["elements"].as_array().unwrap() {
        match element["type"].as_str().unwrap() {
            "section" => {
                for child in element["elements"].as_array().unwrap() {
                    let block = match child["type"].as_str().unwrap() {
                        "text" => {
                            let content = child["content"].as_str().unwrap();
                            line(vec![match child["style"].as_str().unwrap_or("plain") {
                                "bold" => Span::Bold(content.into()),
                                // PHP renders muted text italic.
                                "muted" => Span::Italic(content.into()),
                                _ => text(content),
                            }])
                        }
                        "divider" => line(vec![text(divider)]),
                        other => panic!("unsupported fixture element {other}"),
                    };
                    body.push(block);
                }
            }
            "divider" => body.push(line(vec![text(divider)])),
            "fields" => {
                for (label, value) in element["fields"].as_object().unwrap() {
                    fields.push((label.clone(), value.as_str().unwrap().to_owned()));
                }
            }
            "card_link" => body.push(line(vec![Span::Link {
                label: element["label"].as_str().unwrap().into(),
                url: element["url"].as_str().unwrap().into(),
            }])),
            "actions" => {
                let row = element["actions"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|action| Button {
                        label: action["label"].as_str().unwrap().into(),
                        action: if action["type"] == "link" {
                            ButtonAction::Link(action["url"].as_str().unwrap().into())
                        } else {
                            ButtonAction::Callback(action["action_id"].as_str().unwrap().into())
                        },
                    })
                    .collect();
                buttons.push(row);
            }
            other => panic!("unsupported fixture element {other}"),
        }
    }
    Card {
        kind: CardKind::Task,
        title: spec["title"].as_str().unwrap().into(),
        fields,
        body: RichText(body),
        buttons,
        fallback_url: None,
    }
}

#[test]
fn reproduces_php_text_projection_and_card_rendering() {
    let fixture = fixture("render");
    for case in fixture["plain_text"].as_array().unwrap() {
        assert_eq!(
            plain_text(case["content"].as_str().unwrap()),
            case["php"],
            "{}",
            case["content"]
        );
    }
    let cards = fixture["cards"].as_array().unwrap();
    for case in cards {
        let name = case["name"].as_str().unwrap();
        let card = neutral_card(&case["card"]);
        assert_eq!(embeds(&card).unwrap(), case["php"]["embeds"], "{name}");
        assert_eq!(
            components(&card).unwrap(),
            case["php"].get("components").cloned(),
            "{name}"
        );
    }
}

#[test]
fn reproduces_php_rest_requests() {
    let inbound = fixture("inbound");
    let adapter = adapter(&public_key(&inbound));
    let channel = Destination {
        channel: CHANNEL.into(),
        thread: None,
        kind: ConversationKind::Group,
    };
    let thread = Destination {
        thread: Some(THREAD.into()),
        ..channel.clone()
    };
    let message = MessageRef {
        destination: channel.clone(),
        id: MESSAGE.into(),
    };
    // PHP never suppresses link previews or notifications.
    let as_php = SendOptions {
        reply_to: None,
        silent: false,
        show_link_preview: true,
    };
    let notes = "Release notes\n- fixed the login flow";
    let caption = RichText::text("Release notes");
    let operations = [
        Outbound::Send {
            to: &channel,
            content: &Content::Text(RichText::text("Compacting conversation memory...")),
            options: as_php,
        },
        Outbound::Send {
            to: &channel,
            content: &Content::Text(RichText(vec![
                Block::Paragraph(vec![Span::Bold("✅ Approved".into())]),
                line(vec![]),
                Block::Paragraph(vec![Span::Bold("Send status update".into())]),
                line(vec![text("By: Iris & Forge")]),
            ])),
            options: as_php,
        },
        Outbound::Send {
            to: &channel,
            content: &Content::Text(RichText::text(
                "Hello @Iris & <@3750000000000000001>: *done*",
            )),
            options: as_php,
        },
        Outbound::Send {
            to: &channel,
            content: &Content::Card(neutral_card(&fixture("render")["cards"][0]["card"])),
            options: as_php,
        },
        Outbound::Edit {
            message: &message,
            content: &Content::Text(RichText(vec![
                Block::Paragraph(vec![Span::Bold("✅ Rejected".into())]),
                line(vec![]),
                Block::Paragraph(vec![Span::Bold("Send status update".into())]),
            ])),
        },
        Outbound::Send {
            to: &thread,
            content: &Content::Text(RichText::text("Reply inside the thread")),
            options: as_php,
        },
        Outbound::Delete { message: &message },
        Outbound::Typing { to: &channel },
        Outbound::Upload {
            to: &channel,
            file: Upload::Bytes {
                name: "notes.txt",
                data: notes.as_bytes(),
            },
            caption: Some(&caption),
            options: as_php,
        },
    ];
    let prepared: Vec<DiscordCall> = operations
        .iter()
        .map(|operation| adapter.prepare(operation).unwrap())
        .collect();
    let reactions = [
        adapter.prepare_reaction(&message, "👍", true).unwrap(),
        adapter
            .prepare_reaction(&message, "party:7200000000000000001", true)
            .unwrap(),
        adapter.prepare_reaction(&message, "👍", false).unwrap(),
    ];
    // The recorded order follows PHP's adapter methods.
    let calls = [
        &prepared[0],
        &prepared[1],
        &prepared[2],
        &prepared[3],
        &prepared[4],
        &prepared[5],
        &prepared[6],
        &reactions[0],
        &reactions[1],
        &reactions[2],
        &prepared[7],
        &prepared[8],
    ];
    let outbound = fixture("outbound");
    let requests = outbound["requests"].as_array().unwrap();
    assert_eq!(calls.len(), requests.len() - 1);
    let fixes = expected_fixes();
    for (call, recorded) in calls.iter().zip(requests) {
        let name = recorded["name"].as_str().unwrap();
        let expected = merge(recorded, &fixes["outbound"][name]);
        assert_eq!(call.method, expected["method"], "{call:?}");
        assert_eq!(format!("{API}{}", call.path), expected["url"], "{call:?}");
        assert_eq!(
            expected["authorization"],
            format!("Bot {TOKEN}"),
            "{call:?}"
        );
        assert!(!call.path.starts_with("/webhooks/"), "{call:?}");
        // Laravel writes "no parameters" as an empty JSON array.
        match (expected.get("body"), expected.get("multipart")) {
            (Some(body), None) => assert_eq!(&call.json, body, "{call:?}"),
            (None, Some(multipart)) => {
                assert_eq!(call.json, multipart["fields"]["payload_json"], "{call:?}");
                let uploaded = &multipart["files"][0];
                assert_eq!(uploaded["field"], "files[0]", "{call:?}");
                assert_eq!(uploaded["filename"], "notes.txt", "{call:?}");
                assert_eq!(uploaded["contents"], notes, "{call:?}");
            }
            (None, None) => assert_eq!(call.json, Value::Null, "{call:?}"),
            (Some(_), Some(_)) => panic!("ambiguous recorded request"),
        }
    }
}

/// One captured loopback request: the request line, headers and body.
struct Captured {
    line: String,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

impl Captured {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.as_str())
    }
    fn json(&self) -> Value {
        serde_json::from_slice(&self.body).unwrap()
    }
}

/// The header block and body of each part of a captured multipart request.
fn multipart_parts<'a>(content_type: &str, body: &'a str) -> Vec<(&'a str, &'a str)> {
    let boundary = content_type.split("boundary=").nth(1).unwrap();
    body.split(&format!("--{boundary}"))
        .skip(1)
        .filter_map(|part| part.strip_prefix("\r\n"))
        .filter_map(|part| part.strip_suffix("\r\n"))
        .filter_map(|part| part.split_once("\r\n\r\n"))
        .collect()
}

/// Serve queued responses over loopback and capture every request, one
/// connection per request. The server only accepts as many requests as there
/// are replies, so a retried call hangs the test instead of passing it.
/// `announce_length` off makes the reply end at connection close instead, as
/// an unannounced download would.
fn serve(replies: Vec<Reply>) -> (reqwest::Url, thread::JoinHandle<Vec<Captured>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let url = reqwest::Url::parse(&format!("http://{}", listener.local_addr().unwrap())).unwrap();
    let worker = thread::spawn(move || {
        let mut captured = Vec::new();
        for (status, headers, body, announce_length) in replies {
            // Waiting forever would hang the whole suite: an expected request
            // that never arrives must fail the test instead.
            let until = std::time::Instant::now() + Duration::from_secs(10);
            let (mut stream, _) = loop {
                match listener.accept() {
                    Ok(accepted) => break accepted,
                    Err(error)
                        if error.kind() == std::io::ErrorKind::WouldBlock
                            && std::time::Instant::now() < until =>
                    {
                        thread::sleep(Duration::from_millis(5));
                    }
                    Err(error) => panic!("request {} never arrived: {error}", captured.len() + 1),
                }
            };
            stream
                .set_read_timeout(Some(Duration::from_secs(10)))
                .unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            let mut request_headers = Vec::new();
            let mut length = None;
            let mut chunked = false;
            loop {
                let mut header = String::new();
                if reader.read_line(&mut header).unwrap() == 0 || header == "\r\n" {
                    break;
                }
                if let Some((name, value)) = header.split_once(':') {
                    let name = name.to_ascii_lowercase();
                    let value = value.trim().to_owned();
                    if name == "content-length" {
                        length = value.parse::<usize>().ok();
                    }
                    chunked |= name == "transfer-encoding" && value.contains("chunked");
                    request_headers.push((name, value));
                }
            }
            let mut request = Vec::new();
            match length {
                Some(length) => {
                    request.resize(length, 0);
                    reader.read_exact(&mut request).unwrap();
                }
                None if chunked => loop {
                    let mut size = String::new();
                    reader.read_line(&mut size).unwrap();
                    let size = usize::from_str_radix(size.trim(), 16).unwrap();
                    if size == 0 {
                        let mut end = String::new();
                        while reader.read_line(&mut end).unwrap() > 0 && end != "\r\n" {}
                        break;
                    }
                    let start = request.len();
                    request.resize(start + size + 2, 0);
                    reader.read_exact(&mut request[start..]).unwrap();
                    request.truncate(start + size);
                },
                // A request without body framing has no body at all.
                None => {}
            }
            captured.push(Captured {
                line,
                headers: request_headers,
                body: request,
            });
            write!(stream, "HTTP/1.1 {status}\r\nConnection: close\r\n").unwrap();
            for (name, value) in &headers {
                write!(stream, "{name}: {value}\r\n").unwrap();
            }
            if announce_length {
                write!(stream, "Content-Length: {}\r\n", body.len()).unwrap();
            }
            write!(stream, "\r\n{body}").unwrap();
            stream.flush().unwrap();
        }
        captured
    });
    (url, worker)
}

type Reply = (String, Vec<(String, String)>, String, bool);

fn ok(body: Value) -> Reply {
    (
        "200 OK".into(),
        vec![("Content-Type".into(), "application/json".into())],
        body.to_string(),
        true,
    )
}

fn no_content() -> Reply {
    ("204 No Content".into(), Vec::new(), String::new(), true)
}

fn failing(status: &str, headers: Vec<(String, String)>) -> Reply {
    (status.into(), headers, String::new(), true)
}

fn plain(body: &str, announce_length: bool) -> Reply {
    ("200 OK".into(), Vec::new(), body.into(), announce_length)
}

fn posted(id: &str) -> Value {
    json!({ "id": id, "channel_id": CHANNEL, "content": "", "author": { "id": APPLICATION_ID, "bot": true } })
}

#[tokio::test]
async fn exposes_typed_rate_limits_without_retrying() {
    // Test the actual HTTP client and response classification on the response
    // PHP saw and ignored. The fake server accepts exactly one request.
    let inbound = fixture("inbound");
    let limit = &fixture("outbound")["rate_limit"];
    let status = format!(
        "{} Too Many Requests",
        limit["response"]["status"].as_u64().unwrap()
    );
    let headers = limit["response"]["headers"]
        .as_object()
        .unwrap()
        .into_iter()
        .map(|(name, value)| (name.clone(), value.as_str().unwrap().to_owned()))
        .collect();
    let reply = (status, headers, limit["response"]["json"].to_string(), true);
    let (base, worker) = serve(vec![reply]);
    let adapter = local(&public_key(&inbound), &base);
    let message = MessageRef {
        destination: Destination {
            channel: CHANNEL.into(),
            thread: None,
            kind: ConversationKind::Group,
        },
        id: MESSAGE.into(),
    };
    let fix = &expected_fixes()["rate_limit"];
    assert_eq!(
        adapter.react(&message, "👀").await,
        Err(Error::RateLimited {
            retry_after: Some(Duration::from_millis(
                fix["retry_after_ms"].as_u64().unwrap()
            ))
        })
    );
    let bucket = &fix["bucket"]["a1b2c3d4e5"];
    let limits = adapter.rate_limits();
    assert_eq!(limits.len(), 1);
    let observed = &limits["a1b2c3d4e5"];
    assert_eq!(
        observed.limit,
        bucket["limit"].as_u64().map(|value| value as u32)
    );
    assert_eq!(
        observed.remaining,
        bucket["remaining"].as_u64().map(|value| value as u32)
    );
    assert_eq!(observed.scope, Some(RateLimitScope::User));
    assert!(!observed.global && observed.exhausted());
    assert_eq!(
        observed.reset_after,
        Some(Duration::from_millis(
            bucket["reset_after_ms"].as_u64().unwrap()
        ))
    );
    assert_eq!(
        observed.reset_at.map(|at| at.unix_timestamp_nanos()),
        Some(1_796_223_601_250_000_000)
    );
    let requests = worker.join().unwrap();
    assert_eq!(
        requests[0].line,
        format!(
            "PUT /channels/{CHANNEL}/messages/{MESSAGE}/reactions/%F0%9F%91%80/@me HTTP/1.1\r\n"
        )
    );
    assert_eq!(
        requests[0].header("authorization"),
        Some("Bot fixture-bot-token")
    );
    assert!(requests[0].body.is_empty());
}

#[tokio::test]
async fn exposes_global_429_without_a_bucket_header() {
    // A global 429 can carry its scope only in the response body.
    let inbound = fixture("inbound");
    let (base, worker) = serve(vec![(
        "429 Too Many Requests".into(),
        vec![("Retry-After".into(), "2".into())],
        json!({"global": true, "retry_after": 1.25}).to_string(),
        true,
    )]);
    let adapter = local(&public_key(&inbound), &base);
    let to = Destination {
        channel: CHANNEL.into(),
        thread: None,
        kind: ConversationKind::Group,
    };
    let retry_after = Some(Duration::from_millis(1250));
    assert_eq!(
        adapter.deliver(Outbound::Typing { to: &to }).await,
        Err(Error::RateLimited { retry_after })
    );
    let limit = adapter.global_rate_limit().unwrap();
    assert!(limit.global);
    assert_eq!(limit.retry_after, retry_after);
    assert_eq!(limit.scope, Some(RateLimitScope::Global));
    assert_eq!(limit.bucket, None);
    assert!(adapter.rate_limits().is_empty());
    assert_eq!(worker.join().unwrap().len(), 1);
}

#[tokio::test]
async fn completes_interactions_over_the_webhook_and_routes_every_rest_call() {
    let inbound = fixture("inbound");
    let channel = Destination {
        channel: CHANNEL.into(),
        thread: None,
        kind: ConversationKind::Group,
    };
    let message = MessageRef {
        destination: channel.clone(),
        id: MESSAGE.into(),
    };
    let bucket: Vec<(String, String)> = [
        "X-RateLimit-Limit",
        "X-RateLimit-Remaining",
        "X-RateLimit-Reset-After",
        "X-RateLimit-Bucket",
    ]
    .into_iter()
    .zip(["5", "4", "0.5", "messages"])
    .map(|(name, value)| (name.to_owned(), value.to_owned()))
    .collect();
    let created = json!({ "id": THREAD, "type": 11, "name": "Deploy release" });
    let (base, worker) = serve(vec![
        ok(posted(MESSAGE)),                // acknowledge
        ok(posted(MESSAGE)),                // follow-up
        ok(posted(MESSAGE)),                // edit original
        no_content(),                       // typing
        no_content(),                       // delete
        ok(posted(MESSAGE)),                // send
        ok(posted(MESSAGE)),                // upload
        no_content(),                       // react
        ok(created.clone()),                // start thread
        ok(created),                        // create thread
        ok(json!({ "id": DM, "type": 1 })), // open DM
        ok(json!({ "id": "1100000000000000002", "username": "OpenCompany", "bot": true })), // identity
        failing("403 Forbidden", Vec::new()), // rejected delete
        failing("401 Unauthorized", Vec::new()), // invalid token
        failing(
            "503 Service Unavailable",
            vec![("Retry-After".into(), "3".into())],
        ),
        (
            "200 OK".into(),
            [("Content-Type".to_owned(), "application/json".to_owned())]
                .into_iter()
                .chain(bucket)
                .collect(),
            posted(MESSAGE).to_string(),
            true,
        ),
    ]);
    let adapter = local(&public_key(&inbound), &base);
    let content = Content::Text(RichText::text("Done"));
    let unknown = Destination {
        channel: CHANNEL.into(),
        thread: None,
        kind: ConversationKind::Unknown,
    };

    // The deferral is the protocol acknowledgement; afterwards only its result
    // can be delivered, through the token-authorized webhook.
    assert_eq!(
        adapter
            .deliver(Outbound::Acknowledge {
                interaction_id: INTERACTION_TOKEN,
                text: Some("Approved *once*"),
            })
            .await
            .unwrap(),
        Delivered::Message(MessageRef {
            destination: unknown.clone(),
            id: MESSAGE.into(),
        })
    );
    assert_eq!(
        adapter
            .follow_up(INTERACTION_TOKEN, &content)
            .await
            .unwrap()
            .id,
        MESSAGE
    );
    assert_eq!(
        adapter
            .edit_original(INTERACTION_TOKEN, &content)
            .await
            .unwrap()
            .id,
        MESSAGE
    );
    assert_eq!(
        adapter
            .deliver(Outbound::Typing { to: &channel })
            .await
            .unwrap(),
        Delivered::Done
    );
    assert_eq!(
        adapter
            .deliver(Outbound::Delete { message: &message })
            .await
            .unwrap(),
        Delivered::Done
    );
    assert_eq!(
        adapter
            .deliver(Outbound::Send {
                to: &channel,
                content: &content,
                options: SendOptions {
                    reply_to: Some(MESSAGE),
                    silent: true,
                    show_link_preview: true,
                },
            })
            .await
            .unwrap(),
        Delivered::Message(MessageRef {
            destination: channel.clone(),
            id: MESSAGE.into(),
        })
    );
    let caption = RichText::text("Release notes");
    assert_eq!(
        adapter
            .deliver(Outbound::Upload {
                to: &channel,
                file: Upload::Bytes {
                    name: "notes.txt",
                    data: b"Release notes",
                },
                caption: Some(&caption),
                options: SendOptions::default(),
            })
            .await,
        Ok(Delivered::Message(MessageRef {
            destination: channel.clone(),
            id: MESSAGE.into(),
        }))
    );
    assert_eq!(
        adapter.react(&message, "👍").await.unwrap(),
        Delivered::Done
    );
    assert_eq!(
        adapter
            .start_thread(&message, " Deploy release ")
            .await
            .unwrap(),
        Destination {
            thread: Some(THREAD.into()),
            ..channel.clone()
        }
    );
    assert_eq!(
        adapter
            .create_thread(
                &channel,
                "Deploy release",
                opencompany_channels::discord::ThreadKind::Private
            )
            .await
            .unwrap(),
        Destination {
            thread: Some(THREAD.into()),
            ..channel.clone()
        }
    );
    assert_eq!(
        adapter.open_dm("3750000000000000001").await.unwrap(),
        Destination {
            channel: DM.into(),
            thread: None,
            kind: ConversationKind::Direct,
        }
    );
    assert_eq!(
        adapter.identity().await.unwrap(),
        opencompany_channels::discord::BotUser {
            id: "1100000000000000002".into(),
            username: "OpenCompany".into(),
        }
    );
    assert_eq!(
        adapter
            .deliver(Outbound::Delete { message: &message })
            .await,
        Err(Error::Rejected { code: 403 })
    );
    assert_eq!(
        adapter
            .deliver(Outbound::Delete { message: &message })
            .await,
        Err(Error::Unauthorized)
    );
    assert_eq!(
        adapter
            .deliver(Outbound::Delete { message: &message })
            .await,
        Err(Error::RateLimited {
            retry_after: Some(Duration::from_secs(3))
        })
    );
    assert!(adapter.rate_limits().is_empty());
    assert_eq!(
        adapter
            .deliver(Outbound::Send {
                to: &channel,
                content: &content,
                options: SendOptions::default(),
            })
            .await,
        Ok(Delivered::Message(MessageRef {
            destination: channel.clone(),
            id: MESSAGE.into(),
        }))
    );
    let limits = adapter.rate_limits();
    assert_eq!(
        limits["messages"],
        RateLimit {
            bucket: Some("messages".into()),
            limit: Some(5),
            remaining: Some(4),
            reset_at: None,
            reset_after: Some(Duration::from_millis(500)),
            retry_after: None,
            scope: None,
            global: false,
        }
    );

    let requests = worker.join().unwrap();
    fn request_line(verb: &str, path: &str) -> String {
        format!("{verb} {path} HTTP/1.1\r\n")
    }
    let original = format!("/webhooks/{APPLICATION_ID}/{INTERACTION_TOKEN}/messages/@original");
    let messages = format!("/channels/{CHANNEL}/messages");
    let deleted = format!("{messages}/{MESSAGE}");
    let lines: Vec<String> = requests
        .iter()
        .map(|request| request.line.clone())
        .collect();
    assert_eq!(
        lines,
        [
            request_line("PATCH", &original),
            request_line(
                "POST",
                &format!("/webhooks/{APPLICATION_ID}/{INTERACTION_TOKEN}")
            ),
            request_line("PATCH", &original),
            request_line("POST", &format!("/channels/{CHANNEL}/typing")),
            request_line("DELETE", &deleted),
            request_line("POST", &messages),
            request_line("POST", &messages),
            request_line("PUT", &format!("{deleted}/reactions/%F0%9F%91%8D/@me")),
            request_line("POST", &format!("{deleted}/threads")),
            request_line("POST", &format!("/channels/{CHANNEL}/threads")),
            request_line("POST", "/users/@me/channels"),
            request_line("GET", "/users/@me"),
            request_line("DELETE", &deleted),
            request_line("DELETE", &deleted),
            request_line("DELETE", &deleted),
            request_line("POST", &messages),
        ]
    );
    // The interaction token authorizes the webhook; the bot token is not sent there.
    for request in &requests[..3] {
        assert_eq!(request.header("authorization"), None);
    }
    for request in &requests[3..] {
        assert_eq!(
            request.header("authorization"),
            Some("Bot fixture-bot-token")
        );
        assert_eq!(request.header("user-agent"), Some(USER_AGENT));
    }
    assert_eq!(
        requests[0].json(),
        json!({ "content": "Approved \\*once\\*", "allowed_mentions": { "parse": [] } })
    );
    assert_eq!(
        requests[1].json(),
        json!({ "content": "Done", "allowed_mentions": { "parse": [] }, "flags": 4 })
    );
    assert_eq!(
        requests[5].json(),
        json!({
            "content": "Done",
            "allowed_mentions": { "parse": [] },
            "flags": 4096,
            "message_reference": { "message_id": MESSAGE, "fail_if_not_exists": false },
        })
    );
    assert!(requests[4].body.is_empty() && requests[3].body.is_empty());
    let upload = requests[6].header("content-type").unwrap();
    assert!(
        upload.starts_with("multipart/form-data; boundary="),
        "{upload}"
    );
    let upload_body = String::from_utf8(requests[6].body.clone()).unwrap();
    let parts = multipart_parts(upload, &upload_body);
    assert_eq!(parts.len(), 2);
    let (headers, payload) = parts
        .iter()
        .find(|(headers, _)| headers.contains("name=\"payload_json\""))
        .unwrap();
    assert!(!headers.contains("filename"));
    assert_eq!(
        serde_json::from_str::<Value>(payload).unwrap(),
        json!({
            "content": "Release notes", "allowed_mentions": { "parse": [] }, "flags": 4,
        })
    );
    let (headers, file) = parts
        .iter()
        .find(|(headers, _)| headers.contains("name=\"files[0]\""))
        .unwrap();
    assert!(headers.contains("filename=\"notes.txt\""), "{headers}");
    assert_eq!(*file, "Release notes");
    assert_eq!(requests[8].json(), json!({ "name": "Deploy release" }));
    assert_eq!(
        requests[9].json(),
        json!({ "name": "Deploy release", "type": 12 })
    );
    assert_eq!(
        requests[10].json(),
        json!({ "recipient_id": "3750000000000000001" })
    );
}

#[tokio::test]
async fn rejects_unsendable_operations_before_any_request() {
    // The server would block forever on an unexpected request.
    let inbound = fixture("inbound");
    let (base, worker) = serve(vec![ok(posted(MESSAGE))]);
    let mut config =
        Config::hosted(TOKEN.into(), APPLICATION_ID.into(), public_key(&inbound)).unwrap();
    config.api_base = base.clone();
    config.file_limits.upload = Some(8);
    let adapter = Discord::new(config).unwrap();
    let channel = Destination {
        channel: CHANNEL.into(),
        thread: None,
        kind: ConversationKind::Group,
    };
    let content = Content::Text(RichText::text("x"));
    assert_eq!(
        adapter
            .deliver(Outbound::Upload {
                to: &channel,
                file: Upload::Bytes {
                    name: "notes.txt",
                    data: b"nine bytes",
                },
                caption: None,
                options: SendOptions::default(),
            })
            .await,
        Err(Error::Invalid("Discord upload limit"))
    );
    assert_eq!(
        adapter
            .deliver(Outbound::Upload {
                to: &channel,
                file: Upload::Existing(&FileRef {
                    kind: "document".into(),
                    file_id: "123".into(),
                    file_unique_id: None,
                    file_name: None,
                    mime_type: None,
                    size: None,
                }),
                caption: None,
                options: SendOptions::default(),
            })
            .await,
        Err(Error::Unsupported("Discord only uploads file bytes"))
    );
    assert_eq!(
        adapter
            .deliver(Outbound::Acknowledge {
                interaction_id: INTERACTION_TOKEN,
                text: None,
            })
            .await,
        Err(Error::Unsupported("Discord acknowledgement without text"))
    );
    // A thread with five button rows has no room for the fallback link button.
    let button = Button {
        label: "Choose".into(),
        action: ButtonAction::Callback("choose:fixture".into()),
    };
    let crowded = Content::Card(Card {
        kind: CardKind::Task,
        title: "Pending".into(),
        fields: vec![],
        body: RichText::default(),
        buttons: vec![vec![button]; 5],
        fallback_url: Some("https://example.test/approvals/1".into()),
    });
    assert_eq!(
        adapter
            .deliver(Outbound::Send {
                to: &channel,
                content: &crowded,
                options: SendOptions::default(),
            })
            .await,
        Err(Error::Invalid("Discord component row limit"))
    );
    // The one queued reply is consumed by a valid send.
    assert_eq!(
        adapter
            .deliver(Outbound::Send {
                to: &channel,
                content: &content,
                options: SendOptions::default(),
            })
            .await,
        Ok(Delivered::Message(MessageRef {
            destination: channel.clone(),
            id: MESSAGE.into(),
        }))
    );
    assert_eq!(worker.join().unwrap().len(), 1);
}

#[tokio::test]
async fn downloads_attachments_only_from_the_cdn_origin() {
    let inbound = fixture("inbound");
    let (base, worker) = serve(vec![plain("png-bytes", true), plain("png-bytes", true)]);
    let adapter = local(&public_key(&inbound), &base);
    let mut url = base.clone();
    url.path_segments_mut()
        .unwrap()
        .extend(["attachments", "1", "deploy.png"]);
    url.set_query(Some("ex=682c0f3d&is=682abebd&hm=signature"));
    let file = FileRef {
        kind: "image".into(),
        file_id: url.to_string(),
        file_unique_id: None,
        file_name: Some("deploy.png".into()),
        mime_type: Some("image/png".into()),
        size: Some(9),
    };
    assert_eq!(adapter.download(&file, 1024).await.unwrap(), b"png-bytes");
    // The declared size is checked before any request.
    assert_eq!(
        adapter.download(&file, 4).await,
        Err(Error::Invalid("Discord download limit"))
    );
    let unknown_size = FileRef {
        size: None,
        ..file.clone()
    };
    // Content-Length is checked from the headers, an unannounced body while streaming.
    assert_eq!(
        adapter.download(&unknown_size, 4).await,
        Err(Error::Invalid("Discord download limit"))
    );
    let (base, streaming) = serve(vec![plain("png-bytes", false), plain("png-bytes", false)]);
    let adapter = local(&public_key(&inbound), &base);
    let mut unannounced = file.clone();
    unannounced.file_id = format!("{base}attachments/1/deploy.png");
    unannounced.size = None;
    assert_eq!(
        adapter.download(&unannounced, 4).await,
        Err(Error::Invalid("Discord download limit"))
    );
    assert_eq!(
        adapter.download(&unannounced, 9).await.unwrap(),
        b"png-bytes"
    );
    let foreign = FileRef {
        file_id: "https://evil.test/attachments/1/deploy.png".into(),
        ..file.clone()
    };
    assert_eq!(
        adapter.download(&foreign, 1024).await,
        Err(Error::Invalid("Discord attachment URL"))
    );
    // CDN URLs are signed; the bot token never travels to the CDN.
    let requests = worker.join().unwrap();
    assert_eq!(requests.len(), 2);
    assert_eq!(
        requests[0].line,
        "GET /attachments/1/deploy.png?ex=682c0f3d&is=682abebd&hm=signature HTTP/1.1\r\n"
    );
    assert!(
        requests
            .iter()
            .all(|request| request.header("authorization").is_none())
    );
    assert_eq!(streaming.join().unwrap().len(), 2);
}

#[test]
fn discord_escaping_and_card_limits() {
    assert_eq!(
        escape_markdown("<@&1> <#2> <t:3:R> ||x||\n-literal"),
        "\\<\\@&1\\> \\<\\#2\\> \\<t:3:R\\> \\|\\|x\\|\\|\n\\-literal"
    );
    assert_eq!(render_markdown(&RichText::text("")), "");
    let card = Card {
        kind: CardKind::Task,
        title: "Pending".into(),
        fields: vec![],
        body: RichText::default(),
        buttons: vec![vec![Button {
            label: "🎉".repeat(41),
            action: ButtonAction::Callback("choose".into()),
        }]],
        fallback_url: None,
    };
    assert_eq!(
        components(&card),
        Err(Error::Invalid("Discord button label"))
    );
    let mut oversized = card.clone();
    oversized.buttons = vec![vec![Button {
        label: "Choose".into(),
        action: ButtonAction::Callback("x".repeat(101)),
    }]];
    assert_eq!(
        components(&oversized),
        Err(Error::Invalid("Discord button action"))
    );
    let linked = Button {
        label: "Open".into(),
        action: ButtonAction::Link("javascript:alert(1)".into()),
    };
    oversized.buttons = vec![vec![linked]];
    assert_eq!(
        components(&oversized),
        Err(Error::Invalid("Discord button action"))
    );
    let inbound = fixture("inbound");
    let adapter = adapter(&public_key(&inbound));
    assert_eq!(adapter.capabilities().max_text, Some(2000));
    assert_eq!(adapter.capabilities().files.upload, Some(20 * 1024 * 1024));
}

#[tokio::test]
async fn verification_fails_closed_on_ambiguous_requests() {
    let inbound = fixture("inbound");
    let adapter = adapter(&public_key(&inbound));
    let ping = file("inbound/ping.json");
    let cases = inbound["cases"].as_array().unwrap();
    let signed = cases.iter().find(|case| case["name"] == "ping").unwrap();
    let signed_headers = headers(&signed["headers"]);
    // A repeated security header is ambiguous and never matched.
    let mut repeated = signed_headers.clone();
    repeated.append(
        SIGNATURE_HEADER,
        signed_headers.get(SIGNATURE_HEADER).unwrap().clone(),
    );
    assert!(matches!(
        receive(&adapter, &repeated, &ping).await,
        Err(Error::Unauthorized)
    ));
    let mut partial = signed_headers.clone();
    partial.remove(TIMESTAMP_HEADER);
    assert!(matches!(
        receive(&adapter, &partial, &ping).await,
        Err(Error::Unauthorized)
    ));
    // Not POST: the endpoint only receives interactions and bridge events.
    let result = adapter
        .verify_and_parse(Webhook {
            method: &Method::GET,
            headers: &signed_headers,
            body: &ping,
            received_at: NOW,
        })
        .await;
    assert!(matches!(result, Err(Error::Invalid(_))));
    // A bridge marker with the wrong secret is not rescued by a valid Discord signature.
    let mut bridged = signed_headers.clone();
    bridged.insert(
        GATEWAY_SOURCE_HEADER,
        HeaderValue::from_static(GATEWAY_SOURCE),
    );
    bridged.insert(GATEWAY_SECRET_HEADER, HeaderValue::from_static("wrong"));
    assert!(matches!(
        receive(&adapter, &bridged, &ping).await,
        Err(Error::Unauthorized)
    ));
    // Without a configured secret, no forwarded event is accepted.
    let disabled = Discord::new(
        Config::hosted(TOKEN.into(), APPLICATION_ID.into(), public_key(&inbound)).unwrap(),
    )
    .unwrap();
    let mut headers = HeaderMap::new();
    headers.insert(
        GATEWAY_SOURCE_HEADER,
        HeaderValue::from_static(GATEWAY_SOURCE),
    );
    headers.insert(GATEWAY_SECRET_HEADER, HeaderValue::from_static(""));
    assert!(matches!(
        receive(&disabled, &headers, &file("inbound/message_create.json")).await,
        Err(Error::Unauthorized)
    ));
}

#[tokio::test]
async fn optional_live_discord_identity() {
    // Read-only, opt-in and safe to run against any deliberately supplied test application.
    let (Ok(token), Ok(application_id), Ok(public_key)) = (
        std::env::var("OPENCOMPANY_DISCORD_TEST_BOT_TOKEN"),
        std::env::var("OPENCOMPANY_DISCORD_TEST_APPLICATION_ID"),
        std::env::var("OPENCOMPANY_DISCORD_TEST_PUBLIC_KEY"),
    ) else {
        return;
    };
    let adapter = Discord::new(Config::hosted(token, application_id, public_key).unwrap()).unwrap();
    let identity = adapter.identity().await.unwrap();
    assert!(identity.id.bytes().all(|byte| byte.is_ascii_digit()) && !identity.username.is_empty());
}
