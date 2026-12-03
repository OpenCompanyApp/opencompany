//! AI Gateway policy, model exposure and audited workspace key lifecycle.

use std::{
    collections::{BTreeMap, BTreeSet},
    time::Instant,
};

use laravel::{str::Uuid, time::Timestamp};
use opencompany_ai::{ResponseMetadata, Usage};
use opencompany_authz::{
    Effect, Facts, Request,
    facts::{Actor, ApiKey, Context, GatewayOperation, KeyScopes, Resource, ResourceKind},
    ledger::{EntryKind, LedgerEntry},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::{
    domains::{
        events::{Actor as EventActor, ActorType, EventAudience, EventEnvelope, EventLog},
        runtime::providers::ResolvedProvider,
    },
    http::auth::AuthorizationLedger,
    models::{
        global_tables,
        integrations::{
            gateway::{self, GatewayKey, NewKey},
            settings,
        },
        runtime::{TurnUsage, record_gateway_usage},
        workspace_scope::WorkspaceScope,
    },
};

use super::{config, encrypt, invalid};

const ID: &str = "ai-gateway";
const OPERATIONS: [GatewayOperation; 3] = [
    GatewayOperation::ListModels,
    GatewayOperation::ChatCompletions,
    GatewayOperation::Embeddings,
];

/// Workspace model exposure and the master inference switch.
#[derive(Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Settings {
    pub enabled: bool,
    pub enabled_models: Vec<String>,
}

impl Settings {
    /// Resolve a canonical model or the first exposed matching bare model.
    pub fn resolve(&self, requested: &str) -> Option<&str> {
        if !self.enabled {
            return None;
        }
        self.enabled_models
            .iter()
            .find(|identity| identity.as_str() == requested)
            .or_else(|| {
                self.enabled_models.iter().find(|identity| {
                    identity
                        .split_once(':')
                        .is_some_and(|(_, model_id)| model_id == requested)
                })
            })
            .map(String::as_str)
    }
}

/// Read the workspace's encrypted model exposure record.
pub(crate) async fn settings(scope: &WorkspaceScope) -> laravel::Result<Settings> {
    let Some(row) = settings::provider_settings(scope, ID).await? else {
        return Ok(Settings::default());
    };
    let config = config(&row.config)?;
    let enabled_models = config
        .get("enabled_models")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .filter(|id| valid_model(id))
        .map(str::to_owned)
        .collect();
    Ok(Settings {
        enabled: row.enabled,
        enabled_models,
    })
}

/// Persist workspace exposure while preserving unrelated legacy settings.
pub(crate) async fn replace(scope: &WorkspaceScope, input: Settings) -> laravel::Result<Settings> {
    if input.enabled_models.iter().any(|id| !valid_model(id)) {
        return Err(invalid("enabled_models", "Use provider:model identifiers."));
    }
    settings::mutate(scope, async || {
        let mut row = settings::provider_settings(scope, ID).await?;
        let mut fields = row
            .as_ref()
            .map(|row| config(&row.config))
            .transpose()?
            .unwrap_or_default();
        fields.insert("enabled_models".into(), json!(input.enabled_models));
        let ciphertext = encrypt(&fields)?;
        if let Some(row) = row.as_mut() {
            settings::replace(scope, row, ciphertext, input.enabled).await?;
        } else {
            settings::add_account(scope, ID, "", ciphertext, input.enabled, true).await?;
        }
        Ok(input)
    })
    .await
}

fn valid_model(model_id: &str) -> bool {
    model_id.chars().count() <= 255
        && !model_id.contains('\0')
        && model_id
            .split_once(':')
            .is_some_and(|(provider, model_id)| {
                !provider.trim().is_empty() && !model_id.trim().is_empty()
            })
}

/// A requested issue intent. A key never outlives the allowed lifetime.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Issue {
    name: String,
    #[serde(default, deserialize_with = "present")]
    expires_at: Option<String>,
    #[serde(default, deserialize_with = "present")]
    expires_in_days: Option<i64>,
    #[serde(default)]
    scopes: ScopeInput,
}

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct ScopeInput {
    #[serde(default, deserialize_with = "present")]
    actions: Option<Vec<GatewayOperation>>,
    #[serde(default, deserialize_with = "present")]
    models: Option<Vec<String>>,
}

fn present<'de, D: serde::Deserializer<'de>, T: Deserialize<'de>>(
    d: D,
) -> Result<Option<T>, D::Error> {
    T::deserialize(d).map(Some)
}

impl Issue {
    /// Validate before replay, so a malformed request cannot query receipts.
    pub fn validate(&self) -> laravel::Result<()> {
        if self.name.trim().is_empty()
            || self.name.chars().count() > 255
            || self.name.contains('\0')
        {
            return Err(invalid(
                "name",
                "Enter a key name no longer than 255 characters.",
            ));
        }
        if self
            .expires_in_days
            .is_some_and(|days| !(1..=365).contains(&days))
        {
            return Err(invalid(
                "expires_in_days",
                "Use a lifetime between 1 and 365 days.",
            ));
        }
        if self.expires_at.is_some() && self.expires_in_days.is_some() {
            return Err(invalid("expires_at", "Specify only one expiration field."));
        }
        if self.scopes.actions.as_ref().is_some_and(|actions| {
            actions.is_empty() || actions.contains(&GatewayOperation::Unknown)
        }) {
            return Err(invalid(
                "scopes.actions",
                "Choose at least one gateway operation.",
            ));
        }
        if self.scopes.models.as_ref().is_some_and(|models| {
            models.is_empty()
                || models.iter().any(|name| {
                    name.trim().is_empty() || name.chars().count() > 255 || name.contains('\0')
                })
        }) {
            return Err(invalid(
                "scopes.models",
                "Choose at least one valid model scope.",
            ));
        }
        Ok(())
    }

    fn expiry(&self) -> laravel::Result<Timestamp> {
        let now = Timestamp::now().as_second();
        let expiry = if let Some(date) = &self.expires_at {
            date.parse::<Timestamp>()
                .map_err(|_| invalid("expires_at", "Enter a future date and time."))?
                .as_second()
        } else {
            now + self.expires_in_days.unwrap_or(90) * 86400
        };
        if !(now + 1..=now + 365 * 86400).contains(&expiry) {
            return Err(invalid(
                "expires_at",
                "Choose an expiry within the next 365 days.",
            ));
        }
        Ok(Timestamp::from_second(expiry)?)
    }
}

/// Issue a bearer and append only its safe metadata to the security ledger and
/// event log. The caller encrypts the original response in its replay receipt.
pub(crate) async fn issue(
    scope: &WorkspaceScope,
    actor: &str,
    input: Issue,
    events: &EventLog,
) -> laravel::Result<Value> {
    let expires = input.expiry()?;
    let actions = input.scopes.actions.unwrap_or_else(|| OPERATIONS.to_vec());
    let models = input.scopes.models.unwrap_or_else(|| vec!["*".into()]);
    let scopes = scopes_json(&KeyScopes {
        actions: dedup(actions, |op| op.as_str().to_owned()),
        models: dedup(models, String::clone),
    });
    let second = Uuid::new_v4().simple().to_string();
    let secret = format!("ocai_live_{}{}", Uuid::new_v4().simple(), &second[..16]);
    let row = gateway::add_key(
        scope,
        NewKey {
            actor,
            name: &input.name,
            hash: hash(&secret),
            prefix: &secret[..18],
            expires,
            scopes: scopes.clone(),
        },
    )
    .await?;
    audit(scope, actor, &row, "ai_gateway.key.create", json!({
        "key_name": row.name, "key_prefix": row.key_prefix, "expires_at": expires.to_string(), "scopes": scopes,
    }), events).await?;
    let mut resource = resource(&row);
    resource["key"] = json!(secret);
    Ok(resource)
}

/// Revoke without deleting historical metadata. Both logs follow the write.
pub(crate) async fn revoke(
    scope: &WorkspaceScope,
    actor: &str,
    id: Uuid,
    events: &EventLog,
) -> laravel::Result<()> {
    gateway::mutate(scope, async || {
        let row = gateway::revoke(scope, id).await?;
        audit(
            scope,
            actor,
            &row,
            "ai_gateway.key.revoke",
            json!({"key_name": row.name, "key_prefix": row.key_prefix}),
            events,
        )
        .await
    })
    .await
}

async fn audit(
    scope: &WorkspaceScope,
    actor: &str,
    row: &GatewayKey,
    action: &str,
    details: Value,
    events: &EventLog,
) -> laravel::Result<()> {
    record(
        scope,
        LedgerEntry {
            workspace_id: scope.id().to_string(),
            sequence: 0,
            kind: EntryKind::SecurityChange,
            action: action.to_owned(),
            effect: Effect::Allow,
            reason_code: "security_change".into(),
            reason: None,
            actor_type: "human".into(),
            actor_id: Some(actor.into()),
            on_behalf_of_id: None,
            resource_type: Some("ai_gateway_key".into()),
            resource_id: Some(row.id.to_string()),
            policy_version: opencompany_authz::VERSION.into(),
            policy_hash: opencompany_authz::policy_hash()?,
            correlation_id: None,
            run_id: None,
            details,
            trace: None,
            occurred_at: Timestamp::now().to_string(),
        },
    )
    .await?;
    let mut event = EventEnvelope::new(
        action.parse()?,
        ID.parse()?,
        EventActor {
            kind: ActorType::Human,
            id: Some(actor.parse()?),
        },
        EventAudience::Internal,
    );
    event.source_ref = Some(row.id.to_string().parse()?);
    event.payload = Some(json!({"key_id": row.id}));
    events.append_current(scope, event).await?;
    Ok(())
}

async fn record(scope: &WorkspaceScope, entry: LedgerEntry) -> laravel::Result<()> {
    AuthorizationLedger::record(scope, entry).await?;
    Ok(())
}

fn dedup<T>(items: Vec<T>, key: impl Fn(&T) -> String) -> Vec<T> {
    let mut seen = BTreeSet::new();
    items
        .into_iter()
        .filter(|item| seen.insert(key(item)))
        .collect()
}

/// Legacy extra or missing scope fields fail closed within each list.
pub(crate) fn scopes(row: &GatewayKey) -> KeyScopes {
    row.scopes
        .as_ref()
        .and_then(|value| serde_json::from_value(value.0.clone()).ok())
        .unwrap_or_default()
}

fn scopes_json(scopes: &KeyScopes) -> Value {
    json!({
        "actions": scopes.actions.iter().filter(|action| **action != GatewayOperation::Unknown).map(|op| op.as_str()).collect::<Vec<_>>(),
        "models": scopes.models,
    })
}

pub(crate) fn resource(row: &GatewayKey) -> Value {
    json!({
        "id": row.id, "name": row.name, "masked_key": format!("{}{}...", row.key_prefix, "*".repeat(28)),
        "scopes": scopes_json(&scopes(row)), "created_by_user_id": row.created_by_user_id,
        "last_used_at": row.last_used_at.map(|ts| ts.to_string()),
        "expires_at": row.expires_at.map(|ts| ts.to_string()),
        "revoked_at": row.revoked_at.map(|ts| ts.to_string()),
        "created_at": row.created_at.map(|ts| ts.to_string()),
    })
}

pub(crate) fn hash(secret: &str) -> String {
    hex::encode(Sha256::digest(secret.as_bytes()))
}

/// Check the operation and model with the shared policy engine before any
/// provider call. Persist its denial using the authorization ledger's normal format.
pub(crate) async fn decide(
    scope: &WorkspaceScope,
    key: &GatewayKey,
    operation: GatewayOperation,
    model_id: Option<&str>,
) -> laravel::Result<opencompany_authz::Decision> {
    let workspace = global_tables::scoped_workspace_policy(scope).await?;
    let actor = key.id.to_string();
    let resource = Resource {
        id: model_id.unwrap_or(&workspace.id).into(),
        workspace_id: Some(workspace.id.clone()),
        kind: if model_id.is_some() {
            ResourceKind::AiModel
        } else {
            ResourceKind::Workspace
        },
    };
    let now = Timestamp::now().to_string();
    let facts = Facts {
        now: Some(now.clone()),
        workspace,
        resource: Some(resource),
        context: Context::Gateway { operation },
        actors: BTreeMap::from([(
            actor.clone(),
            Actor::ApiKey(ApiKey {
                workspace_id: key.workspace_id.to_string(),
                revoked: key.revoked_at.is_some(),
                expires_at: key.expires_at.map(|time| time.to_string()),
                scopes: scopes(key),
            }),
        )]),
    };
    let action = "ai_gateway.invoke";
    let decision = opencompany_authz::decide(
        &Request {
            workspace: Some(scope.id().to_string()),
            actor: Some(actor.clone()),
            action: action.into(),
            ..Request::default()
        },
        &facts,
    );
    if opencompany_authz::audit_mode(action).records(decision.effect) {
        record(
            scope,
            LedgerEntry {
                workspace_id: scope.id().to_string(),
                sequence: 0,
                kind: EntryKind::Decision,
                action: action.into(),
                effect: decision.effect,
                reason_code: decision.reason_code.into(),
                reason: Some(decision.reason.clone()),
                actor_type: "api_key".into(),
                actor_id: Some(actor),
                on_behalf_of_id: None,
                resource_type: Some(
                    if model_id.is_some() {
                        "ai_model"
                    } else {
                        "workspace"
                    }
                    .into(),
                ),
                resource_id: facts.resource.map(|resource| resource.id),
                policy_version: decision.policy_version.into(),
                policy_hash: opencompany_authz::policy_hash()?,
                correlation_id: None,
                run_id: None,
                details: json!({"context": {"operation": operation.as_str()}}),
                trace: Some(decision.trace.clone()),
                occurred_at: now,
            },
        )
        .await?;
    }
    Ok(decision)
}

/// Preserve provider cost and usage in the workspace ledger without prompts.
pub(crate) async fn complete(
    scope: &WorkspaceScope,
    provider: &ResolvedProvider,
    purpose: &str,
    usage: Usage,
    metadata: &ResponseMetadata,
    started: Instant,
) -> laravel::Result<()> {
    record_gateway_usage(
        scope,
        purpose,
        TurnUsage {
            requested_provider: &provider.requested_provider,
            requested_model: &provider.requested_model,
            resolved_provider: &provider.client.provider().info().id,
            resolved_model: &provider.model,
            usage,
            metadata,
            tool_calls: 0,
            generation_time_ms: started.elapsed().as_millis(),
            estimated_cost: provider
                .model_info
                .pricing
                .as_ref()
                .and_then(|rates| rates.estimate(usage)),
        },
    )
    .await
}
