//! Exercise the real HTTP entry points against language-neutral replay fixtures.

mod support;

use opencompany_ai::*;
use serde_json::{Value, json};
use support::{Reply, transcript};

const FIXTURES: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../../tests/conformance/ai");

fn fixture(path: &str) -> String {
    std::fs::read_to_string(format!("{FIXTURES}/{path}")).expect(path)
}

#[tokio::test]
async fn wire_formats_match_transcripts_and_terminal_json() {
    // Network packet boundaries are independent of SSE frames and NDJSON records.
    for (provider, dir) in [
        ("openrouter", "chat"),
        ("codex", "responses"),
        ("anthropic", "anthropic"),
        ("gemini", "gemini"),
        ("ollama", "ollama"),
    ] {
        let wire = fixture(&format!("{dir}/stream.txt"));
        let expected = fixture(&format!("{dir}/expected.json"));
        let expected: Value = serde_json::from_str(&expected).unwrap();
        let kind = if dir == "ollama" {
            "application/x-ndjson"
        } else {
            "text/event-stream"
        };
        let (endpoint, request) = support::server(Reply::ok(kind, wire));
        let client = support::client(provider, &endpoint);
        let turn = ChatRequest::new("test-model", vec![Message::user("Forecast?")]);
        let events = transcript(client.stream(&turn).await.unwrap()).await;
        assert_eq!(json!(events), expected["events"], "{dir} streaming");
        let body = request.join().unwrap();
        assert!(body.contains("Forecast?"), "{dir}");

        let (endpoint, request) = support::server(Reply {
            headers: "x-request-id: http-fixture-id\r\n".into(),
            ..Reply::ok("application/json", fixture(&format!("{dir}/response.json")))
        });
        let response = support::client(provider, &endpoint)
            .generate(&turn)
            .await
            .unwrap();
        request.join().unwrap();
        assert_eq!(
            response.metadata.request_id.as_deref(),
            Some("http-fixture-id")
        );
        let mut expected = expected["response"].clone();
        expected["metadata"]["request_id"] = json!("http-fixture-id");
        assert_eq!(json!(response), expected, "{dir} JSON");
    }
}

#[tokio::test]
async fn recorded_glm_streams_keep_real_tool_calls_and_reasoning() {
    for label in ["glm-tool", "glm-reasoning"] {
        let wire = fixture(&format!("chat/{label}.sse"));
        let (endpoint, request) = support::server(Reply::ok("text/event-stream", wire));
        let client = support::client("z", &endpoint);
        let turn = ChatRequest::new("glm-5.1", vec![Message::user("fixture")]);
        let events = transcript(client.stream(&turn).await.unwrap()).await;
        request.join().unwrap();
        let mut response = ResponseCollector::default();
        for event in &events {
            response.push(event);
        }
        let response = response.complete().unwrap();
        let expected: Value =
            serde_json::from_str(&fixture(&format!("chat/{label}.json"))).unwrap();
        assert_eq!(json!(response), expected);
    }
}

#[tokio::test]
async fn signed_blocks_are_replayed_across_tool_turns_and_cache_stops_before_volatile_input() {
    for (provider, dir) in [
        ("anthropic", "anthropic"),
        ("gemini", "gemini"),
        ("codex", "responses"),
        ("openrouter", "chat"),
    ] {
        let expected: Value =
            serde_json::from_str(&fixture(&format!("{dir}/expected.json"))).unwrap();
        let response: ChatResponse = serde_json::from_value(expected["response"].clone()).unwrap();
        let call = response
            .content
            .iter()
            .find_map(|part| match part {
                AssistantPart::ToolCall { call } => Some(call.clone()),
                _ => None,
            })
            .unwrap();
        let (endpoint, request) = support::server(Reply::ok(
            "application/json",
            fixture(&format!("{dir}/response.json")),
        ));
        let mut turn = ChatRequest::new(
            "custom-model",
            vec![
                Message::System {
                    text: "Stable instructions".into(),
                },
                Message::System {
                    text: "Volatile instructions".into(),
                },
                Message::user("Stable input"),
                Message::Assistant {
                    content: response.content,
                },
                Message::Tool {
                    results: vec![ToolResult {
                        call_id: call.id,
                        name: call.name,
                        output: json!({"temperature":12}),
                        is_error: false,
                    }],
                },
                Message::user("Volatile input"),
            ],
        );
        turn.tools.push(ToolDefinition {
            name: "weather".into(),
            description: "Look up weather".into(),
            parameters: json!({"type":"object","properties":{}}),
        });
        turn.options.cache.system_prefix = Some(1);
        turn.options.cache.conversation_prefix = 3;
        support::client(provider, &endpoint)
            .generate(&turn)
            .await
            .unwrap();
        let request = request.join().unwrap();
        let body = support::body(&request);
        match dir {
            "anthropic" => {
                let cache = json!({"type":"ephemeral"});
                assert_eq!(body["system"][0]["cache_control"], cache);
                assert!(body["system"][1]["cache_control"].is_null());
                assert_eq!(body["tools"][0]["cache_control"], cache);
                assert_eq!(
                    body["messages"][1]["content"][0]["signature"],
                    "signed-fixture"
                );
                assert_eq!(body["messages"][1]["content"][1]["data"], "opaque-redacted");
                assert_eq!(body["messages"][2]["content"][0]["cache_control"], cache);
                assert!(body["messages"][2]["content"][1]["cache_control"].is_null());
                assert!(request.contains("x-api-key: local-test"));
            }
            "gemini" => {
                assert_eq!(
                    body["contents"][1]["parts"][0]["thoughtSignature"],
                    "gem-thought"
                );
                assert_eq!(
                    body["contents"][1]["parts"][1]["thoughtSignature"],
                    "gem-text"
                );
                assert_eq!(
                    body["contents"][1]["parts"][2]["thoughtSignature"],
                    "gem-call"
                );
                assert_eq!(
                    body["contents"][2]["parts"][0]["functionResponse"]["id"],
                    "gem_fixture"
                );
                assert!(request.contains("x-goog-api-key: local-test"));
            }
            "responses" => {
                assert_eq!(
                    body["instructions"],
                    "Stable instructions\n\nVolatile instructions"
                );
                assert_eq!(body["input"][1]["encrypted_content"], "opaque-fixture");
                assert_eq!(body["input"][4]["call_id"], "fc_fixture");
                assert_eq!(body["store"], false);
                assert_eq!(body["stream"], true);
                assert!(request.contains("chatgpt-account-id: fixture-account"));
            }
            "chat" => assert_eq!(
                body["messages"][3]["reasoning_details"][0]["format"],
                "example-v1"
            ),
            _ => unreachable!(),
        }
    }
}

#[tokio::test]
async fn embeddings_and_rerank_preserve_input_indexes() {
    for (provider, path, body) in [
        (
            "openai",
            "/embeddings",
            r#"{"data":[{"index":1,"embedding":[0.75]},{"index":0,"embedding":[0.25]}],"usage":{"prompt_tokens":12}}"#,
        ),
        (
            "gemini",
            "/models/embed:batchEmbedContents",
            r#"{"embeddings":[{"values":[0.25]},{"values":[0.75]}],"usageMetadata":{"promptTokenCount":12}}"#,
        ),
        (
            "ollama",
            "/api/embed",
            r#"{"embeddings":[[0.25],[0.75]],"prompt_eval_count":12}"#,
        ),
    ] {
        let (endpoint, request) = support::server(Reply::ok("application/json", body.into()));
        let result = support::client(provider, &endpoint)
            .embed("embed", &["first".into(), "second".into()], Some(1))
            .await
            .unwrap();
        assert_eq!(result.vectors, vec![vec![0.25], vec![0.75]]);
        assert_eq!(result.usage.input, 12);
        let request = request.join().unwrap();
        assert!(request.starts_with(&format!("POST {path} ")));
        let body = support::body(&request);
        if provider == "gemini" {
            assert_eq!(body["requests"][1]["outputDimensionality"], 1);
        } else {
            assert_eq!(body["dimensions"], 1);
        }
    }

    let (endpoint, request) = support::server(Reply::ok(
        "application/json",
        r#"{"results":[{"index":1,"relevance_score":0.95}]}"#.into(),
    ));
    let results = support::client("cohere", &endpoint)
        .rerank(
            "reranker",
            "search",
            &["first".into(), "second".into()],
            Some(1),
        )
        .await
        .unwrap();
    assert_eq!(
        results,
        vec![RankedDocument {
            index: 1,
            score: 0.95
        }]
    );
    let request = request.join().unwrap();
    assert!(request.starts_with("POST /rerank "));
    assert_eq!(support::body(&request)["top_n"], 1);
}

#[tokio::test]
async fn classify_errors_and_reject_truncated_or_malformed_tool_turns() {
    use futures_util::StreamExt;
    use std::time::Duration;

    let (endpoint, request) = support::server(Reply {
        status: "429 Too Many Requests".into(),
        kind: "application/json".into(),
        headers: "Retry-After: 6\r\n".into(),
        body: r#"{"error":{"message":"secret from provider","type":"rate_limit_error"}}"#.into(),
    });
    let turn = ChatRequest::new("test-model", vec![Message::user("fixture")]);
    let error = support::client("openai", &endpoint)
        .generate(&turn)
        .await
        .unwrap_err();
    request.join().unwrap();
    assert!(matches!(error, AiError::RateLimited { .. }));
    assert!(error.is_retryable());
    assert_eq!(error.retry_after(), Some(Duration::from_secs(6)));
    assert!(!format!("{error:?}").contains("secret"));

    for (body, classifier) in [
        (
            "data: {\"type\":\"error\",\"error\":{\"type\":\"overloaded_error\"}}\n\n",
            0,
        ),
        (
            "data: {\"type\":\"error\",\"error\":{\"message\":\"prompt is too long\",\"type\":\"invalid_request_error\"}}\n\n",
            1,
        ),
        (
            "data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"partial\"}}\n\n",
            2,
        ),
    ] {
        let (endpoint, request) = support::server(Reply::ok("text/event-stream", body.into()));
        let mut stream = support::client("anthropic", &endpoint)
            .stream(&turn)
            .await
            .unwrap();
        let error = loop {
            match stream.next().await.expect("stream must end in an error") {
                Ok(event) => assert!(!matches!(event, Event::Stop { .. })),
                Err(error) => break error,
            }
        };
        assert!(match classifier {
            0 => matches!(error, AiError::Overloaded { .. }),
            1 => matches!(error, AiError::ContextLength),
            _ => matches!(error, AiError::Interrupted),
        });
        assert!(stream.next().await.is_none());
        request.join().unwrap();
    }
}

#[test]
fn catalog_alias_unknown_model_and_cost_match_php() {
    let catalog = Catalog::bundled().unwrap();
    assert_eq!(catalog.providers().count(), 22);
    let (provider, model, info) = catalog.resolve(" GLM-CODING ", "glm-4.7").unwrap();
    assert_eq!((provider.id.as_str(), model.as_str()), ("z", "glm-5.1"));
    assert!(info.supports_streaming);
    let (_, model, info) = catalog.resolve("z", "glm-4.7").unwrap();
    assert_eq!(model, "glm-4.7");
    assert_eq!(info.status, "unknown");
    assert!(!info.supports_streaming);
    let provider = catalog.provider("anthropic").unwrap();
    assert_eq!(
        provider.model("future-model").context_window,
        provider.default_context_window
    );
    let usage = Usage {
        input: 200,
        output: 30,
        reasoning: 15,
        cache_read: 50,
        cache_write: 60,
    };
    let pricing = Pricing {
        input_usd_per_million: Some(3.0),
        output_usd_per_million: Some(15.0),
        cache_read_usd_per_million: Some(0.3),
        cache_write_usd_per_million: Some(3.75),
        kind: "paid".into(),
        source: None,
    };
    assert_eq!(pricing.estimate(usage), Some(0.00096));
}

#[tokio::test]
async fn native_ollama_merges_fragmented_tool_arguments_by_index() {
    // Older Ollama transports split function calls across records. Preserve both
    // object fields and the separately streamed string fragments for the same call.
    let wire = fixture("ollama/fragmented-tool.ndjson");
    let (endpoint, request) = support::server(Reply::ok("application/x-ndjson", wire));
    let client = support::client("ollama", &format!("{endpoint}/proxy/v1"));
    let turn = ChatRequest::new("test-model", vec![Message::user("fixture")]);
    let events = transcript(client.stream(&turn).await.unwrap()).await;
    assert!(request.join().unwrap().starts_with("POST /proxy/api/chat "));
    let mut response = ResponseCollector::default();
    for event in &events {
        response.push(event);
    }
    let expected: Value = serde_json::from_str(&fixture("ollama/fragmented-tool.json")).unwrap();
    assert_eq!(json!(response.complete().unwrap()), expected);
}

#[tokio::test]
async fn chat_reassembles_interleaved_calls_across_sse_lines() {
    // A CRLF-delimited SSE frame can contain several data lines. Tool arguments
    // are indexed independently and retain integer precision across the JSON boundary.
    let wire = concat!(
        "\u{feff}: keepalive\r\n\r\n",
        "data: {\"choices\":[{\"delta\":{\"tool_calls\":[\r\n",
        "data: {\"index\":0,\"id\":\"one\",\"function\":{\"name\":\"first\",\"arguments\":\"{\\\"id\\\":\"}},\r\n",
        "data: {\"index\":1,\"id\":\"two\",\"function\":{\"name\":\"second\",\"arguments\":\"{\\\"ok\\\":\"}}\r\n",
        "data: ]}}]}\r\n\r\n",
        "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":1,\"function\":{\"arguments\":\"true}\"}},{\"index\":0,\"function\":{\"arguments\":\"9007199254740993}\"}}]},\"finish_reason\":\"tool_calls\"}]}\r\n\r\n",
        "data: [DONE]\r\n\r\n",
    );
    let (endpoint, request) = support::server(Reply::ok("text/event-stream", wire.into()));
    let turn = ChatRequest::new("test-model", vec![Message::user("fixture")]);
    let response = support::client("openai", &endpoint)
        .generate(&turn)
        .await
        .unwrap();
    request.join().unwrap();
    let calls: Vec<_> = response
        .content
        .into_iter()
        .filter_map(|part| match part {
            AssistantPart::ToolCall { call } => Some(call),
            _ => None,
        })
        .collect();
    assert_eq!(calls.len(), 2);
    assert_eq!(calls[0].id, "one");
    assert_eq!(
        calls[0].arguments["id"].as_u64(),
        Some(9_007_199_254_740_993)
    );
    assert_eq!(calls[1].arguments["ok"], true);
}

#[tokio::test]
async fn truncated_arguments_cannot_be_used_as_tool_calls() {
    // Token limits are legitimate terminal replies. Incomplete JSON on a
    // tool-call terminal reply is a protocol failure instead.
    for (finish, successful) in [("length", true), ("tool_calls", false)] {
        let wire = format!(
            "data: {}\n\ndata: [DONE]\n\n",
            json!({"choices":[{"delta":{"tool_calls":[{"index":0,"id":"one","function":{"name":"first","arguments":"{\"id\":"}}]},"finish_reason":finish}]})
        );
        let (endpoint, request) = support::server(Reply::ok("text/event-stream", wire));
        let turn = ChatRequest::new("test-model", vec![Message::user("fixture")]);
        let result = support::client("openai", &endpoint).generate(&turn).await;
        request.join().unwrap();
        if successful {
            let response = result.unwrap();
            assert!(response.content.is_empty());
            assert_eq!(response.stop_reason, StopReason::MaxTokens);
        } else {
            assert!(matches!(result, Err(AiError::Protocol(_))));
        }
    }
}
