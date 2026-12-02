//! Opt-in checks against the Z.ai coding endpoint. Credentials stay in the environment.

mod support;

use futures_util::StreamExt;
use opencompany_ai::*;
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::path::PathBuf;

/// The catalog coding endpoint, or the configured URL when it names the same host.
fn coding_url() -> String {
    let catalog = Catalog::bundled().unwrap();
    let info = catalog.provider("z").unwrap().clone();
    let expected = info.default_url.as_deref().unwrap().trim_end_matches('/');
    // Prevent accidental reuse of a coding-plan key on a different configured host.
    std::env::var("GLM_URL")
        .ok()
        .filter(|url| url.trim_end_matches('/') == expected)
        .unwrap_or_else(|| expected.to_owned())
}

fn client() -> ChatClient {
    let key = std::env::var("GLM_API_KEY").expect("GLM_API_KEY is required for ignored live tests");
    let url = coding_url();
    let catalog = Catalog::bundled().unwrap();
    let info = catalog.provider("z").unwrap().clone();
    ChatClient::new(
        reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .unwrap(),
        Provider::new(info, Credentials::ApiKey(key), Some(&url)).unwrap(),
    )
}

fn turn(client: &ChatClient, prompt: &str) -> ChatRequest {
    let model = client.provider().info().default_model.as_deref().unwrap();
    let mut turn = ChatRequest::new(model, vec![Message::user(prompt)]);
    turn.options.thinking = Some(Thinking::Disabled);
    turn.options.max_output_tokens = Some(512);
    turn
}

#[tokio::test]
#[ignore = "requires GLM_API_KEY for the Z.ai coding endpoint"]
async fn glm_plain_chat() {
    let client = client();
    let response = client
        .generate(&turn(&client, "Reply with the word 'ready'."))
        .await
        .unwrap();
    assert!(response.text().to_ascii_lowercase().contains("ready"));
    assert_eq!(response.stop_reason, StopReason::Stop);
}

#[tokio::test]
#[ignore = "requires GLM_API_KEY for the Z.ai coding endpoint"]
async fn glm_streaming_reasoning() {
    let client = client();
    let mut turn = turn(&client, "What is 17 times 19? Answer with the number only.");
    turn.options.thinking = Some(Thinking::Enabled {
        budget_tokens: None,
    });
    let mut stream = client.stream(&turn).await.unwrap();
    let mut collected = ResponseCollector::default();
    let mut reasoning = false;
    while let Some(event) = stream.next().await {
        let event = event.unwrap();
        reasoning |= matches!(&event, Event::ReasoningDelta { .. });
        collected.push(&event);
    }
    assert!(reasoning);
    let response = collected.complete().unwrap();
    assert!(response.text().contains("323"));
    assert!(response.usage.reasoning > 0);
}

#[tokio::test]
#[ignore = "requires GLM_API_KEY for the Z.ai coding endpoint"]
async fn glm_streamed_tool_call_then_result() {
    let client = client();
    let mut turn = turn(
        &client,
        "Use lookup_temperature for Paris. Then answer with the temperature from the tool.",
    );
    turn.tools.push(ToolDefinition {
        name: "lookup_temperature".into(),
        description: "Look up the current temperature in Celsius".into(),
        parameters: json!({"type":"object","properties":{"city":{"type":"string"}},"required":["city"]}),
    });
    let response = support::transcript(client.stream(&turn).await.unwrap())
        .await
        .into_iter()
        .fold(ResponseCollector::default(), |mut collected, event| {
            collected.push(&event);
            collected
        })
        .complete()
        .unwrap();
    assert_eq!(response.stop_reason, StopReason::ToolCalls);
    let call = response
        .content
        .iter()
        .find_map(|part| match part {
            AssistantPart::ToolCall { call } => Some(call.clone()),
            _ => None,
        })
        .expect("tool call");
    assert_eq!(call.name, "lookup_temperature");
    assert!(
        call.arguments["city"]
            .as_str()
            .unwrap_or_default()
            .contains("Paris")
    );
    turn.messages.push(Message::Assistant {
        content: response.content,
    });
    turn.messages.push(Message::Tool {
        results: vec![ToolResult {
            call_id: call.id,
            name: call.name,
            output: json!({"celsius":17}),
            is_error: false,
        }],
    });
    let response = client.generate(&turn).await.unwrap();
    assert_eq!(response.stop_reason, StopReason::Stop);
    assert!(response.text().contains("17"));
}

// Recording ------------------------------------------------------------------

/// Deterministic fake tools for the recorded conversations. The same functions run
/// while recording and their outputs are baked into the fixture as each turn's
/// tool results.
fn run_tool(name: &str, arguments: &Value) -> Value {
    let text = |key: &str| arguments[key].as_str().unwrap_or_default();
    match name {
        "lookup_order" => match text("order_id") {
            "A-17" => json!({"status": "shipped", "carrier": "PostNL"}),
            "B-42" => json!({"status": "processing", "carrier": null}),
            _ => json!({"status": "unknown"}),
        },
        "convert_currency" => {
            let amount = arguments["amount"].as_f64().unwrap_or_default();
            let rate = match (text("from"), text("to")) {
                ("EUR", "USD") => 1.08,
                ("USD", "EUR") => 0.93,
                _ => 1.0,
            };
            json!({"amount": (amount * rate * 100.0).round() / 100.0, "currency": text("to")})
        }
        "track_package" => match text("tracking_id") {
            "T-900" => json!({"location": "Rotterdam hub", "eta": "2026-12-03"}),
            _ => json!({"location": "unknown"}),
        },
        _ => json!({"error": "unknown tool"}),
    }
}

fn operations_tools() -> Vec<ToolDefinition> {
    vec![
        ToolDefinition {
            name: "lookup_order".into(),
            description: "Look up the status of an order by its ID".into(),
            parameters: json!({"type":"object","properties":{"order_id":{"type":"string"}},"required":["order_id"]}),
        },
        ToolDefinition {
            name: "convert_currency".into(),
            description: "Convert an amount between currencies using today's rate".into(),
            parameters: json!({"type":"object","properties":{"amount":{"type":"number"},"from":{"type":"string"},"to":{"type":"string"}},"required":["amount","from","to"]}),
        },
        ToolDefinition {
            name: "track_package".into(),
            description: "Find where a package is by its tracking ID".into(),
            parameters: json!({"type":"object","properties":{"tracking_id":{"type":"string"}},"required":["tracking_id"]}),
        },
    ]
}

/// A local forwarding proxy that writes every request and response body to `dir`,
/// numbered in arrival order. The loopback proxy forwards the bearer sent by its
/// client and stores no headers. Status is recorded separately so failures can
/// be inspected without printing provider error messages.
fn recording_proxy(upstream: String, dir: PathBuf) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let endpoint = format!("http://{}", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let http: reqwest::Client = runtime.block_on(async {
            reqwest::Client::builder()
                .redirect(reqwest::redirect::Policy::none())
                .build()
                .unwrap()
        });
        for (index, socket) in listener.incoming().enumerate() {
            let mut socket = socket.unwrap();
            let mut reader = BufReader::new(&mut socket);
            let mut length = 0;
            let mut authorization = None;
            loop {
                let mut line = String::new();
                if reader.read_line(&mut line).unwrap() == 0 || line == "\r\n" {
                    break;
                }
                if let Some((name, value)) = line.split_once(':') {
                    if name.eq_ignore_ascii_case("content-length") {
                        length = value.trim().parse().unwrap();
                    }
                    if name.eq_ignore_ascii_case("authorization") {
                        authorization = Some(value.trim().to_owned());
                    }
                }
            }
            let Some(authorization) = authorization else {
                let _ = socket.write_all(
                    b"HTTP/1.1 401 Unauthorized\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                );
                continue;
            };
            let mut body = vec![0; length];
            reader.read_exact(&mut body).unwrap();
            std::fs::write(dir.join(format!("{index:02}-request.json")), &body).unwrap();
            let (status, content_type, response) = runtime.block_on(async {
                let response = http
                    .post(&upstream)
                    .header("content-type", "application/json")
                    .header("authorization", authorization)
                    .timeout(std::time::Duration::from_secs(60))
                    .body(body)
                    .send()
                    .await
                    .unwrap();
                let content_type = response
                    .headers()
                    .get("content-type")
                    .and_then(|value| value.to_str().ok())
                    .unwrap_or("application/json")
                    .to_owned();
                (
                    response.status().as_u16(),
                    content_type,
                    response.text().await.unwrap(),
                )
            });
            std::fs::write(
                dir.join(format!("{index:02}-status.txt")),
                status.to_string(),
            )
            .unwrap();
            std::fs::write(dir.join(format!("{index:02}-response.txt")), &response).unwrap();
            write!(
                socket,
                "HTTP/1.1 {status} Recorded\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                response.len()
            )
            .unwrap();
            socket.write_all(response.as_bytes()).unwrap();
        }
    });
    endpoint
}

/// Record one streamed turn, log its events and any failure, and extend the
/// history with the assistant reply followed by the fake tools' results.
async fn record_turn(
    client: &ChatClient,
    turn: &mut ChatRequest,
    log: &mut Vec<Value>,
) -> Option<usize> {
    let (events, error) = support::drain(client.stream(turn).await).await;
    let mut collected = ResponseCollector::default();
    for event in &events {
        collected.push(event);
    }
    let response = error
        .is_none()
        .then(|| collected.complete().expect("stream ended in a stop event"));
    let results = |response: &ChatResponse| -> Vec<ToolResult> {
        response
            .content
            .iter()
            .filter_map(|part| match part {
                AssistantPart::ToolCall { call } => Some(ToolResult {
                    call_id: call.id.clone(),
                    name: call.name.clone(),
                    output: run_tool(&call.name, &call.arguments),
                    is_error: false,
                }),
                _ => None,
            })
            .collect()
    };
    let results = response.as_ref().map(results).unwrap_or_default();
    log.push(json!({
        "events": events,
        "error": error.map(|error| format!("{error:?}")),
        "results": results,
    }));
    let response = response?;
    let count = results.len();
    turn.messages.push(Message::Assistant {
        content: response.content,
    });
    if !results.is_empty() {
        turn.messages.push(Message::Tool { results });
    }
    Some(count)
}

/// Record one exchange, including tool follow-ups, with a bound on provider calls.
async fn record_exchange(
    client: &ChatClient,
    turn: &mut ChatRequest,
    log: &mut Vec<Value>,
) -> bool {
    for _ in 0..3 {
        match record_turn(client, turn, log).await {
            Some(0) => return true,
            Some(_) => (),
            None => return false,
        }
    }
    false
}

/// Manual recorder for the GLM conformance captures. With `GLM_RECORD_DIR` set it
/// runs two tool conversations through a recording proxy and writes the raw
/// requests, responses and decoded turns for review before they become fixtures.
#[tokio::test]
#[ignore = "manual recording: requires GLM_API_KEY, GLM_URL and GLM_RECORD_DIR"]
async fn record_glm_tool_conversations() {
    let key = std::env::var("GLM_API_KEY").expect("GLM_API_KEY is required for recording");
    let url = coding_url();
    let dir = PathBuf::from(std::env::var("GLM_RECORD_DIR").expect("GLM_RECORD_DIR"));
    std::fs::create_dir_all(&dir).unwrap();
    let proxy = recording_proxy(format!("{url}/chat/completions"), dir.clone());
    let catalog = Catalog::bundled().unwrap();
    let info = catalog.provider("z").unwrap().clone();
    let client = ChatClient::new(
        reqwest::Client::builder().no_proxy().build().unwrap(),
        Provider::new(info, Credentials::ApiKey(key), Some(&proxy)).unwrap(),
    );
    let model = client.provider().info().default_model.as_deref().unwrap();

    let mut log = Vec::new();
    let mut tools = operations_tools();
    let mut parallel = ChatRequest::new(
        model,
        vec![Message::user(
            "Look up orders A-17 and B-42 and tell me each status in one line. Request both lookups at once.",
        )],
    );
    parallel.tools.push(tools.remove(0));
    parallel.options.thinking = Some(Thinking::Disabled);
    parallel.options.max_output_tokens = Some(400);
    let parallel_complete = record_exchange(&client, &mut parallel, &mut log).await;

    let mut conversation = ChatRequest::new(
        model,
        vec![
            Message::System {
                text: "You are an operations assistant. Use the tools for facts and keep every answer to one sentence.".into(),
            },
            Message::user("Look up the current status of order A-17."),
        ],
    );
    conversation.tools = operations_tools();
    conversation.options.thinking = Some(Thinking::Enabled {
        budget_tokens: None,
    });
    conversation.options.max_output_tokens = Some(800);
    let start = log.len();
    let mut complete =
        parallel_complete && record_exchange(&client, &mut conversation, &mut log).await;
    for prompt in [
        "Now convert 100 EUR to USD using the currency tool.",
        "Now use the tracking tool to tell me where package T-900 is.",
        "Summarize everything you found in one sentence.",
    ] {
        if !complete {
            break;
        }
        conversation.messages.push(Message::user(prompt));
        log.last_mut().unwrap()["user"] = json!(prompt);
        complete = record_exchange(&client, &mut conversation, &mut log).await;
    }
    std::fs::write(
        dir.join("turns.json"),
        serde_json::to_string_pretty(&json!({
            "parallel": &log[..start],
            "conversation": &log[start..],
        }))
        .unwrap(),
    )
    .unwrap();
    assert!(
        complete,
        "the capture stopped before the full conversation completed"
    );
    assert!(
        log[..start].iter().any(|entry| entry["results"]
            .as_array()
            .is_some_and(|calls| calls.len() > 1)),
        "GLM returned no parallel calls"
    );
}
