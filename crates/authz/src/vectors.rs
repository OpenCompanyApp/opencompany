//! Adapter from the shared JSON fixture format to the typed engine API.

use std::collections::BTreeMap;

use serde::Deserialize;
use serde_json::Value;

use crate::facts::{
    Actor, Context, Facts, GatewayOperation, MemberRole, Request, Resource, Workspace,
};

/// Shared PHP/Rust decision-vector format recognized by the conformance test.
pub const FORMAT: &str = "opencompany.authz.vectors/v1";

/// Decode one case, applying overrides before reading the action's context.
///
/// Objects merge recursively, and arrays/scalars/null replace. PHP decodes
/// empty objects into empty arrays, so v1 uses an empty object override to
/// clear a map (notably the gateway scopes case).
pub fn facts(request: &Request, mut base: Value, overrides: Value) -> serde_json::Result<Facts> {
    if !overrides.is_null() {
        merge(&mut base, overrides);
    }
    let raw: RawFacts = serde_json::from_value(base)?;
    let context = decode_context(&request.action, raw.context)?;

    Ok(Facts {
        now: raw.now,
        workspace: raw.workspace,
        actors: raw.actors,
        resource: raw.resource,
        context,
    })
}

#[derive(Deserialize)]
struct RawFacts {
    now: Option<String>,
    #[serde(default)]
    workspace: Workspace,
    #[serde(default)]
    actors: BTreeMap<String, Actor>,
    resource: Option<Resource>,
    #[serde(default)]
    context: Value,
}

/// Interpret action-specific fields after the complete facts snapshot is merged.
fn decode_context(action: &str, value: Value) -> serde_json::Result<Context> {
    #[derive(Deserialize)]
    struct Fields {
        target_in_workspace: Option<bool>,
        manager_id: Option<String>,
        role: Option<MemberRole>,
        #[serde(default)]
        operation: GatewayOperation,
        allowed_folders: Option<Vec<String>>,
        denied_folders: Option<Vec<String>>,
        shared_folder: Option<String>,
    }

    let value = if value.is_null() {
        Value::Object(Default::default())
    } else {
        value
    };
    if action == "tool.invoke" {
        return serde_json::from_value(value).map(Context::Tool);
    }

    let fields: Fields = serde_json::from_value(value)?;
    Ok(match action {
        "channel.manage_members" => Context::ChannelManageMembers {
            target_in_workspace: fields.target_in_workspace.unwrap_or(true),
        },
        "agent.create" => Context::AgentCreate {
            manager_id: fields.manager_id,
        },
        "member.update_role" => Context::MemberUpdateRole { role: fields.role },
        "ai_gateway.invoke" => Context::Gateway {
            operation: fields.operation,
        },
        _ if action.starts_with("document.")
            && (fields.allowed_folders.is_some() || fields.denied_folders.is_some()) =>
        {
            Context::DocumentRuntime {
                allowed_folders: fields.allowed_folders.unwrap_or_default(),
                denied_folders: fields.denied_folders.unwrap_or_default(),
                shared_folder: fields.shared_folder,
            }
        }
        _ => Context::None,
    })
}

/// Mirror the override semantics of the existing v1 PHP runner.
fn merge(base: &mut Value, overrides: Value) {
    match (base, overrides) {
        (Value::Object(base), Value::Object(overrides)) if !overrides.is_empty() => {
            for (key, value) in overrides {
                merge(base.entry(key).or_insert(Value::Null), value);
            }
        }
        (base, value) => *base = value,
    }
}
