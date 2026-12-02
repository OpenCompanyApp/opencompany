//! Validate settings patches and project the legacy stored values onto v1.

use std::collections::BTreeSet;

use laravel::{Result, config::Env, time::tz::TimeZone, validation::InvalidInput};
use serde_json::{Map, Value, json};

use crate::models::{workspace_admin::settings, workspace_scope::WorkspaceScope};

/// Deployment defaults and the installation-wide diagnostics allowlist.
pub(crate) struct SettingsDefaults {
    values: Value,
    operators: Vec<String>,
}

impl SettingsDefaults {
    /// Resolve public provider IDs from the existing web crate's bundled catalog.
    pub(crate) fn from_env(env: &Env) -> std::result::Result<Self, serde_json::Error> {
        let catalog: Map<String, Value> =
            serde_json::from_str(include_str!("../../../../../crates/web/src/catalog.json"))?;
        let ids = |capability: &str| {
            catalog
                .iter()
                .filter(|(_, entry)| {
                    entry["capabilities"].as_array().is_some_and(|items| {
                        items.iter().any(|item| item.as_str() == Some(capability))
                    })
                })
                .map(|(id, _)| id.clone())
                .collect::<Vec<_>>()
        };
        let csv = |key, default: &str| {
            env.get::<String>(key)
                .unwrap_or_else(|| default.into())
                .split(',')
                .map(str::trim)
                .filter(|item| !item.is_empty())
                .map(str::to_owned)
                .collect::<Vec<_>>()
        };
        let values = json!({
            "organization":{"org_name":"","org_email":"","org_timezone":"UTC"},
            "agents":{"auto_spawn":false,"budget_approval_threshold":0},
            "notifications":{"email_notifications":true,"slack_notifications":false,"daily_summary":true},
            "policies":{"action_policies":[]},
            "web_providers":{"search":ids("search"),"fetch":ids("fetch")},
            "web":{
                "web_search_default_provider":env.get::<String>("WEB_SEARCH_PROVIDER").unwrap_or_else(|| "tavily".into()),
                "web_search_fallback_providers":csv("WEB_SEARCH_FALLBACK_PROVIDERS", ""),
                "web_fetch_default_provider":env.get::<String>("WEB_FETCH_PROVIDER").unwrap_or_else(|| "direct".into()),
                "web_fetch_fallback_providers":csv("WEB_FETCH_FALLBACK_PROVIDERS","jina"),
                "web_fetch_allow_external":env.get::<bool>("WEB_FETCH_ALLOW_EXTERNAL").unwrap_or(false),
                "web_cache_ttl_seconds":env.get::<i64>("WEB_CACHE_TTL_SECONDS").unwrap_or(900),
                "web_search_max_results":env.get::<i64>("WEB_SEARCH_MAX_RESULTS").unwrap_or(8),
                "web_fetch_max_chars":env.get::<i64>("WEB_FETCH_MAX_CHARS").unwrap_or(12000),
                "web_fetch_max_bytes":env.get::<i64>("WEB_FETCH_MAX_BYTES").unwrap_or(10485760),
                "web_allowed_domains":[], "web_blocked_domains":[],
                "web_language":null, "web_country":null, "web_recency":null,
            }
        });
        Ok(Self {
            values,
            operators: csv("PLATFORM_OPERATOR_EMAILS", ""),
        })
    }

    /// The allowlist is separate from all workspace roles.
    pub(crate) fn is_operator(&self, email: &str) -> bool {
        self.operators
            .iter()
            .any(|entry| entry.eq_ignore_ascii_case(email))
    }

    /// Merge known settings without allowing legacy values to leak arbitrary JSON.
    pub(crate) async fn read(&self, scope: &WorkspaceScope) -> Result<Value> {
        let mut result = self.values.clone();
        for row in settings::list(scope).await? {
            if let Some(field) = result
                .get_mut(&row.category)
                .and_then(|category| category.get_mut(&row.key))
            {
                if row.key == "action_policies" {
                    *field = policies(&row.value);
                } else if valid(&row.key, &row.value) && !row.value.is_null() {
                    *field = row.value;
                }
            }
        }
        Ok(result)
    }

    /// Reject malformed types, unknown fields and incomplete policy drafts as a single validation failure.
    pub(crate) fn validate(&self, input: &Map<String, Value>) -> Result<()> {
        let mut errors = InvalidInput::new();
        for (category, fields) in input {
            let Some(defaults) = self
                .values
                .get(category)
                .filter(|_| category != "web_providers")
            else {
                errors.add(category, "Unknown settings category.");
                continue;
            };
            let Some(fields) = fields.as_object() else {
                errors.add(category, "Enter a settings object.");
                continue;
            };
            for (name, value) in fields {
                let field = format!("{category}.{name}");
                if defaults.get(name).is_none() {
                    errors.add(field, "Unknown setting.");
                } else if name == "action_policies" {
                    validate_policies(value, &mut errors);
                } else if !valid(name, value) {
                    errors.add(field, "The setting value is invalid.");
                }
            }
        }
        if errors.is_empty() {
            Ok(())
        } else {
            Err(errors.into())
        }
    }
}

/// Validate a known scalar or list field by its contract bounds.
fn valid(name: &str, value: &Value) -> bool {
    let text = |maximum| value.as_str().is_some_and(|s| s.chars().count() <= maximum);
    let list = |maximum| {
        value.as_array().is_some_and(|items| {
            items.iter().all(|item| {
                item.as_str()
                    .is_some_and(|s| (1..=maximum).contains(&s.chars().count()))
            })
        })
    };
    let integer = |min, max| value.as_i64().is_some_and(|n| (min..=max).contains(&n));
    match name {
        "org_name" => value.is_null() || text(255),
        "org_email" => {
            value.is_null()
                || text(255)
                    && value
                        .as_str()
                        .is_some_and(email_address::EmailAddress::is_valid)
        }
        "org_timezone" => text(255) && value.as_str().is_some_and(|tz| TimeZone::get(tz).is_ok()),
        "budget_approval_threshold" => value.as_f64().is_some_and(|n| n >= 0.0),
        "auto_spawn"
        | "email_notifications"
        | "slack_notifications"
        | "daily_summary"
        | "web_fetch_allow_external" => value.is_boolean(),
        "web_search_default_provider" | "web_fetch_default_provider" => {
            text(100) && value.as_str().is_some_and(|s| !s.is_empty())
        }
        "web_cache_ttl_seconds" => integer(0, i64::MAX),
        "web_search_max_results" => integer(1, 20),
        "web_fetch_max_chars" => integer(50, 50000),
        "web_fetch_max_bytes" => integer(1000, i64::MAX),
        "web_search_fallback_providers" | "web_fetch_fallback_providers" => list(100),
        "web_allowed_domains" | "web_blocked_domains" => list(255),
        "web_language" | "web_country" | "web_recency" => value.is_null() || text(35),
        _ => false,
    }
}

/// Convert the legacy camel-case threshold and normalize malformed legacy drafts.
fn policies(value: &Value) -> Value {
    Value::Array(
        value
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|row| {
                let id = row.get("id").and_then(|id| match id {
                    Value::String(id) => Some(id.clone()),
                    Value::Number(_) | Value::Bool(_) => Some(id.to_string()),
                    _ => None,
                })?;
                let level = policy_level(&row["level"]).unwrap_or("require_approval");
                let cost = &row["costThreshold"];
                let threshold = cost
                    .as_f64()
                    .or_else(|| cost.as_str()?.parse().ok())
                    .filter(|value| value.is_finite())
                    .map(|value| value.max(0.0));
                Some(json!({
                    "id":id, "name":row["name"].as_str().unwrap_or_default(),
                    "pattern":row["pattern"].as_str().unwrap_or_default(),
                    "level":level, "cost_threshold":threshold,
                }))
            })
            .collect(),
    )
}

fn policy_level(value: &Value) -> Option<&str> {
    value
        .as_str()
        .filter(|level| matches!(*level, "allow" | "require_approval" | "block"))
}

/// Check all policy rows including the distinct ID rule on the full replacement.
fn validate_policies(value: &Value, errors: &mut InvalidInput) {
    let Some(rows) = value.as_array() else {
        errors.add(
            "policies.action_policies",
            "Enter an array of action policies.",
        );
        return;
    };
    let mut ids = BTreeSet::new();
    for (index, row) in rows.iter().enumerate() {
        let path = format!("policies.action_policies.{index}");
        if !row.as_object().is_some_and(|object| {
            object.keys().all(|key| {
                matches!(
                    key.as_str(),
                    "id" | "name" | "pattern" | "level" | "cost_threshold"
                )
            })
        }) {
            errors.add(&path, "Enter an action policy object.");
            continue;
        }
        for (field, maximum) in [("id", 128), ("name", 255), ("pattern", 255)] {
            if !row[field].as_str().is_some_and(|text| {
                !text.trim().is_empty()
                    && text.chars().count() <= maximum
                    && (field != "id" || ids.insert(text))
            }) {
                errors.add(
                    format!("{path}.{field}"),
                    "The action policy field is invalid.",
                );
            }
        }
        if policy_level(&row["level"]).is_none() {
            errors.add(
                format!("{path}.level"),
                "Choose allow, require_approval or block.",
            );
        }
        let cost = &row["cost_threshold"];
        if !cost.is_null() && !cost.as_f64().is_some_and(|n| n >= 0.0) {
            errors.add(
                format!("{path}.cost_threshold"),
                "Enter a nonnegative amount.",
            );
        }
    }
}
