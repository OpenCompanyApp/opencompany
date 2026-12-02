//! Validate the Agents wire shape, preserving omitted fields separately from null.

use std::collections::BTreeSet;

use axum::{Json, extract::rejection::JsonRejection};
use laravel::{http::HeaderMap, time::Timestamp};
use serde_json::{Map, Value};

use crate::{
    domains::{agents::CreateAgent, chat::invalid},
    models::agents::{ProfileChanges, grants::GrantInput},
};

/// Parse JSON with the versioned validation envelope, even for the wrong body shape.
pub(super) fn body(input: Result<Json<Value>, JsonRejection>) -> laravel::Result<Input> {
    let Json(Value::Object(fields)) =
        input.map_err(|_| invalid("body", "Supply a JSON object."))?
    else {
        return Err(invalid("body", "Supply a JSON object."));
    };
    Ok(Input(fields))
}

/// Decode the documented ASCII token from the replay header.
pub(super) fn key(headers: &HeaderMap) -> laravel::Result<&str> {
    let valid = headers
        .get("idempotency-key")
        .and_then(|header| header.to_str().ok())
        .filter(|key| {
            (1..=128).contains(&key.len())
                && key.bytes().all(|byte| {
                    byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'~' | b'-')
                })
        });
    valid.ok_or_else(|| {
        invalid(
            "idempotency_key",
            "Supply an Idempotency-Key with 1 to 128 token characters.",
        )
    })
}

/// Validated top-level JSON object.
pub(super) struct Input(Map<String, Value>);

impl Input {
    /// Require agent identity and brain alongside the optional provisioning metadata.
    pub fn create(&self) -> laravel::Result<CreateAgent> {
        let identity = match self.0.get("identity") {
            Some(Value::Object(files))
                if files.keys().all(|name| {
                    matches!(name.as_str(), "identity" | "instructions" | "memory")
                }) =>
            {
                [
                    text(files.get("identity"), "identity.identity", true, None)?.flatten(),
                    text(
                        files.get("instructions"),
                        "identity.instructions",
                        true,
                        None,
                    )?
                    .flatten(),
                    text(files.get("memory"), "identity.memory", true, None)?.flatten(),
                ]
            }
            None => [None, None, None],
            _ => {
                return Err(invalid(
                    "identity",
                    "Supply an object containing identity, instructions or memory.",
                ));
            }
        };
        let agent_type = self.required("agent_type", Some(255))?;
        if !matches!(
            agent_type.as_str(),
            "general"
                | "writer"
                | "analyst"
                | "creative"
                | "researcher"
                | "coder"
                | "coordinator"
                | "workspace_manager"
        ) {
            return Err(invalid("agent_type", "Choose a supported agent type."));
        }
        Ok(CreateAgent {
            name: self.required("name", Some(255))?,
            agent_type,
            brain: self.required("brain", Some(255))?,
            current_task: self.text("current_task", true, None)?.flatten(),
            manager_id: self.text("manager_id", true, Some(255))?.flatten(),
            is_ephemeral: self.boolean("is_ephemeral")?.unwrap_or(false),
            identity,
        })
    }

    /// Reject null for non-nullable patch fields and parse UTC sleep timestamps.
    pub fn profile(&self) -> laravel::Result<ProfileChanges> {
        let status = self.text("status", false, Some(255))?.flatten();
        if status.as_deref().is_some_and(|value| {
            !matches!(value, "idle" | "working" | "offline" | "awaiting_approval")
        }) {
            return Err(invalid("status", "Choose a supported agent status."));
        }
        let sleeping_until = self
            .text("sleeping_until", true, Some(32))?
            .map(|date| {
                date.map(|value| {
                    let (whole, fraction) = value
                        .trim_end_matches('Z')
                        .split_once('.')
                        .unwrap_or((&value, ""));
                    let valid = value.ends_with('Z')
                        && whole.strip_suffix('Z').unwrap_or(whole).len() == 19
                        && value.as_bytes().get(10) == Some(&b'T')
                        && fraction.len() <= 6;
                    if !valid {
                        return Err(invalid(
                            "sleeping_until",
                            "Supply an ISO 8601 UTC timestamp.",
                        ));
                    }
                    value
                        .parse::<Timestamp>()
                        .map_err(|_| invalid("sleeping_until", "Supply an ISO 8601 UTC timestamp."))
                })
                .transpose()
            })
            .transpose()?;
        Ok(ProfileChanges {
            name: self.text("name", false, Some(255))?.flatten(),
            brain: self.text("brain", false, Some(255))?.flatten(),
            status,
            current_task: self.text("current_task", true, None)?,
            must_wait_for_approval: self.boolean("must_wait_for_approval")?,
            manager_id: self.text("manager_id", true, Some(255))?,
            sleeping_until,
            sleeping_reason: self.text("sleeping_reason", true, Some(500))?,
        })
    }

    /// Read the replacement text for the selected prompt slot.
    pub fn content(&self) -> laravel::Result<String> {
        self.required("content", None)
    }

    /// Validate distinct scope keys and require all three tool override fields.
    pub fn tool_grants(&self) -> laravel::Result<Vec<GrantInput>> {
        let mut keys = BTreeSet::new();
        self.array("grants")?
            .iter()
            .map(|value| {
                let Value::Object(grant) = value else {
                    return Err(invalid("grants", "Supply tool override objects."));
                };
                if grant.len() != 3 {
                    return Err(invalid(
                        "grants",
                        "Each grant requires scope_key, permission and requires_approval.",
                    ));
                }
                let key = text(grant.get("scope_key"), "grants", false, Some(255))?
                    .flatten()
                    .filter(|key| keys.insert(key.clone()))
                    .ok_or_else(|| invalid("grants", "Supply distinct scope keys."))?;
                let allow = match grant.get("permission").and_then(Value::as_str) {
                    Some("allow") => true,
                    Some("deny") => false,
                    _ => {
                        return Err(invalid(
                            "grants",
                            "Choose allow or deny for each permission.",
                        ));
                    }
                };
                let requires_approval = grant
                    .get("requires_approval")
                    .and_then(Value::as_bool)
                    .ok_or_else(|| invalid("grants", "Supply a boolean requires_approval."))?;
                Ok(GrantInput {
                    key,
                    allow,
                    requires_approval,
                })
            })
            .collect()
    }

    /// Validate the unique allowlist keys. Ownership is checked by the domain.
    pub fn access_grants(&self) -> laravel::Result<Vec<GrantInput>> {
        let mut keys = BTreeSet::new();
        self.array("keys")?
            .iter()
            .map(|value| {
                let key = text(Some(value), "keys", false, Some(255))?
                    .flatten()
                    .filter(|key| keys.insert(key.clone()))
                    .ok_or_else(|| invalid("keys", "Supply distinct access keys."))?;
                Ok(GrantInput {
                    key,
                    allow: true,
                    requires_approval: false,
                })
            })
            .collect()
    }

    fn required(&self, field: &'static str, max: Option<usize>) -> laravel::Result<String> {
        self.text(field, false, max)?
            .flatten()
            .ok_or_else(|| invalid(field, "This field is required."))
    }

    fn text(
        &self,
        field: &'static str,
        nullable: bool,
        max: Option<usize>,
    ) -> laravel::Result<Option<Option<String>>> {
        text(self.0.get(field), field, nullable, max)
    }

    fn boolean(&self, field: &'static str) -> laravel::Result<Option<bool>> {
        self.0
            .get(field)
            .map(|value| {
                value
                    .as_bool()
                    .ok_or_else(|| invalid(field, "Supply a boolean."))
            })
            .transpose()
    }

    fn array(&self, field: &'static str) -> laravel::Result<&Vec<Value>> {
        self.0
            .get(field)
            .and_then(Value::as_array)
            .ok_or_else(|| invalid(field, "Supply an array."))
    }
}

fn text(
    value: Option<&Value>,
    field: &'static str,
    nullable: bool,
    max: Option<usize>,
) -> laravel::Result<Option<Option<String>>> {
    match value {
        None => Ok(None),
        Some(Value::Null) if nullable => Ok(Some(None)),
        Some(Value::String(value))
            if !value.contains('\0')
                && (nullable || !value.trim().is_empty())
                && max.is_none_or(|limit| value.chars().count() <= limit) =>
        {
            Ok(Some(Some(value.clone())))
        }
        _ => Err(invalid(
            field,
            "Supply valid text within the field's length limit.",
        )),
    }
}
