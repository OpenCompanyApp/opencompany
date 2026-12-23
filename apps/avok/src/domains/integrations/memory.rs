//! Workspace memory model switches, catalogs and local model status.

use std::{
    collections::{BTreeMap, BTreeSet},
    time::Duration,
};

use laravel::config::Env;
use opencompany_ai::{ApiFormat, AuthMode, ChatClient, ProviderInfo};
use serde::Deserialize;
use serde_json::{Map, Value, json};

use crate::{
    domains::events::{Actor, ActorType, EventAudience, EventEnvelope, EventLog},
    models::{integrations::memory, workspace_scope::WorkspaceScope},
};

use super::{
    codex::Codex,
    encrypter, invalid,
    providers::{self, AiSettings},
};

/// Installation defaults and model metadata retained from the PHP catalog.
pub(crate) struct Memory {
    defaults: Map<String, Value>,
    catalog: Catalog,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Catalog {
    defaults: Map<String, Value>,
    embedding_providers: BTreeMap<String, Cloud>,
    cloud_reranking_providers: BTreeMap<String, Cloud>,
    ollama_embedding_models: BTreeMap<String, Local>,
    ollama_reranking_models: BTreeMap<String, Local>,
}

#[derive(Deserialize)]
struct Cloud {
    name: String,
    models: BTreeMap<String, String>,
}

#[derive(Deserialize)]
struct Local {
    name: String,
    size: String,
    parameters: String,
    memory: String,
    description: String,
    dimensions: Option<u32>,
    context: Option<u32>,
}

impl Memory {
    /// Capture environment defaults using PHP's deployment settings names.
    pub fn from_env(env: &Env) -> Result<Self, serde_json::Error> {
        let catalog: Catalog = serde_json::from_str(include_str!("catalog/memory.json"))?;
        let mut defaults = catalog.defaults.clone();
        for (setting, provider, model_env) in [
            (
                "memory_embedding_model",
                "MEMORY_EMBEDDING_PROVIDER",
                "MEMORY_EMBEDDING_MODEL",
            ),
            (
                "memory_reranking_model",
                "MEMORY_RERANKING_PROVIDER",
                "MEMORY_RERANKING_MODEL",
            ),
        ] {
            if let Some((old_provider, old_model)) = defaults
                .get(setting)
                .and_then(Value::as_str)
                .and_then(|id| id.split_once(':'))
            {
                let provider = env
                    .get::<String>(provider)
                    .unwrap_or_else(|| old_provider.to_owned());
                let model_id = env
                    .get::<String>(model_env)
                    .unwrap_or_else(|| old_model.to_owned());
                defaults.insert(setting.to_owned(), json!(format!("{provider}:{model_id}")));
            }
        }
        if let Some(model_id) = env.get::<String>("MEMORY_SUMMARY_MODEL") {
            defaults.insert("memory_summary_model".into(), json!(model_id));
        }
        defaults.insert(
            "memory_compaction_enabled".into(),
            json!(env.get::<bool>("MEMORY_COMPACTION_ENABLED").unwrap_or(true)),
        );
        defaults.insert(
            "memory_reranking_enabled".into(),
            json!(env.get::<bool>("MEMORY_RERANKING_ENABLED").unwrap_or(true)),
        );
        defaults.insert("model_context_windows".into(), json!({}));
        Ok(Self { defaults, catalog })
    }

    /// Return the public overrides, falling back only to the installation defaults.
    pub async fn read(&self, scope: &WorkspaceScope) -> laravel::Result<Map<String, Value>> {
        let mut result = self.defaults.clone();
        for (key, value) in memory::values(scope).await? {
            if result.contains_key(&key) && !value.is_null() {
                result.insert(key, value);
            }
        }
        if result
            .get("model_context_windows")
            .is_some_and(Value::is_array)
        {
            result.insert("model_context_windows".into(), json!({}));
        }
        Ok(result)
    }

    /// Commit a validated patch and invalidate only the active tenant's cache
    /// when the effective embedding model changes.
    pub async fn save(
        &self,
        scope: &WorkspaceScope,
        patch: Map<String, Value>,
        actor: &str,
        events: &EventLog,
    ) -> laravel::Result<Map<String, Value>> {
        for (key, value) in &patch {
            let valid = match self.defaults.get(key) {
                Some(Value::String(_)) => value.as_str().is_some_and(|text| {
                    !text.trim().is_empty() && text.chars().count() <= 255 && !text.contains('\0')
                }),
                Some(Value::Bool(_)) => value.is_boolean(),
                Some(Value::Object(_)) => value.as_object().is_some_and(|fields| {
                    fields.len() <= 250
                        && fields
                            .values()
                            .all(|value| value.as_u64().is_some_and(|n| n > 0))
                }),
                _ => false,
            };
            if !valid {
                return Err(invalid(key, "Enter a valid memory setting."));
            }
        }
        memory::mutate(scope, async move || {
            let mut result = self.read(scope).await?;
            let reset = patch
                .get("memory_embedding_model")
                .is_some_and(|value| result.get("memory_embedding_model") != Some(value));
            let changes: Map<_, _> = patch
                .into_iter()
                .filter(|(key, value)| result.get(key) != Some(value))
                .collect();
            result.extend(changes.clone());
            memory::put(scope, changes).await?;
            if reset {
                crate::domains::memory::reset_index(scope).await?;
                let mut event = EventEnvelope::new(
                    "memory.embedding_model_changed".parse()?,
                    "integrations".parse()?,
                    Actor {
                        kind: ActorType::Human,
                        id: actor.parse().ok(),
                    },
                    EventAudience::Internal,
                );
                event.payload = Some(json!({"model": result.get("memory_embedding_model")}));
                events.append_current(scope, event).await?;
            }
            Ok(result)
        })
        .await
    }

    /// List the embedding or reranking choices and relevant provider readiness.
    pub async fn models(
        &self,
        ai: &AiSettings,
        codex: &Codex,
        scope: &WorkspaceScope,
        rerank: bool,
    ) -> laravel::Result<Vec<Value>> {
        let (cloud, local) = if rerank {
            (
                &self.catalog.cloud_reranking_providers,
                &self.catalog.ollama_reranking_models,
            )
        } else {
            (
                &self.catalog.embedding_providers,
                &self.catalog.ollama_embedding_models,
            )
        };
        let local_provider = ollama_provider(ai);
        let mut rows = Vec::new();
        if let Some(local_provider) = local_provider {
            let status = ollama_status(ai, codex, scope).await;
            for (model_id, item) in local {
                let base_name = model_id.split(':').next().unwrap_or(model_id);
                let mut row = model_resource(
                    &local_provider.id,
                    "Ollama (self-hosted)",
                    model_id,
                    &item.name,
                    status.online,
                    "local",
                );
                row["downloaded"] =
                    json!(status.models.contains(base_name) || status.models.contains(model_id));
                row["size"] = json!(item.size);
                row["parameters"] = json!(item.parameters);
                row["memory"] = json!(item.memory);
                row["dimensions"] = json!(item.dimensions);
                row["context"] = json!(item.context);
                row["description"] = json!(item.description);
                rows.push(row);
            }
        }
        for (provider, catalog) in cloud {
            let configured = providers::configured(ai, codex, scope, provider).await?;
            rows.extend(catalog.models.iter().map(|(model_id, name)| {
                model_resource(provider, &catalog.name, model_id, name, configured, "cloud")
            }));
        }
        if rerank {
            for provider in ai.catalog.providers().filter(|provider| {
                provider.api_format != ApiFormat::Ollama
                    && provider.auth != AuthMode::Oauth
                    && !cloud.contains_key(&provider.id)
            }) {
                let row = providers::selected(scope, &provider.id, None).await?;
                let resource = providers::resource(
                    &providers::definition(provider),
                    row.as_ref(),
                    Default::default(),
                )?;
                let configured = providers::configured(ai, codex, scope, &provider.id).await?;
                if let Some(models) = resource["models"].as_object() {
                    let provider_name = format!("{} (LLM)", provider.name);
                    rows.extend(models.iter().filter_map(|(model_id, name)| {
                        Some(model_resource(
                            &provider.id,
                            &provider_name,
                            model_id,
                            name.as_str()?,
                            configured,
                            "llm",
                        ))
                    }));
                }
            }
        }
        Ok(rows)
    }
}

/// Return providers and prompt models for the summary selector.
pub(crate) async fn summary_providers(
    ai: &AiSettings,
    codex: &Codex,
    scope: &WorkspaceScope,
) -> laravel::Result<Vec<Value>> {
    let mut rows = Vec::new();
    for provider in ai.catalog.providers() {
        let definition = providers::definition(provider);
        let row = providers::selected(scope, &provider.id, None).await?;
        let detail = providers::resource(&definition, row.as_ref(), Default::default())?;
        let models = detail["models"]
            .as_object()
            .into_iter()
            .flatten()
            .map(|(id, name)| json!({"id": id, "name": name}))
            .collect::<Vec<_>>();
        rows.push(json!({"id": provider.id, "name": provider.name, "icon": definition.icon,
            "configured": providers::configured(ai, codex, scope, &provider.id).await?, "models": models}));
    }
    Ok(rows)
}

fn model_resource(
    provider: &str,
    provider_name: &str,
    model_id: &str,
    name: &str,
    configured: bool,
    kind: &str,
) -> Value {
    json!({"id": format!("{provider}:{model_id}"), "provider": provider, "provider_name": provider_name,
        "model": model_id, "name": name, "configured": configured, "type": kind, "downloaded": null,
        "size": null, "parameters": null, "memory": null, "dimensions": null, "context": null, "description": null})
}

/// Private Ollama URLs and authentication never enter the status projection.
#[derive(Default, serde::Serialize)]
pub(crate) struct OllamaStatus {
    pub online: bool,
    pub models: BTreeSet<String>,
}

fn ollama_provider(ai: &AiSettings) -> Option<&ProviderInfo> {
    ai.catalog
        .providers()
        .find(|provider| provider.api_format == ApiFormat::Ollama)
}

/// Select the approved local endpoint from the same credentials as inference.
pub(crate) async fn ollama_client(
    ai: &AiSettings,
    codex: &Codex,
    scope: &WorkspaceScope,
) -> laravel::Result<ChatClient> {
    let provider = ollama_provider(ai).ok_or_else(|| laravel::abort(404))?;
    let row = providers::selected(scope, &provider.id, None).await?;
    let input = row
        .as_ref()
        .map(|row| super::config(&row.config))
        .transpose()?
        .unwrap_or_default();
    let key = encrypter()?;
    ai.resolver(&key, codex)
        .client_for(
            scope,
            provider,
            &serde_json::from_value(Value::Object(input))?,
        )
        .await
}

/// Bound reachability lookups even when the operator's endpoint is offline.
pub(crate) async fn ollama_status(
    ai: &AiSettings,
    codex: &Codex,
    scope: &WorkspaceScope,
) -> OllamaStatus {
    let models = async {
        let client = ollama_client(ai, codex, scope).await.ok()?;
        client.discover_models().await.ok()
    };
    match tokio::time::timeout(Duration::from_secs(3), models).await {
        Ok(Some(models)) => OllamaStatus {
            online: true,
            models: models
                .into_keys()
                .map(|id| id.split(':').next().unwrap_or(&id).to_owned())
                .collect(),
        },
        _ => OllamaStatus::default(),
    }
}
