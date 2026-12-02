//! Exercise real HTTP request construction and response handling against the
//! PHP snapshots. Only the transport origin is replaced with loopback.

use std::{
    io::{BufRead, BufReader, Read, Write},
    net::{TcpListener, TcpStream},
    thread,
    time::{Duration, Instant},
};

use crate::{Card, CardKind, ConversationKind};

use super::*;

struct Step {
    call: Value,
    status: u16,
    retry: Option<u64>,
    response: Value,
}

fn string(value: &Value) -> &str {
    value.as_str().unwrap()
}

/// Assert what actually arrived over the wire before sending a scripted reply.
fn serve(mut stream: TcpStream, step: Step) {
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let mut request = BufReader::new(&stream);
    let mut first = String::new();
    request.read_line(&mut first).unwrap();
    let original = Url::parse(string(&step.call["url"])).unwrap();
    let target = &original[url::Position::BeforePath..url::Position::AfterQuery];
    assert_eq!(
        first.trim(),
        format!("{} {target} HTTP/1.1", string(&step.call["method"])),
    );

    let mut headers = http::HeaderMap::new();
    loop {
        let mut line = String::new();
        assert_ne!(request.read_line(&mut line).unwrap(), 0);
        if line == "\r\n" {
            break;
        }
        let (key, value) = line.split_once(':').unwrap();
        headers.insert(
            key.parse::<http::HeaderName>().unwrap(),
            value.trim().parse().unwrap(),
        );
    }
    let bearer = step.call["bearer"]
        .as_bool()
        .unwrap()
        .then_some("Bearer fixture-token");
    assert_eq!(
        headers
            .get(header::AUTHORIZATION)
            .map(|h| h.to_str().unwrap()),
        bearer
    );
    let content_type = step.call["content_type"].as_str();
    assert_eq!(
        headers
            .get(header::CONTENT_TYPE)
            .map(|h| h.to_str().unwrap()),
        content_type
    );
    let length = headers
        .get(header::CONTENT_LENGTH)
        .map_or(0, |h| h.to_str().unwrap().parse().unwrap());
    let mut body = vec![0; length];
    request.read_exact(&mut body).unwrap();
    match content_type {
        Some("application/json") => {
            assert_eq!(
                serde_json::from_slice::<Value>(&body).unwrap(),
                step.call["data"]
            );
        }
        Some("application/x-www-form-urlencoded") => {
            let form = form_urlencoded::parse(&body)
                .map(|(key, value)| (key.into_owned(), Value::String(value.into_owned())))
                .collect::<serde_json::Map<_, _>>();
            assert_eq!(Value::Object(form), step.call["data"]);
        }
        _ => assert_eq!(
            body,
            step.call["body"].as_str().unwrap_or_default().as_bytes()
        ),
    }

    let body = step
        .response
        .as_str()
        .map_or_else(|| step.response.to_string(), str::to_owned);
    write!(stream, "HTTP/1.1 {} Fixture\r\nContent-Type: application/json\r\nConnection: close\r\nContent-Length: {}\r\n", step.status, body.len()).unwrap();
    if let Some(retry) = step.retry {
        write!(stream, "Retry-After: {retry}\r\n").unwrap();
    }
    write!(stream, "\r\n{body}").unwrap();
}

fn scripted(steps: Vec<Step>) -> (Slack, thread::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let mut slack = Slack::new(Config::new("fixture", "fixture-token")).unwrap();
    slack.client = Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(5))
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .unwrap();
    slack.mock_origin =
        Some(Url::parse(&format!("http://{}", listener.local_addr().unwrap())).unwrap());
    let server = thread::spawn(move || {
        for step in steps {
            let deadline = Instant::now() + Duration::from_secs(5);
            loop {
                match listener.accept() {
                    Ok((socket, _)) => {
                        serve(socket, step);
                        break;
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        assert!(
                            Instant::now() < deadline,
                            "Slack adapter did not send the next expected request"
                        );
                        thread::sleep(Duration::from_millis(5));
                    }
                    Err(error) => panic!("{error}"),
                }
            }
        }
    });
    (slack, server)
}

#[tokio::test]
async fn web_api_operations_match_recorded_wire() {
    let fixture: Value = serde_json::from_str(include_str!(
        "../../../../../../tests/conformance/slack/outbound.json"
    ))
    .unwrap();
    let channel = Destination {
        channel: "C2147483705".into(),
        thread: None,
        kind: ConversationKind::Group,
    };
    let message = MessageRef {
        destination: channel.clone(),
        id: "1503435956.000247".into(),
    };
    let thread = Destination {
        thread: Some(message.id.clone()),
        ..channel.clone()
    };
    for case in fixture["operations"].as_array().unwrap() {
        let name = string(&case["name"]);
        let expected = case["expected_fix"].get("output").unwrap_or(&case["php"]);
        let steps = expected["calls"].as_array().unwrap().iter().cloned().map(|call| {
            let (status, retry, response) = match (name, string(&call["url"]).rsplit('/').next().unwrap()) {
                ("rate_limited_delete", _) => (429, Some(30), json!({"ok": false, "error":"ratelimited"})),
                ("rejected_send", _) => (200, None, json!({"ok": false, "error":"channel_not_found"})),
                (_, "chat.postMessage" | "chat.update") => (
                    200, None, json!({"ok": true, "channel": channel.channel, "ts": message.id, "message": {"text": "Slack message"}})
                ),
                (_, "files.getUploadURLExternal") => (
                    200, None, json!({"ok": true, "file_id":"F123ABC456", "upload_url": expected["calls"][1]["url"]})
                ),
                (_, "files.completeUploadExternal") => (200, None, json!({"ok": true, "files":[{"id":"F123ABC456"}]})),
                ("send_file", _) => (200, None, json!("OK - 5")),
                _ => (200, None, json!({"ok": true})),
            };
            Step { call, status, retry, response }
        }).collect();

        let (slack, server) = scripted(steps);
        let card = Content::Card(Card {
            kind: CardKind::Task,
            title: "Pending".into(),
            fields: Vec::new(),
            body: RichText::default(),
            buttons: Vec::new(),
            fallback_url: None,
        });
        let options = SendOptions {
            show_link_preview: true,
            ..SendOptions::default()
        };
        let delivery = match name {
            "send_text" | "send_thread_reply" | "send_card" | "rejected_send" => {
                let content = match name {
                    "send_text" => Content::Text(RichText::text("Tom & Jerry <3")),
                    "send_thread_reply" => Content::Text(RichText::text("In thread")),
                    "send_card" => card,
                    _ => Content::Text(RichText::text("Hello")),
                };
                let to = if name == "send_thread_reply" {
                    &thread
                } else {
                    &channel
                };
                slack
                    .deliver(Outbound::Send {
                        to,
                        content: &content,
                        options,
                    })
                    .await
            }
            "edit_text" | "edit_card" => {
                let content = if name == "edit_card" {
                    card
                } else {
                    Content::Text(RichText::text("Updated"))
                };
                slack
                    .deliver(Outbound::Edit {
                        message: &message,
                        content: &content,
                    })
                    .await
            }
            "delete" | "rate_limited_delete" => {
                slack.deliver(Outbound::Delete { message: &message }).await
            }
            "add_reaction" | "remove_reaction" => slack
                .react(&message, "eyes", name == "add_reaction")
                .await
                .map(|()| Delivered::Done),
            "send_file" => {
                slack
                    .deliver(Outbound::Upload {
                        to: &thread,
                        file: Upload::Bytes {
                            name: "report.csv",
                            data: b"a,b,c",
                        },
                        caption: None,
                        options,
                    })
                    .await
            }
            "invalid_thread" => {
                slack
                    .deliver(Outbound::Send {
                        to: &Destination {
                            channel: "nope".into(),
                            ..channel.clone()
                        },
                        content: &Content::Text(RichText::text("Hello")),
                        options,
                    })
                    .await
            }
            _ => panic!("{name}"),
        };
        server.join().unwrap();
        match name {
            "invalid_thread" => assert_eq!(delivery, Err(Error::Invalid("Slack channel"))),
            "rejected_send" => assert_eq!(
                delivery,
                Err(Error::Rejected {
                    code: expected["error"]["code"].as_u64().unwrap() as u16
                })
            ),
            "rate_limited_delete" => assert_eq!(
                delivery,
                Err(Error::RateLimited {
                    retry_after: Some(Duration::from_secs(
                        expected["error"]["retry_after"].as_u64().unwrap()
                    ))
                })
            ),
            _ if expected["returned"].is_null() => {
                assert_eq!(delivery, Ok(Delivered::Done), "{name}")
            }
            _ => {
                let to = if name == "send_thread_reply" {
                    &thread
                } else {
                    &channel
                };
                assert_eq!(
                    delivery,
                    Ok(Delivered::Message(MessageRef {
                        destination: to.clone(),
                        id: string(&expected["returned"]["id"]).into(),
                    })),
                    "{name}"
                );
            }
        }
    }
}

#[test]
fn rejects_untrusted_transfer_origins() {
    for raw in [
        "https://files.slack.com.attacker.test/files-pri/a",
        "https://attacker.test@files.slack.com/files-pri/a",
        "http://files.slack.com/files-pri/a",
        "https://files.slack.com:444/files-pri/a",
        "https://files.slack.com/archive/a",
    ] {
        assert_eq!(file_url(raw, "/files-pri/"), Err(Error::InvalidResponse));
    }
}

#[tokio::test]
async fn resolves_hosted_downloads_and_checks_size_before_returning_bytes() {
    // The metadata can be missing a size. In that case the transfer still
    // needs to enforce the caller's cap.
    for cap in [4, 5] {
        let (slack, server) = scripted(vec![
            Step {
                call: json!({"method":"GET", "url":"https://slack.com/api/files.info?file=F123", "bearer":true}),
                status: 200,
                retry: None,
                response: json!({"ok":true, "file":{"url_private_download":"https://files.slack.com/files-pri/T123-F123/download/report.csv"}}),
            },
            Step {
                call: json!({"method":"GET", "url":"https://files.slack.com/files-pri/T123-F123/download/report.csv", "bearer":true}),
                status: 200,
                retry: None,
                response: json!("a,b,c"),
            },
        ]);
        let file = FileRef {
            kind: "document".into(),
            file_id: "F123".into(),
            file_unique_id: None,
            file_name: None,
            mime_type: None,
            size: None,
        };
        let downloaded = slack.download(&file, cap).await;
        server.join().unwrap();
        if cap == 4 {
            assert_eq!(downloaded, Err(Error::Invalid("Slack file size")));
        } else {
            assert_eq!(downloaded.unwrap(), b"a,b,c");
        }
    }
}
