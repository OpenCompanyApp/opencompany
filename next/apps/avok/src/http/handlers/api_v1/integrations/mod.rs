//! API v1 wire adapters for workspace integration administration.

pub(crate) mod codex;
pub(crate) mod gateway;
pub(crate) mod mcp;
pub(crate) mod memory;
mod page;
pub(crate) mod providers;
pub(crate) mod telegram;

use laravel::http::Request;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

use crate::domains::integrations::invalid;

/// Decode only the JSON request body, keeping URL parameters out of settings.
fn input(request: &Request, optional: bool) -> laravel::Result<Value> {
    if optional && request.content().is_some_and(|body| body.is_empty()) {
        return Ok(json!({}));
    }
    let body: Value = request
        .json()
        .map_err(|_| invalid("body", "Supply the documented JSON object."))?;
    if !body.is_object() {
        return Err(invalid("body", "Supply the documented JSON object."));
    }
    Ok(body)
}

/// Apply the operation's typed input shape after reading its JSON object.
fn parse<T: DeserializeOwned>(body: Value) -> laravel::Result<T> {
    serde_json::from_value(body).map_err(|_| invalid("body", "Supply the documented JSON fields."))
}

/// Only the issuing response can carry bearer or OAuth challenge material.
fn created_secret(body: Value) -> laravel::http::Response {
    use laravel::http::{HeaderValue, Json, Response, StatusCode};
    let mut response = Response::new((StatusCode::CREATED, Json(body)));
    response
        .headers_mut()
        .insert("cache-control", HeaderValue::from_static("no-store"));
    response
}

/// Reuse the common API replay claim with a protected response body. The caller
/// must authorize actor and path resources before calling this helper.
async fn idempotent<F: Future<Output = laravel::Result<Value>> + Send>(
    scope: &crate::models::workspace_scope::WorkspaceScope,
    principal: &crate::http::auth::Principal,
    request: &Request,
    payload: &Value,
    (status, seconds): (laravel::http::StatusCode, i64),
    operation: impl FnOnce() -> F + Send,
) -> laravel::Result<Value> {
    let (_, laravel::http::Json(body)) = super::replay::command_with(
        scope,
        principal.id(),
        request,
        payload,
        super::replay::ReplayMode::Encrypted { seconds },
        || Box::pin(async move { Ok((status, laravel::http::Json(operation().await?))) }),
    )
    .await?;
    Ok(body)
}
