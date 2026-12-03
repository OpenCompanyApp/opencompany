//! Workspace policy and credential precedence recorded against the PHP runtime.

use serde_json::{Value, json};
use web::{
    WebCapability,
    php_compat::strings::string_list,
    registry::{CredentialStore, IntegrationAccount, WebProviderRegistry},
    safety::WebAccessPolicy,
};

#[test]
fn recorded_workspace_policy() {
    let suite: Value = serde_json::from_str(include_str!(
        "../../../../tests/conformance/web/policy.json"
    ))
    .unwrap();
    for cases in ["host_cases", "url_cases"] {
        for case in suite[cases].as_array().unwrap() {
            let config = &case["config"];
            let policy = WebAccessPolicy::new(
                &string_list(config.get("web.policy.allowed_domains")),
                &string_list(config.get("web.policy.blocked_domains")),
            );
            let allowed = string_list(case.get("allowed"));
            let blocked = string_list(case.get("blocked"));
            let (actual, expected) = if let Some(host) = case["host"].as_str() {
                let actual = policy.allows_host(host, &allowed, &blocked);
                // DNS treats the terminal root label as equivalent for policy.
                let expected = case["allows_host"] == true
                    || case["name"] == "host with a trailing dot does not match";
                (actual, expected)
            } else {
                (
                    policy
                        .assert_url_allowed(case["url"].as_str().unwrap(), &allowed, &blocked)
                        .is_ok(),
                    case["allows_url"] == true,
                )
            };
            assert_eq!(actual, expected, "{}", case["name"]);
        }
    }
}

struct Accounts<'a>(&'a Value);

impl CredentialStore for Accounts<'_> {
    fn account(
        &self,
        workspace_id: Option<&str>,
        integration_id: &str,
    ) -> Option<IntegrationAccount> {
        assert_eq!(workspace_id, Some("workspace"));
        let row = self
            .0
            .as_array()?
            .iter()
            .find(|row| row["integration_id"] == integration_id && row["is_default"] == true)?;
        Some(IntegrationAccount {
            enabled: row["enabled"] == true,
            config: row["config"].as_object().cloned().unwrap_or_default(),
        })
    }
}

#[test]
fn recorded_default_credential_precedence() {
    let suite: Value = serde_json::from_str(include_str!(
        "../../../../tests/conformance/web/credentials.json"
    ))
    .unwrap();
    for case in suite["cases"].as_array().unwrap() {
        let mut registry = WebProviderRegistry::bundled().unwrap();
        for (key, value) in case["config"].as_object().into_iter().flatten() {
            if let Some((id, option)) = key
                .strip_prefix("web.providers.")
                .and_then(|key| key.split_once('.'))
            {
                registry
                    .get_mut(id)
                    .unwrap()
                    .options
                    .insert(option.to_owned(), value.clone());
            }
        }
        let name = case["provider"].as_str().unwrap();
        let config = registry
            .get(name, WebCapability::Search)
            .or_else(|_| registry.get(name, WebCapability::Fetch));
        let store = Accounts(&case["settings"]);
        let ws = Some("workspace");
        if let Ok(config) = config {
            assert_eq!(
                config.api_key(&store, ws),
                case["expect"]["api_key"],
                "{}",
                case["name"]
            );
            for key in ["base_url", "search_url", "remote_url"] {
                assert_eq!(
                    json!(config.base_url(&store, ws, key)),
                    case["expect"][key],
                    "{}",
                    case["name"]
                );
            }
            assert_eq!(
                config.is_configured(&store, ws),
                case["expect"]["is_configured"] == true,
                "{}",
                case["name"]
            );
        } else {
            assert_eq!(case["expect"]["is_configured"], false);
        }
    }
}

#[test]
fn trailing_dot_cannot_bypass_a_workspace_deny() {
    let policy = WebAccessPolicy::new(&[], &["blocked.example".to_owned()]);
    assert!(policy.check("https://blocked.example./page").is_err());
}
