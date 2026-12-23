//! Installation operator routes for Codex OAuth, gated within the selected workspace.

use laravel::{
    container::Inject,
    http::{Json, Request, Response, StatusCode},
    routing::Params,
    str::Uuid,
    time::Timestamp,
};
use opencompany_ai::{AuthMode, ProviderInfo};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::{
    domains::integrations::{
        codex::{Codex, DEVICE_TTL},
        providers::{self, AiSettings},
    },
    http::auth::{AuthorizedWorkspace, Principal},
    models::global_tables,
};

#[derive(Deserialize)]
pub(crate) struct Target {
    attempt: String,
}

/// Read installation connection metadata and the Codex catalog.
pub(crate) async fn show(
    workspace: AuthorizedWorkspace,
    principal: Principal,
    codex: Inject<Codex>,
    ai: Inject<AiSettings>,
) -> laravel::Result<Json<Value>> {
    codex.authorize(&workspace, &principal).await?;
    let row = global_tables::codex_token().await?;
    let expires = row.as_ref().map(|row| row.expires_at);
    let provider = provider(&ai)?;
    let saved = providers::selected(workspace.scope(), &provider.id, None).await?;
    let resource = providers::resource(
        &providers::definition(provider),
        saved.as_ref(),
        Default::default(),
    )?;
    Ok(Json(json!({
        "authenticated": row.is_some(), "email": row.as_ref().and_then(|row| row.email.as_ref()),
        "account_id": row.as_ref().and_then(|row| row.account_id.as_ref()),
        "expires_at": expires.map(|ts| ts.to_string()),
        "updated_at": row.as_ref().and_then(|row| row.updated_at).map(|ts| ts.to_string()),
        "expired": expires.is_none_or(|ts| ts <= Timestamp::now()), "models": resource["models"],
    })))
}

/// Start or replay a short-lived, no-store device authorization response.
pub(crate) async fn start(
    workspace: AuthorizedWorkspace,
    principal: Principal,
    codex: Inject<Codex>,
    request: Request,
) -> laravel::Result<Response> {
    codex.authorize(&workspace, &principal).await?;
    let scope = workspace.scope();
    let result = super::idempotent(
        scope,
        &principal,
        &request,
        &json!({}),
        (StatusCode::CREATED, DEVICE_TTL),
        async || codex.start(scope, principal.id()).await,
    )
    .await?;
    Ok(super::created_secret(result))
}

/// Check an attempt issued to this operator in this workspace.
pub(crate) async fn poll(
    workspace: AuthorizedWorkspace,
    principal: Principal,
    codex: Inject<Codex>,
    Params(target): Params<Target>,
) -> laravel::Result<Json<Value>> {
    codex.authorize(&workspace, &principal).await?;
    let id = Uuid::parse_str(&target.attempt).map_err(|_| laravel::abort(404))?;
    Ok(Json(
        codex.poll(workspace.scope(), principal.id(), id).await?,
    ))
}

/// Clear the shared token under its installation lock.
pub(crate) async fn disconnect(
    workspace: AuthorizedWorkspace,
    principal: Principal,
    codex: Inject<Codex>,
) -> laravel::Result<StatusCode> {
    codex.authorize(&workspace, &principal).await?;
    global_tables::clear_codex_token().await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Send a bounded probe using the same refresh and transport as agent calls.
pub(crate) async fn check(
    workspace: AuthorizedWorkspace,
    principal: Principal,
    codex: Inject<Codex>,
    ai: Inject<AiSettings>,
) -> laravel::Result<StatusCode> {
    codex.authorize(&workspace, &principal).await?;
    ai.check(
        workspace.scope(),
        provider(&ai)?,
        None,
        providers::Patch::default(),
        &*codex,
    )
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

fn provider(ai: &AiSettings) -> laravel::Result<&ProviderInfo> {
    ai.catalog
        .providers()
        .find(|provider| provider.auth == AuthMode::Oauth)
        .ok_or_else(|| laravel::abort(404))
}
