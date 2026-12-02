//! Exercise workspace model selection and budget callbacks at the HTTP boundary.

mod support;

use opencompany_ai::*;
use std::sync::{Arc, Mutex};
use support::Reply;

type Charges = Arc<Mutex<Vec<BudgetActual>>>;

struct Ledger {
    allow: bool,
    estimates: Mutex<Vec<BudgetEstimate>>,
    charges: Charges,
}

impl Ledger {
    fn new(allow: bool) -> Arc<Self> {
        Arc::new(Self {
            allow,
            estimates: Mutex::default(),
            charges: Charges::default(),
        })
    }
}

struct Reservation(Charges);

impl BudgetReservation for Reservation {
    fn after_request(self: Box<Self>, actual: BudgetActual) {
        self.0.lock().unwrap().push(actual);
    }
}

impl BudgetHook for Ledger {
    fn before_request(
        &self,
        estimate: &BudgetEstimate,
    ) -> Result<Box<dyn BudgetReservation>, BudgetDenied> {
        self.estimates.lock().unwrap().push(estimate.clone());
        if self.allow {
            Ok(Box::new(Reservation(self.charges.clone())))
        } else {
            Err(BudgetDenied)
        }
    }
}

#[test]
fn cheap_alias_prefers_workspace_override_and_resolves_provider_aliases() {
    let catalog = Catalog::bundled().unwrap();
    let (info, model, _) = catalog.resolve_cheap(" OpenAI ", None).unwrap();
    assert_eq!(Some(&model), info.cheap_model.as_ref());
    assert_ne!(Some(&model), info.default_model.as_ref());
    let (_, model, _) = catalog
        .resolve_cheap("openai", Some(" custom/model "))
        .unwrap();
    assert_eq!(model, "custom/model");
    let (info, model, _) = catalog.resolve_cheap("ollama", Some(" ")).unwrap();
    assert_eq!(Some(&model), info.default_model.as_ref());
    assert!(catalog.resolve_cheap("unknown", None).is_none());
}

#[tokio::test]
async fn refusal_prevents_http_and_creates_no_reservation() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let ledger = Ledger::new(false);
    let client = support::client(
        "openai",
        &format!("http://{}", listener.local_addr().unwrap()),
    )
    .with_budget_hook(ledger.clone());
    let turn = ChatRequest::new("gpt-4o", vec![Message::user("Forecast?")]);
    let result = client.generate(&turn).await;
    assert!(matches!(result, Err(AiError::BudgetDenied)));
    assert_eq!(
        listener.accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
    assert_eq!(ledger.estimates.lock().unwrap().len(), 1);
    assert!(ledger.charges.lock().unwrap().is_empty());
}

#[tokio::test]
async fn success_reports_provider_cost_and_dropped_stream_settles_without_usage() {
    let ledger = Ledger::new(true);
    let reply = r#"{"id":"fixture","choices":[{"index":0,"message":{"content":"Ready"},"finish_reason":"stop"}],"usage":{"prompt_tokens":12,"completion_tokens":2,"cost":0.012}}"#;
    let (endpoint, requests) = support::sequence(vec![
        Reply::ok("application/json", reply.into()),
        Reply::ok("text/event-stream", "data: [DONE]\n\n".into()),
    ]);
    let client = support::client("openai", &endpoint).with_budget_hook(ledger.clone());
    let mut turn = ChatRequest::new("gpt-4o", vec![Message::user("Forecast?")]);
    turn.options.max_output_tokens = Some(8);
    client.generate(&turn).await.unwrap();
    drop(client.stream(&turn).await.unwrap());
    assert_eq!(requests.iter().count(), 2);

    let estimates = ledger.estimates.lock().unwrap();
    assert_eq!(estimates.len(), 2);
    assert_eq!(estimates[0].operation, BudgetOperation::Chat);
    assert_eq!(estimates[0].model, turn.model);
    assert!(estimates[0].cost_usd.unwrap() > 0.0);
    let charges = ledger.charges.lock().unwrap();
    assert!(charges[0].completed);
    assert_eq!(charges[0].usage.unwrap().input, 12);
    assert_eq!(charges[0].cost_usd, Some(0.012));
    assert_eq!(charges[0].metadata.response_id.as_deref(), Some("fixture"));
    assert!(!charges[1].completed);
    assert_eq!(charges[1].usage, None);
    assert_eq!(charges[1].cost_usd, None);
}

#[tokio::test]
async fn failed_stream_preserves_reported_usage_before_the_error() {
    let ledger = Ledger::new(true);
    let body = concat!(
        "data: {\"type\":\"message_start\",\"message\":{\"id\":\"billable\",\"usage\":{\"input_tokens\":100}}}\n\n",
        "data: {\"type\":\"error\",\"error\":{\"type\":\"overloaded_error\"}}\n\n",
    );
    let (endpoint, request) = support::server(Reply::ok("text/event-stream", body.into()));
    let client = support::client("anthropic", &endpoint).with_budget_hook(ledger.clone());
    let turn = ChatRequest::new(
        "claude-sonnet-4-5-20250929",
        vec![Message::user("Forecast?")],
    );
    let (_, error) = support::drain(client.stream(&turn).await).await;
    assert!(matches!(error, Some(AiError::Overloaded { .. })));
    request.join().unwrap();
    let charges = ledger.charges.lock().unwrap();
    assert_eq!(charges.len(), 1);
    assert!(!charges[0].completed);
    assert_eq!(charges[0].usage.unwrap().input, 100);
    assert_eq!(charges[0].cost_usd, Some(0.0003));
}

#[tokio::test]
async fn embeddings_and_reranking_account_for_their_provider_billing_units() {
    let ledger = Ledger::new(true);
    let (endpoint, request) = support::server(Reply::ok(
        "application/json",
        r#"{"data":[{"index":0,"embedding":[0.5]}],"usage":{"prompt_tokens":25}}"#.into(),
    ));
    support::client("openai", &endpoint)
        .with_budget_hook(ledger.clone())
        .embed("custom-embedding", &["hello".into()], None)
        .await
        .unwrap();
    request.join().unwrap();

    let (endpoint, request) = support::server(Reply::ok(
        "application/json",
        r#"{"results":[{"index":0,"relevance_score":0.9}],"meta":{"billed_units":{"search_units":1}}}"#.into(),
    ));
    support::client("cohere", &endpoint)
        .with_budget_hook(ledger.clone())
        .rerank("rerank-v3.5", "hello", &["world".into()], None)
        .await
        .unwrap();
    request.join().unwrap();

    let estimates = ledger.estimates.lock().unwrap();
    assert_eq!(estimates[0].operation, BudgetOperation::Embedding);
    assert_eq!(estimates[1].operation, BudgetOperation::Rerank);
    let charges = ledger.charges.lock().unwrap();
    assert!(charges.iter().all(|charge| charge.completed));
    assert_eq!(charges[0].usage.unwrap().input, 25);
    assert_eq!(charges[1].search_units, Some(1));
}
