//! One opt-in, billable request using a model chosen by the operator.

use opencompany_ai::{Catalog, ChatClient, Credentials, Provider};

#[tokio::test]
#[ignore = "requires an explicitly configured provider, model and billable API key"]
async fn configured_memory_embedding() {
    // The catalog endpoint owns the key destination. The smoke test sends
    // fixed synthetic text and never prints credentials or vector output.
    let provider = std::env::var("OC_LIVE_EMBEDDING_PROVIDER").expect("select a catalog provider");
    let model = std::env::var("OC_LIVE_EMBEDDING_MODEL").expect("select an embedding model");
    let key = std::env::var("OC_LIVE_EMBEDDING_KEY").expect("set the opt-in provider API key");
    let catalog = Catalog::bundled().expect("load the bundled catalog");
    let info = catalog.provider(&provider).expect("known provider").clone();
    let transport =
        Provider::new(info, Credentials::ApiKey(key), None).expect("configured provider");
    let network = net::SafeClient::new(net::NetPolicy::new()).expect("safe provider transport");
    let client = ChatClient::new(network.reqwest_client().clone(), transport);
    let response = client
        .embed(
            &model,
            &["OpenCompany memory embedding fixture".into()],
            None,
        )
        .await
        .expect("provider returns an embedding");
    assert_eq!(response.vectors.len(), 1);
    let vector = &response.vectors[0];
    assert!(!vector.is_empty() && vector.iter().all(|value| value.is_finite()));
}
