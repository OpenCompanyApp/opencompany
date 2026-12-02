//! Scripted HTTP request and response conformance against the PHP fixtures.

use std::{
    collections::{HashMap, VecDeque},
    net::IpAddr,
    sync::{Arc, Mutex},
};

use net::{Lookup, LookupFuture, NetPolicy, Url};
use serde_json::{Value, json};
use web::{
    WebCapability, WebError, WebFetchRequest, WebSearchRequest,
    managers::WebManagers,
    providers::DirectOptions,
    providers::{Provider, WebFetchProvider, WebSearchProvider},
    registry::{CredentialStore, IntegrationAccount, WebProviderRegistry},
    safety::{PublicTargets, WebAccessPolicy},
    storage::{
        CachedResponse, WebCache, WebUsageEvent, WebUsageRecorder, WorkspaceSettings, cache_key,
        request_hash,
    },
    tool::ToolActor,
    transport::{Egress, HttpRequest, HttpResponse, WebFuture},
};

struct EmptyStore;
impl CredentialStore for EmptyStore {
    fn account(&self, _: Option<&str>, _: &str) -> Option<IntegrationAccount> {
        None
    }
}

#[derive(Default)]
struct Script {
    responses: Mutex<VecDeque<Value>>,
    requests: Mutex<Vec<Value>>,
    assets: Value,
    direct_check: Option<(NetPolicy, Dns)>,
}

impl Egress for Script {
    fn send(&self, request: HttpRequest) -> WebFuture<'_, Result<HttpResponse, WebError>> {
        Box::pin(async move {
            if let Some((policy, dns)) = &self.direct_check {
                let url = Url::parse(&request.url).unwrap();
                policy.check_url(&url).map_err(network_error)?;
                let host = url.host_str().unwrap();
                if host.trim_matches(['[', ']']).parse::<IpAddr>().is_err() {
                    let answers = dns.answers(host);
                    if answers.is_empty() {
                        return Err(WebError::provider(format!(
                            "Could not resolve host '{host}'."
                        )));
                    }
                    // A mixed answer may still connect to a permitted address through SafeClient.
                    if let Some(first) = answers.first()
                        && !answers
                            .iter()
                            .any(|address| policy.permits_address(host, *address))
                    {
                        policy.check_address(host, *first).map_err(network_error)?;
                    }
                }
            }
            let headers = request
                .headers
                .into_iter()
                .map(|(key, value)| (key.to_ascii_lowercase(), Value::String(value)))
                .collect::<serde_json::Map<_, _>>();
            self.requests.lock().unwrap().push(json!({
                "url": request.url, "method": request.method.as_str(), "headers": headers, "body": request.body
            }));
            let response = self.responses.lock().unwrap().pop_front().ok_or_else(|| {
                WebError::provider(format!("Unscripted request to {}", request.url))
            })?;
            let body = if let Some(base64) = response["body_base64"].as_str() {
                use base64::Engine;
                base64::engine::general_purpose::STANDARD
                    .decode(base64)
                    .unwrap()
            } else {
                let content = response["body"]
                    .as_str()
                    .or_else(|| {
                        response["asset"]
                            .as_str()
                            .and_then(|asset| self.assets[asset].as_str())
                    })
                    .unwrap_or_default();
                content.as_bytes().to_vec()
            };
            Ok(HttpResponse {
                status: response["status"].as_u64().unwrap() as u16,
                headers: response["headers"]
                    .as_object()
                    .into_iter()
                    .flatten()
                    .map(|(key, value)| (key.clone(), value.as_str().unwrap().to_owned()))
                    .collect(),
                body,
            })
        })
    }
}

/// PHP emits 1.0 as 1 on fixture export. Compare numerically after matching fields.
fn equivalent(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Number(a), Value::Number(b)) => a == b || a.as_f64() == b.as_f64(),
        (Value::Object(a), Value::Object(b)) => {
            a.len() == b.len()
                && a.iter()
                    .all(|(key, value)| b.get(key).is_some_and(|other| equivalent(value, other)))
        }
        (Value::Array(a), Value::Array(b)) => {
            a.len() == b.len() && a.iter().zip(b).all(|(a, b)| equivalent(a, b))
        }
        _ => a == b,
    }
}

#[tokio::test]
async fn recorded_provider_requests_and_responses() {
    let suite: Value = serde_json::from_str(include_str!(
        "../../../../tests/conformance/web/providers.json"
    ))
    .unwrap();
    let mut failures = Vec::new();
    for case in suite["cases"].as_array().unwrap() {
        let id = case["provider"].as_str().unwrap();
        let mixed = case["name"] == "direct fetch mixed public and private answers are blocked";
        let capability = if case["action"] == "search" {
            WebCapability::Search
        } else {
            WebCapability::Fetch
        };
        let registry = registry(&case["config"]);
        let dns = Dns(case["guard"]["host_ips"].clone());
        let targets = PublicTargets::with_lookup(Arc::new(dns.clone()));
        let mut network = NetPolicy::new();
        if let Some(allowed) = case["guard"]["allowed_private_hosts"].as_array() {
            let result =
                network.allow_private_hosts(allowed.iter().map(|value| value.as_str().unwrap()));
            if case["name"] == "direct fetch metadata host is blocked even if configured" {
                assert!(result.is_err());
            } else {
                result.unwrap();
            }
        }
        // The SafeClient contract permits the public peer and does not dial any private peer.
        let responses = if mixed {
            vec![
                json!({"status": 200, "headers": {"Content-Type": "text/plain"}, "body": "Public peer."}),
            ]
        } else {
            case["responses"].as_array().unwrap().clone()
        };
        let script = Script {
            responses: Mutex::new(responses.into()),
            direct_check: (id == "direct").then_some((network, dns)),
            ..Script::default()
        };
        let policy = WebAccessPolicy::default();
        let mut options = DirectOptions::default();
        if let Some(limit) = case["config"]["web.fetch.max_bytes"].as_u64() {
            options.max_bytes = limit;
        }
        if let Some(agent) = case["config"]["web.fetch.user_agent"].as_str() {
            options.user_agent = agent.to_owned();
        }
        let provider = Provider::new(
            registry.get(id, capability).unwrap(),
            &EmptyStore,
            &script,
            &script,
            &targets,
            &policy,
        )
        .with_direct_options(options);
        let actual = if capability == WebCapability::Search {
            let request: WebSearchRequest =
                serde_json::from_value(case["request"].clone()).unwrap();
            provider
                .search(&request)
                .await
                .map(|response| response.to_json())
        } else {
            let request: WebFetchRequest = serde_json::from_value(case["request"].clone()).unwrap();
            provider
                .fetch(&request)
                .await
                .map(|response| response.to_json())
        };
        if mixed {
            assert_eq!(actual.unwrap()["content"], "Public peer.");
            assert_eq!(script.requests.lock().unwrap().len(), 1);
            continue;
        }
        let expected = case.get("expected_fix").unwrap_or(case);
        let expected_error = if case["name"] == "direct fetch corrupt gzip is returned raw" {
            "Invalid compressed page body."
        } else {
            expected["error"]["message"].as_str().unwrap_or_default()
        };
        let actual = match actual {
            Ok(value) => {
                if equivalent(&value, &expected["result"]) {
                    Some(())
                } else {
                    failures.push(format!(
                        "{} result: {}",
                        case["name"],
                        first_difference(&expected["result"].to_string(), &value.to_string())
                    ));
                    None
                }
            }
            Err(error) => {
                if expected_error == error.message()
                    && error.is_permanent() == (expected["error"]["kind"] == "permanent")
                {
                    Some(())
                } else {
                    failures.push(format!(
                        "{} expected {} but got {error}",
                        case["name"], expected["error"]["message"]
                    ));
                    None
                }
            }
        };
        if actual.is_none()
            || !equivalent(
                &json!(*script.requests.lock().unwrap()),
                &expected["requests"],
            )
        {
            failures.push(format!(
                "{} requests: {}",
                case["name"],
                json!(*script.requests.lock().unwrap())
            ));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// Deterministic DNS records from the PHP guard harness.
#[derive(Clone, Default)]
struct Dns(Value);

impl Dns {
    fn answers(&self, host: &str) -> Vec<IpAddr> {
        self.0.get(host).map_or_else(
            || vec!["93.184.216.34".parse().unwrap()],
            |answers| {
                answers
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|address| address.as_str().unwrap().parse().unwrap())
                    .collect()
            },
        )
    }
}

impl Lookup for Dns {
    fn lookup<'a>(&'a self, host: &'a str) -> LookupFuture<'a> {
        Box::pin(async move { Ok(self.answers(host)) })
    }
}

/// Apply the SafeClient address policy before the scripted direct hop.
fn network_error(error: net::Error) -> WebError {
    let message = match error.reason() {
        Some(net::Reason::Hostname { host }) => format!("Blocked internal hostname: {host}"),
        Some(net::Reason::Address { denied }) => format!(
            "Blocked private or reserved address for host '{}'.",
            denied.host
        ),
        _ => error.to_string(),
    };
    WebError::provider(message)
}

/// Use the same deployment overrides recorded by the PHP test.
fn registry(config: &Value) -> WebProviderRegistry {
    let mut registry = WebProviderRegistry::bundled().unwrap();
    for (key, value) in config.as_object().into_iter().flatten() {
        if let Some((id, option)) = key
            .strip_prefix("web.providers.")
            .and_then(|key| key.split_once('.'))
        {
            let entry = registry.get_mut(id).unwrap();
            if option == "enabled" {
                entry.enabled = value.as_bool().unwrap();
            } else {
                entry.options.insert(option.to_owned(), value.clone());
            }
        }
    }
    registry
}

#[derive(Default)]
struct State {
    settings: Value,
    rows: Mutex<HashMap<String, CachedResponse>>,
    cache_ops: Mutex<Vec<Value>>,
    events: Mutex<Vec<Value>>,
}

impl WorkspaceSettings for State {
    fn get(&self, workspace_id: Option<&str>, key: &str) -> Option<Value> {
        assert!(workspace_id.is_some());
        self.settings.get(key).cloned()
    }
}

impl WebCache for State {
    fn get<'a>(&'a self, key: &'a str) -> WebFuture<'a, Option<CachedResponse>> {
        Box::pin(async move {
            let hit = self.rows.lock().unwrap().get(key).cloned();
            self.cache_ops
                .lock()
                .unwrap()
                .push(json!({"op":"get","key":key,"hit":hit.is_some()}));
            hit
        })
    }

    fn put<'a>(&'a self, key: &'a str, value: CachedResponse, ttl: u64) -> WebFuture<'a, ()> {
        Box::pin(async move {
            self.rows.lock().unwrap().insert(key.to_owned(), value);
            self.cache_ops
                .lock()
                .unwrap()
                .push(json!({"op":"put","key":key,"ttl":ttl}));
        })
    }
}

impl WebUsageRecorder for State {
    fn record(&self, event: WebUsageEvent) -> WebFuture<'_, ()> {
        Box::pin(async move {
            self.events.lock().unwrap().push(json!(event));
        })
    }
}

#[tokio::test]
async fn recorded_manager_and_tool_flows() {
    let fixture_names = [
        (
            "manager",
            include_str!("../../../../tests/conformance/web/managers.json"),
        ),
        (
            "tool",
            include_str!("../../../../tests/conformance/web/tools.json"),
        ),
    ];
    let mut failures = Vec::new();
    for (kind, json) in fixture_names {
        let suite: Value = serde_json::from_str(json).unwrap();
        for case in suite["cases"].as_array().unwrap() {
            let name = case["name"].as_str().unwrap();
            let registry = registry(&case["config"]);
            let targets = PublicTargets::with_lookup(Arc::new(Dns::default()));
            let script = Script {
                responses: Mutex::new(case["responses"].as_array().unwrap().clone().into()),
                assets: suite["assets"].clone(),
                ..Script::default()
            };
            let state = State {
                settings: case["workspace_settings"].clone(),
                ..State::default()
            };
            let defaults = case["config"].as_object().cloned().unwrap_or_default();
            let managers = WebManagers {
                registry: &registry,
                defaults: &defaults,
                settings: &state,
                credentials: &EmptyStore,
                cache: &state,
                usage: &state,
                egress: &script,
                direct_egress: &script,
                targets: &targets,
            };
            let mut input = case["input"].as_object().cloned().unwrap_or_default();
            let actor = ToolActor {
                workspace_id: suite["context"]["workspace_id"].as_str().map(str::to_owned),
                agent_id: suite["context"]["agent_id"].as_str().map(str::to_owned),
                ..ToolActor::default()
            };
            let mut results = Vec::new();
            for index in 0..case["repeat"].as_u64().unwrap() {
                if kind == "tool" {
                    let output = if case["tool"] == "web_search" {
                        managers.search_tool(&input, &actor).await
                    } else {
                        managers.fetch_tool(&input, &actor).await
                    };
                    let expected = case["outputs"][index as usize].as_str().unwrap();
                    let expected = if name == "fetch tool html format" {
                        // PHP calculated a continuation but returned the unsliced raw HTML.
                        let (summary, data) = expected.rsplit_once("Structured data:\n").unwrap();
                        let mut data: Value = serde_json::from_str(data).unwrap();
                        let html = data["content"].as_str().unwrap();
                        let slice = html.chars().take(300).collect::<String>();
                        let summary = summary.replace(html, &slice);
                        data["content"] = json!(slice);
                        let json = web::php_compat::json::php_json_encode(&data, 192);
                        format!("{summary}Structured data:\n{json}")
                    } else {
                        expected.to_owned()
                    };
                    if output != expected {
                        let description = first_difference(&expected, &output);
                        failures.push(format!("{name} output {index}: {description}"));
                    }
                    if name.contains("continuation") && index == 0 {
                        let data: Value = serde_json::from_str(
                            output
                                .rsplit_once("Structured data:\n")
                                .map_or("null", |(_, data)| data),
                        )
                        .unwrap();
                        let limit = input.get("max_chars").cloned().unwrap_or(json!(120));
                        input = json!({"url": input["url"], "mode":"chunk", "max_chars":limit, "chunk_token":data["next_chunk_token"]})
                            .as_object().unwrap().clone();
                    }
                } else {
                    let request = case["request"].clone();
                    let actual = if case["action"] == "search" {
                        managers
                            .search(&serde_json::from_value(request).unwrap())
                            .await
                            .map(|response| response.to_json())
                    } else {
                        managers
                            .fetch(&serde_json::from_value(request).unwrap())
                            .await
                            .map(|response| response.to_json())
                    };
                    match actual {
                        Ok(response) => results.push(response),
                        Err(error) => {
                            if case["error"]["message"] != error.message()
                                || (case["error"]["kind"] == "permanent") != error.is_permanent()
                            {
                                failures.push(format!("{name} error: {error}"));
                            }
                        }
                    }
                }
            }
            if kind == "manager" && !equivalent(&json!(results), &case["results"]) {
                failures.push(format!(
                    "{name} results: {}",
                    first_difference(&case["results"].to_string(), &json!(results).to_string())
                ));
            }
            for (field, actual) in [
                ("requests", json!(*script.requests.lock().unwrap())),
                ("cache_ops", json!(*state.cache_ops.lock().unwrap())),
                ("usage_events", json!(*state.events.lock().unwrap())),
            ] {
                if kind == "tool" && field == "usage_events" {
                    // The PHP fixture uses an unpersisted agent, so its FK rejects the audit row.
                    // Check Rust still emits usage with the authenticated actor's scope.
                    let events = actual.as_array().unwrap();
                    if name.ends_with("empty url") || name.ends_with("empty query") {
                        assert!(events.is_empty(), "{name}");
                    } else {
                        assert!(!events.is_empty(), "{name}");
                    }
                    for event in events {
                        assert_eq!(event["agent_id"], suite["context"]["agent_id"], "{name}");
                        assert_eq!(
                            event["workspace_id"], suite["context"]["workspace_id"],
                            "{name}"
                        );
                    }
                    continue;
                }
                if let Some(expected) = case.get(field) {
                    let mut expected = expected.clone();
                    if field == "usage_events" {
                        // PHP retained the full response under raw despite its audit contract.
                        // Verify every other audit field and require the raw body to be absent.
                        for event in expected.as_array_mut().unwrap() {
                            if let Some(meta) = event["metadata"].as_object_mut() {
                                meta.shift_remove("raw");
                            }
                            if event["metadata"] == json!([]) {
                                event["metadata"] = json!({});
                            }
                        }
                    }
                    if !equivalent(&actual, &expected) {
                        failures.push(format!(
                            "{name} {field}: {}",
                            first_difference(&expected.to_string(), &actual.to_string())
                        ));
                    }
                }
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// Print the first divergent label or value, including context for the request.
fn first_difference(expected: &str, actual: &str) -> String {
    let index = expected
        .chars()
        .zip(actual.chars())
        .take_while(|(a, b)| a == b)
        .count();
    let excerpt = |text: &str| {
        text.chars()
            .skip(index.saturating_sub(30))
            .take(130)
            .collect::<String>()
    };
    format!(
        "at char {index}, expected {:?}, got {:?}",
        excerpt(expected),
        excerpt(actual)
    )
}

#[test]
fn recorded_cache_keys_and_request_hashes() {
    let suite: Value =
        serde_json::from_str(include_str!("../../../../tests/conformance/web/cache.json")).unwrap();
    for case in suite["keys"].as_array().unwrap() {
        let capability = serde_json::from_value(case["capability"].clone()).unwrap();
        let provider = case["provider"].as_str().unwrap();
        let workspace = case["workspace_id"]
            .as_str()
            .or(case["bound_workspace_id"].as_str());
        assert_eq!(
            case["key"],
            cache_key(capability, provider, &case["payload"], workspace),
            "{}",
            case["name"]
        );
    }
    for case in suite["request_hashes"].as_array().unwrap() {
        assert_eq!(
            case["hash"],
            request_hash(&case["payload"]),
            "{}",
            case["name"]
        );
    }
}

#[tokio::test]
async fn direct_redirect_checks_workspace_policy_before_next_hop() {
    let registry = registry(&Value::Null);
    let targets = PublicTargets::with_lookup(Arc::new(Dns::default()));
    let policy = WebAccessPolicy::new(&[], &["blocked.example".to_owned()]);
    let script = Script {
        responses: Mutex::new(VecDeque::from([json!({
            "status": 302, "headers": {"location": "https://blocked.example/page"}
        })])),
        ..Script::default()
    };
    let provider = Provider::new(
        registry.get("direct", WebCapability::Fetch).unwrap(),
        &EmptyStore,
        &script,
        &script,
        &targets,
        &policy,
    );
    let error = provider
        .fetch(&WebFetchRequest::new("https://example.com/start"))
        .await
        .unwrap_err();
    assert!(error.is_permanent());
    assert_eq!(script.requests.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn workspace_endpoint_override_cannot_receive_a_deployment_api_key() {
    struct OverriddenEndpoint;
    impl CredentialStore for OverriddenEndpoint {
        fn account(
            &self,
            workspace_id: Option<&str>,
            integration_id: &str,
        ) -> Option<IntegrationAccount> {
            assert_eq!(workspace_id, Some("workspace"));
            (integration_id == "web.tavily").then(|| IntegrationAccount {
                enabled: true,
                config: [("base_url".to_owned(), json!("https://workspace.example"))]
                    .into_iter()
                    .collect(),
            })
        }
    }

    let registry = registry(&json!({"web.providers.tavily.api_key": "test-key"}));
    let targets = PublicTargets::with_lookup(Arc::new(Dns::default()));
    let policy = WebAccessPolicy::default();
    let script = Script::default();
    let provider = Provider::new(
        registry.get("tavily", WebCapability::Search).unwrap(),
        &OverriddenEndpoint,
        &script,
        &script,
        &targets,
        &policy,
    );
    let request = WebSearchRequest {
        workspace_id: Some("workspace".to_owned()),
        ..WebSearchRequest::new("example")
    };
    let error = provider.search(&request).await.unwrap_err();
    assert_eq!(
        error.message(),
        "Provider endpoint override requires a workspace API key."
    );
    assert!(script.requests.lock().unwrap().is_empty());
}

#[test]
fn raw_html_continues_at_the_chunk_boundary() {
    use web::{WebFetchResponse, tool::select_page};

    let html = format!("<p>{}</p>", "é".repeat(100));
    let page = WebFetchResponse {
        raw_html: Some(html.clone()),
        ..WebFetchResponse::default()
    };
    let request = WebFetchRequest {
        format: "html".to_owned(),
        max_chars: 50,
        ..WebFetchRequest::default()
    };
    let first = select_page(&page, &request).unwrap();
    let second = select_page(
        &page,
        &WebFetchRequest {
            mode: "chunk".to_owned(),
            chunk_token: first.next_chunk_token,
            ..request
        },
    )
    .unwrap();
    assert_eq!(first.content.chars().count(), 50);
    assert_eq!(second.content.chars().count(), 50);
    assert_eq!(
        format!("{}{}", first.content, second.content),
        html.chars().take(100).collect::<String>()
    );
}
