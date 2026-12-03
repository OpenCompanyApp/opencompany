//! PHP parity fixtures recorded by `tests/Feature/Conformance/AiParityConformanceTest.php`:
//! the cost ledger and the prompt-cache decoration. The crate must reproduce the PHP
//! values exactly so ledger rows stay comparable across the cutover.

mod support;

use opencompany_ai::*;
use serde_json::{Value, json};

const FIXTURES: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../../tests/conformance/ai/php-parity"
);

fn fixture(name: &str) -> Value {
    let path = format!("{FIXTURES}/{name}.json");
    let body = std::fs::read_to_string(&path).unwrap_or_else(|error| panic!("{path}: {error}"));
    serde_json::from_str(&body).expect("parity fixture is JSON")
}

/// Estimate USD exactly as recorded from PHP's CostCalculator for every catalog
/// provider name, every listed model and unknown IDs, over usage vectors that
/// include cache reads, cache writes and rounding ties.
#[test]
fn cost_estimates_match_the_php_ledger() {
    let document = fixture("costs");
    let catalog = Catalog::bundled().unwrap();
    let usages: Vec<(String, Usage)> = document["usages"]
        .as_object()
        .expect("usage vectors")
        .iter()
        .map(|(label, tokens)| {
            let values: Vec<u64> = tokens
                .as_array()
                .expect("token counts")
                .iter()
                .map(|value| value.as_u64().expect("token count"))
                .collect();
            let [input, output, cache_write, cache_read, reasoning] = values[..] else {
                panic!("usage vector {label} needs five token counts");
            };
            (
                label.clone(),
                Usage {
                    input,
                    output,
                    reasoning,
                    cache_read,
                    cache_write,
                },
            )
        })
        .collect();
    let models = document["models"].as_array().expect("model rows");
    assert!(
        models.len() > 100,
        "the matrix must cover every catalog model"
    );
    let mut failures = Vec::new();
    for row in models {
        let name = row["provider"].as_str().expect("provider");
        let info = catalog
            .provider(name)
            .unwrap_or_else(|| panic!("catalog provider {name}"));
        assert_eq!(info.id, row["canonical"], "canonical id of {name}");
        let model_id = row["model"].as_str().expect("model");
        // PHP prices the model ID exactly as stored; alias model upgrades are a
        // separate runtime decision and are not part of the ledger arithmetic.
        let model = info.model(model_id);
        assert_eq!(model.status, row["status"], "{name}/{model_id} status");
        match (&model.pricing, row["pricing"].as_object()) {
            (None, None) => {}
            (Some(pricing), Some(recorded)) => {
                for (field, actual) in [
                    ("input_usd_per_million", pricing.input_usd_per_million),
                    ("output_usd_per_million", pricing.output_usd_per_million),
                    (
                        "cache_read_usd_per_million",
                        pricing.cache_read_usd_per_million,
                    ),
                    (
                        "cache_write_usd_per_million",
                        pricing.cache_write_usd_per_million,
                    ),
                ] {
                    let expected = recorded[field].as_f64();
                    if actual != expected {
                        failures.push(format!(
                            "{name}/{model_id} pricing {field}: Rust {actual:?}, PHP {expected:?}"
                        ));
                    }
                }
                if pricing.kind != recorded["kind"] {
                    failures.push(format!("{name}/{model_id} kind differs"));
                }
            }
            (rust, php) => failures.push(format!(
                "{name}/{model_id} pricing presence: Rust {}, PHP {}",
                rust.is_some(),
                php.is_some()
            )),
        }
        for (label, usage) in &usages {
            let actual = model
                .pricing
                .as_ref()
                .and_then(|pricing| pricing.estimate(*usage));
            let expected = row["estimates"][label].as_f64();
            if actual != expected {
                failures.push(format!(
                    "{name}/{model_id} {label}: Rust estimate {actual:?}, PHP {expected:?}"
                ));
            }
        }
    }
    assert!(
        failures.is_empty(),
        "{} ledger mismatches:\n{}",
        failures.len(),
        failures.join("\n")
    );
}

/// Collect every value stored under `key` anywhere in a JSON document.
fn markers<'a>(value: &'a Value, key: &str, found: &mut Vec<&'a Value>) {
    match value {
        Value::Object(fields) => {
            for (name, inner) in fields {
                if name == key {
                    found.push(inner);
                }
                markers(inner, key, found);
            }
        }
        Value::Array(items) => items.iter().for_each(|item| markers(item, key, found)),
        _ => (),
    }
}

/// A reply each wire format accepts, so the request body can be captured.
fn reply(format: ApiFormat) -> support::Reply {
    let (kind, body) = match format {
        ApiFormat::ChatCompletions => (
            "application/json",
            r#"{"id":"parity","choices":[{"index":0,"message":{"role":"assistant","content":"ok"},"finish_reason":"stop"}]}"#,
        ),
        ApiFormat::Anthropic => (
            "application/json",
            r#"{"id":"msg_parity","type":"message","content":[{"type":"text","text":"ok"}],"stop_reason":"end_turn","usage":{"input_tokens":1,"output_tokens":1}}"#,
        ),
        ApiFormat::Gemini => (
            "application/json",
            r#"{"candidates":[{"content":{"parts":[{"text":"ok"}]},"finishReason":"STOP"}]}"#,
        ),
        ApiFormat::Ollama => (
            "application/json",
            r#"{"model":"parity","message":{"role":"assistant","content":"ok"},"done":true}"#,
        ),
        ApiFormat::Responses => (
            "text/event-stream",
            "data: {\"type\":\"response.completed\",\"response\":{\"id\":\"resp_parity\",\"status\":\"completed\",\"output\":[]}}\n\n",
        ),
        // The catalog only uses Cohere for reranking, which has no chat request.
        ApiFormat::Cohere => return support::Reply::ok("application/json", "{}".into()),
    };
    support::Reply::ok(kind, body.into())
}

fn system_message(call: &Value) -> Option<&str> {
    call["instructions"]
        .as_str()
        .filter(|text| !text.is_empty())
}

/// Check the recorded gateway's policy and settings against live Rust encoding.
/// The fixture also pins effective block positions for the known PHP placement defect.
#[tokio::test]
async fn prompt_cache_decoration_matches_php() {
    let document = fixture("cache-policy");
    let catalog = Catalog::bundled().unwrap();

    for provider in document["providers"].as_array().expect("providers") {
        let name = provider["name"].as_str().expect("registration name");
        let info = catalog
            .provider(name)
            .unwrap_or_else(|| panic!("registration name {name}"));
        assert_eq!(info.id, provider["canonical"], "canonical id of {name}");
        match (
            &info.cache_options.cache_control,
            provider["options"].get("cache_control"),
        ) {
            (None, None) => {}
            (Some(actual), Some(recorded)) => {
                assert_eq!(actual, recorded, "cache options of {name}");
            }
            (actual, recorded) => {
                panic!("cache options of {name}: Rust {actual:?}, PHP {recorded:?}")
            }
        }
    }

    let turns = document["turns"].as_array().expect("turns");
    assert!(
        turns.len() >= 10,
        "the turn set must cover prompts, tools and long histories"
    );
    for turn in turns {
        let label = turn["name"].as_str().expect("turn name");
        let history = turn["messages"].as_u64().expect("history length") as usize;
        for (id, call) in turn["gateway"].as_object().expect("gateway calls") {
            let info = catalog
                .provider(id)
                .unwrap_or_else(|| panic!("provider {id}"));
            let format = info.api_format;
            // Cohere is registered for reranking only; the PHP text call fails.
            if format == ApiFormat::Cohere {
                continue;
            }
            // Rebuild the turn from what PHP handed the inner gateway.
            let mut messages = Vec::new();
            if let Some(text) = system_message(call) {
                messages.push(Message::System {
                    text: text.to_owned(),
                });
            }
            for index in 1..=history {
                messages.push(if index % 2 == 1 {
                    Message::user(format!("Turn {index}"))
                } else {
                    Message::Assistant {
                        content: vec![AssistantPart::Text {
                            text: format!("Reply {index}"),
                            signature: None,
                        }],
                    }
                });
            }
            let model = info.default_model.clone().unwrap_or_default();
            let mut request = ChatRequest::new(model, messages);
            if info.cache_options.cache_control.is_some() {
                request.options.cache.conversation_prefix =
                    turn["expected_fix"]["conversation_prefix"]
                        .as_u64()
                        .expect("fixed stable prefix") as usize;
            }
            request.options.temperature = call["temperature"].as_f64();
            request.options.top_p = call["top_p"].as_f64();
            if turn["tools"].as_bool().unwrap_or(false) {
                request.tools.push(ToolDefinition {
                    name: "weather".into(),
                    description: "Current weather for a city".into(),
                    parameters: json!({"type":"object","properties":{"city":{"type":"string"}}}),
                });
            }
            if let Some(max) = call["max_tokens"].as_u64() {
                request.options.max_output_tokens = Some(u32::try_from(max).expect("max tokens"));
            }
            if let Some(thinking) = call["provider_options"].get("thinking") {
                request.options.thinking =
                    Some(match thinking["type"].as_str().unwrap_or_default() {
                        "enabled" => Thinking::Enabled {
                            budget_tokens: thinking["budget_tokens"]
                                .as_u64()
                                .map(|budget| u32::try_from(budget).expect("budget")),
                        },
                        "disabled" => Thinking::Disabled,
                        other => panic!("{label}/{id}: unsupported PHP thinking type {other}"),
                    });
            }

            let (endpoint, captured) = support::server(reply(format));
            support::client(id, &endpoint)
                .generate(&request)
                .await
                .unwrap_or_else(|error| panic!("{label}/{id}: {error:?}"));
            let body = support::body(&captured.join().unwrap());
            let case = format!("{label}/{id}");

            let options = &call["provider_options"];
            let mut found = Vec::new();
            markers(&body, "cache_control", &mut found);
            if let Some(control) = &info.cache_options.cache_control {
                assert_eq!(
                    options.get("cache_control"),
                    Some(control),
                    "{case}: PHP gateway option"
                );
                assert_eq!(
                    turn["anthropic_wire"].get("cache_control"),
                    Some(control),
                    "{case}: original PHP top-level placement",
                );
                let paths = turn["expected_fix"]["anthropic_breakpoints"]
                    .as_array()
                    .expect("fixed marker paths");
                assert_eq!(found.len(), paths.len(), "{case}: number of markers");
                for path in paths {
                    let path = path.as_str().expect("marker JSON Pointer");
                    assert_eq!(body.pointer(path), Some(control), "{case}: {path}");
                }
            } else {
                // MiniMax shares PHP's driver and received the catalog option by
                // accident. Rust requires capability on the actual provider/model.
                assert!(found.is_empty(), "{case}: provider has no cache support");
            }
            assert!(
                body.get("cache_control").is_none(),
                "{case}: no top-level marker"
            );

            // The system text is what the PHP gateway produced from the bag and fallback.
            let system = system_message(call);
            match format {
                ApiFormat::ChatCompletions | ApiFormat::Ollama => {
                    let first = &body["messages"][0];
                    match system {
                        Some(text) => assert!(
                            first["role"] == "system" && first["content"] == text,
                            "{case}: system message {}",
                            first
                        ),
                        None => assert!(
                            first["role"] != "system",
                            "{case}: unexpected system message"
                        ),
                    }
                }
                ApiFormat::Responses => assert_eq!(
                    body["instructions"].as_str(),
                    Some(system.unwrap_or("You are a helpful assistant.")),
                    "{case}: Responses instructions"
                ),
                ApiFormat::Anthropic => assert_eq!(
                    body["system"][0]["text"].as_str(),
                    system,
                    "{case}: system block"
                ),
                ApiFormat::Gemini => assert_eq!(
                    body["systemInstruction"]["parts"][0]["text"].as_str(),
                    system,
                    "{case}: systemInstruction"
                ),
                ApiFormat::Cohere => unreachable!("skipped above"),
            }
            // Only Anthropic requires a default in the request. Rust uses the
            // configured model limit, while other codecs can omit the field.
            let expected_max = match format {
                ApiFormat::Anthropic => {
                    Some(u64::from(request.options.max_output_tokens.unwrap_or_else(
                        || info.model(&request.model).max_output_tokens,
                    )))
                }
                ApiFormat::Responses => None,
                _ => call["max_tokens"].as_u64(),
            };
            let actual_max = match format {
                ApiFormat::ChatCompletions => body
                    .get("max_tokens")
                    .or_else(|| body.get("max_completion_tokens")),
                ApiFormat::Anthropic => body.get("max_tokens"),
                ApiFormat::Gemini => body["generationConfig"].get("maxOutputTokens"),
                ApiFormat::Ollama => body["options"].get("num_predict"),
                ApiFormat::Responses => None,
                ApiFormat::Cohere => unreachable!("skipped above"),
            };
            assert_eq!(
                actual_max.and_then(Value::as_u64),
                expected_max,
                "{case}: max tokens"
            );
            let (temperature, top_p) = match format {
                ApiFormat::ChatCompletions | ApiFormat::Anthropic => {
                    (&body["temperature"], &body["top_p"])
                }
                ApiFormat::Gemini => (
                    &body["generationConfig"]["temperature"],
                    &body["generationConfig"]["topP"],
                ),
                ApiFormat::Ollama => (&body["options"]["temperature"], &body["options"]["top_p"]),
                ApiFormat::Responses => (&Value::Null, &Value::Null),
                ApiFormat::Cohere => unreachable!("skipped above"),
            };
            let supports_sampling = format != ApiFormat::Responses;
            assert_eq!(
                temperature.as_f64(),
                call["temperature"].as_f64().filter(|_| supports_sampling),
                "{case}: temperature"
            );
            assert_eq!(
                top_p.as_f64(),
                call["top_p"].as_f64().filter(|_| supports_sampling),
                "{case}: top_p"
            );
            if format == ApiFormat::Anthropic {
                assert_eq!(
                    body.get("thinking"),
                    options.get("thinking"),
                    "{case}: thinking option"
                );
            }
        }
    }
}
