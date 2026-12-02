//! Governed MCP server settings and discovery endpoints.

use laravel::{
    container::Inject,
    http::{Json, Request, StatusCode},
    routing::Params,
    str::Uuid,
};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::{
    domains::integrations::{
        authorize,
        mcp::{self, Input, Mcp, Operation},
    },
    http::{
        api_v1::CursorPage,
        auth::{AuthorizedWorkspace, Principal},
    },
    models::integrations::mcp as rows,
};

use super::{input, page::page, parse};

#[derive(Deserialize)]
pub(crate) struct Target {
    server: String,
}

/// List scoped server definitions, withholding secrets and unsafe URL parts.
pub(crate) async fn index(
    workspace: AuthorizedWorkspace,
    principal: Principal,
    request: Request,
) -> laravel::Result<Json<CursorPage<Value>>> {
    authorize(&workspace, &principal, "settings.read")?;
    let result = page(
        &request,
        rows::list(workspace.scope()).await?,
        |row| (row.name.clone(), row.id.clone()),
        |(name, id)| {
            name.chars().count() <= 255 && !name.contains('\0') && Uuid::parse_str(id).is_ok()
        },
    )?;
    let data = result
        .data
        .iter()
        .map(mcp::resource)
        .collect::<laravel::Result<_>>()?;
    Ok(Json(CursorPage {
        data,
        meta: result.meta,
    }))
}

/// Describe one scoped server.
pub(crate) async fn show(
    workspace: AuthorizedWorkspace,
    principal: Principal,
    Params(target): Params<Target>,
) -> laravel::Result<Json<Value>> {
    authorize(&workspace, &principal, "settings.read")?;
    Ok(Json(mcp::resource(
        &rows::load_server(workspace.scope(), &target.server).await?,
    )?))
}

/// Register a replayable definition, even when upstream discovery fails.
pub(crate) async fn register_server(
    workspace: AuthorizedWorkspace,
    principal: Principal,
    service: Inject<Mcp>,
    request: Request,
) -> laravel::Result<(StatusCode, Json<Value>)> {
    authorize(&workspace, &principal, "settings.update")?;
    let body = input(&request, false)?;
    let fields = validated(body.clone(), Operation::Create)?;
    let scope = workspace.scope();
    let result = super::idempotent(
        scope,
        &principal,
        &request,
        &body,
        (StatusCode::CREATED, 86400),
        || async { service.create(scope, fields).await },
    )
    .await?;
    Ok((StatusCode::CREATED, Json(result)))
}

/// Patch only the named workspace-local definition.
pub(crate) async fn patch(
    workspace: AuthorizedWorkspace,
    principal: Principal,
    service: Inject<Mcp>,
    Params(target): Params<Target>,
    request: Request,
) -> laravel::Result<Json<Value>> {
    authorize(&workspace, &principal, "settings.update")?;
    let scope = workspace.scope();
    rows::load_server(scope, &target.server).await?;
    let fields = validated(input(&request, false)?, Operation::Patch)?;
    Ok(Json(service.edit(scope, &target.server, fields).await?))
}

/// Remove a workspace definition and the rules that referenced its tools.
pub(crate) async fn remove(
    workspace: AuthorizedWorkspace,
    principal: Principal,
    Params(target): Params<Target>,
) -> laravel::Result<StatusCode> {
    authorize(&workspace, &principal, "settings.update")?;
    mcp::remove(workspace.scope(), &target.server).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Probe a draft without creating or changing any records.
pub(crate) async fn check_draft(
    workspace: AuthorizedWorkspace,
    principal: Principal,
    service: Inject<Mcp>,
    request: Request,
) -> laravel::Result<StatusCode> {
    authorize(&workspace, &principal, "settings.update")?;
    let fields = validated(input(&request, false)?, Operation::DraftCheck)?;
    service.check(None, fields).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Probe the selected definition with request-local overrides.
pub(crate) async fn check(
    workspace: AuthorizedWorkspace,
    principal: Principal,
    service: Inject<Mcp>,
    Params(target): Params<Target>,
    request: Request,
) -> laravel::Result<StatusCode> {
    authorize(&workspace, &principal, "settings.update")?;
    let row = rows::load_server(workspace.scope(), &target.server).await?;
    let fields = validated(input(&request, true)?, Operation::SavedCheck)?;
    service.check(Some(&row), fields).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Refresh the cache once for this intent after resolving the target workspace.
pub(crate) async fn discover(
    workspace: AuthorizedWorkspace,
    principal: Principal,
    service: Inject<Mcp>,
    Params(target): Params<Target>,
    request: Request,
) -> laravel::Result<Json<Value>> {
    authorize(&workspace, &principal, "settings.update")?;
    let scope = workspace.scope();
    rows::load_server(scope, &target.server).await?;
    let result = super::idempotent(
        scope,
        &principal,
        &request,
        &json!({}),
        (StatusCode::OK, 86400),
        || async { service.discover(scope, &target.server).await },
    )
    .await?;
    Ok(Json(result))
}

fn validated(body: Value, operation: Operation) -> laravel::Result<Input> {
    let fields: Input = parse(body)?;
    fields.validate(operation)?;
    Ok(fields)
}
