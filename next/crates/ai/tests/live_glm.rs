//! Opt-in checks against the Z.ai coding endpoint. Credentials stay in the environment.

use futures_util::StreamExt;
use opencompany_ai::*;
use serde_json::json;

fn client() -> ChatClient {
    let key = std::env::var("GLM_API_KEY").expect("GLM_API_KEY is required for ignored live tests");
    let catalog = Catalog::bundled().unwrap();
    let info = catalog.provider("z").unwrap().clone();
    let expected = info.default_url.as_deref().unwrap().trim_end_matches('/');
    let url = std::env::var("GLM_URL").ok();
    // Prevent accidental reuse of a coding-plan key on a different configured host.
    let url = url
        .as_deref()
        .filter(|url| url.trim_end_matches('/') == expected);
    ChatClient::new(
        reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .unwrap(),
        Provider::new(info, Credentials::ApiKey(key), url).unwrap(),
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
    let mut stream = client.stream(&turn).await.unwrap();
    let mut collected = ResponseCollector::default();
    while let Some(event) = stream.next().await {
        collected.push(&event.unwrap());
    }
    let response = collected.complete().unwrap();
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
