//! Work API request normalization and resource adapters.

use axum::{
    Json as RawJson,
    extract::{
        Query,
        rejection::{JsonRejection, QueryRejection},
    },
};
use laravel::{
    http::{HeaderMap, StatusCode},
    validation::InvalidInput,
};
use serde::Deserialize;
use serde_json::{Map, Value};

use crate::{domains::chat::invalid, http::api_v1::CursorQuery};

pub(crate) mod activity;
pub(crate) mod approvals;
pub(crate) mod reports;
pub(crate) mod runs;
pub(crate) mod steps;
pub(crate) mod tasks;

/// Read query input without falling back to framework plain-text errors.
pub(super) fn parse_query<T>(input: Result<Query<T>, QueryRejection>) -> laravel::Result<T> {
    input
        .map(|Query(query)| query)
        .map_err(|_| invalid("query", "Invalid query parameters."))
}

/// Require a JSON object and reject server-owned and unknown fields.
fn body(
    input: Result<RawJson<Value>, JsonRejection>,
    allowed: &[&str],
) -> laravel::Result<Map<String, Value>> {
    let RawJson(Value::Object(fields)) =
        input.map_err(|_| invalid("body", "A JSON object is required."))?
    else {
        return Err(invalid("body", "A JSON object is required."));
    };
    let mut errors = InvalidInput::new();
    for field in fields
        .keys()
        .filter(|field| !allowed.contains(&field.as_str()))
    {
        errors.add(field, "This field is not allowed.");
    }
    if !errors.is_empty() {
        return Err(errors.into());
    }
    Ok(fields)
}

/// Obtain a required nonempty text field with the contract's length bound.
fn text<'a>(
    fields: &'a Map<String, Value>,
    field: &'static str,
    max: usize,
) -> laravel::Result<&'a str> {
    let value = fields
        .get(field)
        .and_then(Value::as_str)
        .filter(|v| valid_text(v, max));
    value.ok_or_else(|| {
        invalid(
            field,
            "A nonempty string within the allowed length is required.",
        )
    })
}

fn valid_text(value: &str, max: usize) -> bool {
    !value.trim().is_empty() && !value.contains('\0') && value.chars().count() <= max
}

/// Decode an optional nullable string. Callers can distinguish omission using
/// the original object's field presence.
fn nullable_text<'a>(
    fields: &'a Map<String, Value>,
    field: &'static str,
    max: usize,
) -> laravel::Result<Option<&'a str>> {
    match fields.get(field) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(value)) if !value.contains('\0') && value.chars().count() <= max => {
            Ok(Some(value))
        }
        _ => Err(invalid(field, "Invalid string.")),
    }
}

fn one_of<'a>(value: &'a str, field: &'static str, values: &[&str]) -> laravel::Result<&'a str> {
    values
        .contains(&value)
        .then_some(value)
        .ok_or_else(|| invalid(field, "Invalid value."))
}

/// Render the immediate or pending response shared by the six DELETE routes.
pub(crate) async fn trash_response(
    workspace: &crate::http::auth::AuthorizedWorkspace,
    principal: &crate::http::auth::Principal,
    target: crate::domains::work::trash::Target<'_>,
    headers: &HeaderMap,
) -> laravel::Result<axum::response::Response> {
    use axum::response::IntoResponse;
    let key = headers
        .contains_key("idempotency-key")
        .then(|| key(headers))
        .transpose()?;
    let (status, body) =
        crate::domains::work::trash::request(workspace, principal, target, key).await?;
    if status == 204 {
        Ok(StatusCode::NO_CONTENT.into_response())
    } else {
        Ok((StatusCode::ACCEPTED, RawJson(body)).into_response())
    }
}

/// Parse the opaque retry token before entering the receipt transaction.
pub(crate) fn key(headers: &HeaderMap) -> laravel::Result<&str> {
    headers
        .get("idempotency-key")
        .and_then(|value| value.to_str().ok())
        .filter(|key| {
            (1..=128).contains(&key.len())
                && key
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || b"._~-".contains(&byte))
        })
        .ok_or_else(|| {
            invalid(
                "idempotency_key",
                "A valid Idempotency-Key header is required.",
            )
        })
}

#[derive(Default, Deserialize)]
pub(crate) struct Page {
    cursor: Option<String>,
    limit: Option<String>,
}

impl Page {
    fn limit(&self) -> laravel::Result<u64> {
        let limit = self
            .limit
            .as_deref()
            .map(str::parse)
            .transpose()
            .map_err(|_| invalid("limit", "The limit must be between 1 and 100."))?;
        Ok(u64::from(
            CursorQuery {
                cursor: self.cursor.clone(),
                limit,
            }
            .validated_limit()?,
        ))
    }
}
