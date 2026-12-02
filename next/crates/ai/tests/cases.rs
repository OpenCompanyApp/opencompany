//! Table-driven wire conformance cases. Every JSON file under `cases/` in a format
//! directory (`tests/conformance/ai/<format>/cases/`) holds one case or a `cases`
//! array with shared defaults. Each case is replayed through the real HTTP entry
//! points, so framing, credentials, error classification and request encoding are
//! all exercised. The fixture layout is documented in `tests/conformance/ai/README.md`.

mod support;

use httpdate::parse_http_date;
use opencompany_ai::*;
use serde_json::{Value, json};
use std::path::Path;
use std::time::{Duration, SystemTime};

const FIXTURES: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../../tests/conformance/ai");
const FORMATS: [&str; 5] = ["chat", "responses", "anthropic", "gemini", "ollama"];

/// One replayed case. Missing expectations are not checked, so a case can pin a
/// single behaviour (such as a stop reason) without transcribing every event.
struct Case<'a> {
    name: String,
    dir: &'a Path,
    value: Value,
}

impl Case<'_> {
    fn text(&self, key: &str) -> Option<&str> {
        self.value[key].as_str()
    }

    /// The request to send: the case's `turn` object with the model filled in.
    /// A case without a turn sends one plain user message.
    fn turn(&self) -> ChatRequest {
        let mut turn = self.value.get("turn").cloned().unwrap_or_else(|| json!({}));
        turn["model"] = json!(self.text("model").unwrap_or("test-model"));
        if turn["messages"].is_null() {
            turn["messages"] = json!([Message::user("fixture")]);
        }
        // Cases omit empty tools and options; the request type requires both.
        if turn["tools"].is_null() {
            turn["tools"] = json!([]);
        }
        if turn["options"].is_null() {
            turn["options"] = json!({});
        }
        if turn["options"]["cache"].is_null() {
            turn["options"]["cache"] = json!(CachePolicy::default());
        }
        serde_json::from_value(turn).unwrap_or_else(|error| panic!("{}: {error}", self.name))
    }

    fn client(&self, endpoint: &str) -> ChatClient {
        support::client(
            self.text("provider").expect("case provider"),
            &format!("{endpoint}{}", self.text("base").unwrap_or_default()),
        )
    }
}

/// Every JSON file expands into its cases. Suite-level keys other than `cases`
/// are defaults that apply where a case has no value of its own.
fn load(dir: &Path) -> Vec<(String, Value)> {
    let mut files: Vec<_> = std::fs::read_dir(dir.join("cases"))
        .expect("cases directory")
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "json"))
        .collect();
    files.sort();
    let mut cases = Vec::new();
    for file in files {
        let body = std::fs::read_to_string(&file).expect("case file");
        let value: Value = serde_json::from_str(&body)
            .unwrap_or_else(|error| panic!("{}: {error}", file.display()));
        let stem = file.file_stem().unwrap().to_string_lossy();
        let Some(list) = value.get("cases").and_then(Value::as_array) else {
            cases.push((stem.into_owned(), value));
            continue;
        };
        let defaults: serde_json::Map<String, Value> = value
            .as_object()
            .expect("suite object")
            .iter()
            .filter(|(key, _)| key.as_str() != "cases")
            .map(|(key, value)| (key.clone(), value.clone()))
            .collect();
        for (index, case) in list.iter().enumerate() {
            let mut merged = defaults.clone();
            merged.extend(case.as_object().expect("case object").clone());
            let name = case["name"]
                .as_str()
                .map_or(index.to_string(), str::to_owned);
            cases.push((format!("{stem}/{name}"), Value::Object(merged)));
        }
    }
    cases
}

/// Build the canned HTTP reply. Three body forms keep fixtures readable:
/// `body` as a raw string for exact framing, `body` as JSON for error envelopes,
/// `lines` as a list of stream frames, or `file` for a sidecar wire capture.
/// A `lines` entry that is an object becomes a `data:` frame (or a bare NDJSON
/// row); a string is emitted verbatim, so comments and `[DONE]` stay literal.
fn reply(dir: &Path, name: &str, spec: &Value) -> support::Reply {
    let ndjson = dir.file_name().is_some_and(|part| part == "ollama");
    let wire = |value: &Value| value.to_string();
    let body = match (&spec["file"], &spec["lines"], &spec["body"]) {
        (Value::String(file), _, _) => std::fs::read_to_string(dir.join(file))
            .unwrap_or_else(|error| panic!("{name} {}: {error}", file)),
        (_, Value::Array(lines), _) => lines
            .iter()
            .map(|line| match line {
                Value::String(raw) if ndjson => format!("{raw}\n"),
                Value::String(raw) => format!("{raw}\n\n"),
                value if ndjson => format!("{}\n", wire(value)),
                value => format!("data: {}\n\n", wire(value)),
            })
            .collect(),
        (_, _, value) if value.is_object() => wire(value),
        (_, _, value) => value.as_str().unwrap_or_default().to_owned(),
    };
    support::Reply {
        status: spec["status"].as_str().unwrap_or("200 OK").to_owned(),
        kind: spec["content_type"]
            .as_str()
            .unwrap_or(if ndjson {
                "application/x-ndjson"
            } else {
                "text/event-stream"
            })
            .to_owned(),
        headers: spec["headers"].as_str().unwrap_or_default().to_owned(),
        body,
    }
}

/// A provider failure decomposed into the values fixtures assert.
fn classify(error: &AiError) -> (&'static str, Option<u16>, Option<Duration>) {
    match error {
        AiError::BudgetDenied => ("budget_denied", None, None),
        AiError::RateLimited { retry_after } => ("rate_limited", None, *retry_after),
        AiError::Overloaded { retry_after } => ("overloaded", None, *retry_after),
        AiError::Auth => ("auth", None, None),
        AiError::InsufficientCredits => ("insufficient_credits", None, None),
        AiError::ContentFilter => ("content_filter", None, None),
        AiError::ContextLength => ("context_length", None, None),
        AiError::InvalidRequest(_) => ("invalid_request", None, None),
        AiError::Network => ("network", None, None),
        AiError::Timeout => ("timeout", None, None),
        AiError::Interrupted => ("interrupted", None, None),
        AiError::Protocol(_) => ("protocol", None, None),
        AiError::Http(status) => ("http", Some(status.as_u16()), None),
    }
}

/// Compare an observed failure with `expect.error`: a kind string, or an object
/// with `kind`, optional `status` and optional `retry_after`.
fn check_error(name: &str, expected: &Value, failures: &mut Vec<String>, error: Option<&AiError>) {
    let Some(error) = error else {
        failures.push(format!("{name}: expected an error, the request succeeded"));
        return;
    };
    let (kind, status, advised) = classify(error);
    let want = expected
        .as_str()
        .unwrap_or_else(|| expected["kind"].as_str().unwrap_or_default());
    if kind != want {
        failures.push(format!(
            "{name}: error kind {kind:?}, expected {want:?} ({error:?})"
        ));
        return;
    }
    if let Some(expected_status) = expected["status"].as_u64()
        && Some(expected_status as u16) != status
    {
        failures.push(format!(
            "{name}: HTTP status {status:?}, expected {expected_status}"
        ));
    }
    let expected_retry = &expected["retry_after"];
    if expected_retry.is_null() {
        if advised.is_some() {
            failures.push(format!("{name}: unexpected retry-after {advised:?}"));
        }
    } else if let Some(seconds) = expected_retry["seconds"].as_u64() {
        if advised != Some(Duration::from_secs(seconds)) {
            failures.push(format!(
                "{name}: retry-after {advised:?}, expected {seconds}s"
            ));
        }
    } else if let Some(millis) = expected_retry["millis"].as_u64() {
        if advised != Some(Duration::from_millis(millis)) {
            failures.push(format!(
                "{name}: retry-after {advised:?}, expected {millis}ms"
            ));
        }
    } else if let Some(date) = expected_retry["http_date"].as_str() {
        // The fixture carries an absolute date, so the advised wait shrinks with
        // wall time; only the remaining distance from now can be asserted.
        let remaining = parse_http_date(date)
            .expect("valid HTTP-date in fixture")
            .duration_since(SystemTime::now())
            .unwrap_or_default();
        if advised.is_none_or(|actual| actual.abs_diff(remaining) > Duration::from_secs(2)) {
            failures.push(format!(
                "{name}: retry-after {advised:?}, about {remaining:?} remaining"
            ));
        }
    } else {
        panic!("{name}: unsupported retry_after expectation {expected_retry}");
    }
}

/// Check a captured request against an exact JSON `request` body, a
/// `request_path` and `request_headers` substrings of the raw head.
fn check_request(name: &str, expect: &Value, failures: &mut Vec<String>, request: &str) {
    if let Some(expected) = expect.get("request").filter(|value| !value.is_null()) {
        let actual = support::body(request);
        if actual != *expected {
            failures.push(format!(
                "{name}: request body\n  actual   {actual}\n  expected {expected}"
            ));
        }
    }
    if let Some(expected) = expect["request_path"].as_str() {
        let actual = support::path(request);
        if actual != expected {
            failures.push(format!(
                "{name}: request path {actual:?}, expected {expected:?}"
            ));
        }
    }
    if let Some(headers) = expect["request_headers"].as_array() {
        for header in headers {
            let header = header.as_str().expect("request header substring");
            if !request
                .to_ascii_lowercase()
                .contains(&header.to_ascii_lowercase())
            {
                failures.push(format!(
                    "{name}: request lacks {header:?}\n{}",
                    request.split("\r\n\r\n").next().unwrap_or_default()
                ));
            }
        }
    }
}

fn compare(name: &str, failures: &mut Vec<String>, what: &str, actual: &Value, expected: &Value) {
    if actual != expected {
        failures.push(format!(
            "{name}: {what}\n  actual   {actual}\n  expected {expected}"
        ));
    }
}

/// The reply collected from a complete event stream, for `expect.response`.
fn collected(events: &[Event]) -> Value {
    let mut collected = ResponseCollector::default();
    for event in events {
        collected.push(event);
    }
    json!(collected.complete().expect("stream ended in a stop event"))
}

/// Apply a turn's expectations to the events it produced.
fn check_events(
    name: &str,
    expect: &Value,
    failures: &mut Vec<String>,
    events: &[Event],
    error: Option<&AiError>,
) {
    if let Some(expected) = expect.get("before_error").filter(|value| !value.is_null()) {
        compare(
            name,
            failures,
            "events before the error",
            &json!(events),
            expected,
        );
    }
    if expect.get("error").is_some_and(|value| !value.is_null()) {
        check_error(name, &expect["error"], failures, error);
        return;
    }
    if let Some(error) = error {
        failures.push(format!("{name}: unexpected error {error:?}"));
        return;
    }
    if let Some(expected) = expect.get("events").filter(|value| !value.is_null()) {
        compare(name, failures, "events", &json!(events), expected);
    }
    if let Some(expected) = expect.get("stop").filter(|value| !value.is_null()) {
        let stop = events.iter().rev().find_map(|event| match event {
            Event::Stop { reason } => Some(json!(reason)),
            _ => None,
        });
        if stop.as_ref().is_none_or(|reason| reason != expected) {
            failures.push(format!("{name}: stop {stop:?}, expected {expected}"));
        }
    }
    if let Some(expected) = expect.get("response").filter(|value| !value.is_null()) {
        compare(name, failures, "response", &collected(events), expected);
    }
}

/// Replay one single-request case through the public client.
async fn run_single(case: &Case<'_>, failures: &mut Vec<String>) {
    let reply = reply(case.dir, &case.name, &case.value["reply"]);
    let (endpoint, request) = support::server(reply);
    let client = case.client(&endpoint);
    let turn = case.turn();
    let expect = &case.value["expect"];
    if case.text("call") == Some("generate") {
        // A collected call reports failures without partial events.
        match client.generate(&turn).await {
            Ok(response) => {
                if expect.get("error").is_some_and(|value| !value.is_null()) {
                    failures.push(format!(
                        "{}: expected an error, the request succeeded",
                        case.name
                    ));
                }
                if let Some(expected) = expect.get("response").filter(|value| !value.is_null()) {
                    compare(&case.name, failures, "response", &json!(response), expected);
                }
                if expect.get("events").is_some_and(|value| !value.is_null()) {
                    failures.push(format!(
                        "{}: generate() has no event stream; use call=stream",
                        case.name
                    ));
                }
            }
            Err(error) => check_error(&case.name, &expect["error"], failures, Some(&error)),
        }
    } else {
        let (events, error) = support::drain(client.stream(&turn).await).await;
        check_events(&case.name, expect, failures, &events, error.as_ref());
    }
    check_request(&case.name, expect, failures, &request.join().unwrap());
}

/// Replay a multi-turn conversation. Each turn sends the accumulated history,
/// then appends the collected assistant reply, optional `results` and `user` text.
/// With `"stream": true` every turn streams and its expectations apply to the events.
async fn run_conversation(case: &Case<'_>, failures: &mut Vec<String>) {
    let turns = case.value["turns"].as_array().expect("conversation turns");
    let replies: Vec<_> = turns
        .iter()
        .map(|turn| reply(case.dir, &case.name, &turn["reply"]))
        .collect();
    let (endpoint, requests) = support::sequence(replies);
    let client = case.client(&endpoint);
    let mut turn = case.turn();
    let streamed = case.value["stream"].as_bool().unwrap_or(false);
    for (index, spec) in turns.iter().enumerate() {
        let name = format!("{} turn {index}", case.name);
        let expect = &spec["expect"];
        let response = if streamed {
            let (events, error) = support::drain(client.stream(&turn).await).await;
            check_events(&name, expect, failures, &events, error.as_ref());
            error.is_none().then(|| {
                let mut collected = ResponseCollector::default();
                for event in &events {
                    collected.push(event);
                }
                collected.complete().expect("stream ended in a stop event")
            })
        } else {
            match client.generate(&turn).await {
                Ok(response) => {
                    if expect.get("error").is_some_and(|value| !value.is_null()) {
                        failures.push(format!("{name}: expected an error, the turn succeeded"));
                    }
                    if let Some(expected) = expect.get("response").filter(|value| !value.is_null())
                    {
                        compare(&name, failures, "response", &json!(response), expected);
                    }
                    Some(response)
                }
                Err(error) => {
                    check_error(&name, &expect["error"], failures, Some(&error));
                    None
                }
            }
        };
        // Turn-level expectations extend the conversation-level ones.
        let mut merged = case.value["expect"]
            .as_object()
            .cloned()
            .unwrap_or_default();
        merged.extend(expect.as_object().cloned().unwrap_or_default());
        check_request(
            &name,
            &Value::Object(merged),
            failures,
            &requests.recv().unwrap(),
        );
        let Some(response) = response else {
            // A failed turn has no history to continue from.
            break;
        };
        let results: Vec<ToolResult> = spec["results"]
            .as_array()
            .map(|results| {
                results
                    .iter()
                    .cloned()
                    .map(|value| serde_json::from_value(value).expect("tool result"))
                    .collect()
            })
            .unwrap_or_default();
        // An assistant turn is replayed only when a tool result or later
        // input follows it; the case can force it with `assistant: true`.
        if spec["assistant"]
            .as_bool()
            .unwrap_or(!results.is_empty() || spec["user"].is_string())
        {
            turn.messages.push(Message::Assistant {
                content: response.content,
            });
        }
        if !results.is_empty() {
            turn.messages.push(Message::Tool { results });
        }
        if let Some(user) = spec["user"].as_str() {
            turn.messages.push(Message::user(user));
        }
    }
}

#[tokio::test]
async fn table_driven_wire_cases() {
    let mut failures = Vec::new();
    let mut count = 0;
    for format in FORMATS {
        let dir = Path::new(FIXTURES).join(format);
        for (name, value) in load(&dir) {
            count += 1;
            let case = Case {
                name: format!("{format}/{name}"),
                dir: &dir,
                value,
            };
            if case.text("call") == Some("conversation") {
                run_conversation(&case, &mut failures).await;
            } else {
                run_single(&case, &mut failures).await;
            }
        }
    }
    assert!(count > 0, "no cases found under {FIXTURES}");
    assert!(
        failures.is_empty(),
        "{} of {count} cases failed:\n\n{}",
        failures.len(),
        failures.join("\n\n")
    );
}

/// Front proxies can rate-limit and overload any format before its decoder runs.
#[tokio::test]
async fn retry_headers_work_for_every_wire_format() {
    let dir = Path::new(FIXTURES);
    let suite: Value =
        serde_json::from_str(&std::fs::read_to_string(dir.join("http-retry.json")).unwrap())
            .unwrap();
    let mut failures = Vec::new();
    for format in FORMATS {
        let wire_dir = dir.join(format);
        for value in suite["cases"].as_array().unwrap() {
            let name = format!("{format}/{}", value["name"].as_str().unwrap());
            let mut value = value.clone();
            value["provider"] = suite["providers"][format].clone();
            let case = Case {
                name,
                dir: &wire_dir,
                value,
            };
            run_single(&case, &mut failures).await;
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n\n"));
}
