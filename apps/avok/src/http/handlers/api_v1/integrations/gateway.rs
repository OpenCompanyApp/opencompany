//! Gateway model exposure and bearer-key management through the v1 contract.

use laravel::{
    container::Inject,
    http::{Json, Request, Response, StatusCode},
    routing::Params,
    str::Uuid,
};
use serde::Deserialize;
use serde_json::Value;

use crate::{
    domains::{
        events::EventLog,
        integrations::{
            authorize,
            gateway::{self, Issue, Settings},
            invalid,
        },
    },
    http::{
        api_v1::CursorPage,
        auth::{AuthorizedWorkspace, Principal},
    },
    models::integrations::gateway as keys,
};

use super::{created_secret, input, page::page, parse};

#[derive(Deserialize)]
pub(crate) struct Target {
    key: String,
}

/// Read the exposure switch and model whitelist.
pub(crate) async fn settings(
    workspace: AuthorizedWorkspace,
    principal: Principal,
) -> laravel::Result<Json<Settings>> {
    authorize(&workspace, &principal, "ai_gateway.manage")?;
    Ok(Json(gateway::settings(workspace.scope()).await?))
}

/// Replace the workspace's exposure settings atomically.
pub(crate) async fn replace(
    workspace: AuthorizedWorkspace,
    principal: Principal,
    request: Request,
) -> laravel::Result<Json<Settings>> {
    authorize(&workspace, &principal, "ai_gateway.manage")?;
    Ok(Json(
        gateway::replace(workspace.scope(), parse(input(&request, false)?)?).await?,
    ))
}

/// List key metadata with optional revoked history. Bearers never appear here.
pub(crate) async fn index(
    workspace: AuthorizedWorkspace,
    principal: Principal,
    request: Request,
) -> laravel::Result<Json<CursorPage<Value>>> {
    authorize(&workspace, &principal, "ai_gateway.manage")?;
    let query = request.uri().query().unwrap_or_default();
    let include =
        url::form_urlencoded::parse(query.as_bytes()).find(|(key, _)| key == "include_revoked");
    let include_revoked = match include.as_ref().map(|(_, value)| value.as_ref()) {
        Some("true" | "1") => true,
        None | Some("false" | "0") => false,
        _ => return Err(invalid("include_revoked", "Enter a boolean.")),
    };
    let rows = page(
        &request,
        keys::list(workspace.scope(), include_revoked).await?,
        |row| {
            (
                -row.created_at.map_or(i64::MIN + 1, |ts| ts.as_second()),
                std::cmp::Reverse(row.id),
            )
        },
        |(stamp, _)| {
            *stamp == i64::MAX
                || laravel::time::Timestamp::from_second(stamp.saturating_neg()).is_ok()
        },
    )?;
    let data = rows.data.iter().map(gateway::resource).collect();
    Ok(Json(CursorPage {
        data,
        meta: rows.meta,
    }))
}

/// Issue a bearer with a no-store response and encrypted replay receipt.
pub(crate) async fn issue(
    workspace: AuthorizedWorkspace,
    principal: Principal,
    events: Inject<EventLog>,
    request: Request,
) -> laravel::Result<Response> {
    authorize(&workspace, &principal, "ai_gateway.manage")?;
    let body = input(&request, false)?;
    let fields: Issue = parse(body.clone())?;
    fields.validate()?;
    let scope = workspace.scope();
    let result = super::idempotent(
        scope,
        &principal,
        &request,
        &body,
        (StatusCode::CREATED, 86400),
        || async { gateway::issue(scope, principal.id(), fields, &events).await },
    )
    .await?;
    Ok(created_secret(result))
}

/// Revoke a visible key while preserving its historical identifier and scopes.
pub(crate) async fn revoke(
    workspace: AuthorizedWorkspace,
    principal: Principal,
    events: Inject<EventLog>,
    Params(target): Params<Target>,
) -> laravel::Result<StatusCode> {
    authorize(&workspace, &principal, "ai_gateway.manage")?;
    let id = Uuid::parse_str(&target.key).map_err(|_| laravel::abort(404))?;
    gateway::revoke(workspace.scope(), principal.id(), id, &events).await?;
    Ok(StatusCode::NO_CONTENT)
}
