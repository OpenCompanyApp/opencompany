//! Governed MCP server settings and discovery endpoints.

use laravel::{
    container::Inject,
    http::{HeaderValue, Json, Request, Response, StatusCode},
    routing::Params,
    str::Uuid,
};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::{
    domains::events::EventLog,
    domains::integrations::{
        authorize,
        mcp::{self, Input, Mcp, OAuthBrowser, Operation},
    },
    http::{
        api_v1::CursorPage,
        auth::{Authentication, AuthorizedWorkspace, Principal},
    },
    models::{global_tables, integrations::mcp as rows},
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
    service.check(workspace.scope(), None, fields).await?;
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
    service.check(workspace.scope(), Some(&row), fields).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Store exact reviewed hashes using a human's workspace settings authority.
pub(crate) async fn approvals(
    workspace: AuthorizedWorkspace,
    principal: Principal,
    events: Inject<EventLog>,
    Params(target): Params<Target>,
    request: Request,
) -> laravel::Result<Json<Value>> {
    authorize(&workspace, &principal, "settings.update")?;
    let pins = parse(input(&request, false)?)?;
    Ok(Json(
        mcp::save_approvals(
            workspace.scope(),
            &target.server,
            principal.id(),
            &events,
            pins,
        )
        .await?,
    ))
}

/// Begin an OAuth exchange from an authorized browser session. Neither the
/// response nor its URL is committed to an API replay receipt.
pub(crate) async fn oauth_start(
    workspace: AuthorizedWorkspace,
    principal: Principal,
    service: Inject<Mcp>,
    Params(target): Params<Target>,
    request: Request,
) -> laravel::Result<Response> {
    authorize(&workspace, &principal, "settings.update")?;
    let browser = oauth_browser(&principal, &request)?;
    let url = service
        .oauth_start(workspace.scope(), &target.server, browser)
        .await?;
    Ok(super::created_secret(json!({"authorization_url":url})))
}

/// Restore the same actor, session, and workspace for an OAuth callback before
/// passing its code to the credential broker.
pub(crate) async fn oauth_callback(
    principal: Principal,
    service: Inject<Mcp>,
    request: Request,
) -> laravel::Result<Response> {
    let browser = oauth_browser(&principal, &request)?;
    let not_found = || laravel::abort(404);
    let query = request
        .uri()
        .query()
        .filter(|query| query.len() <= 8192)
        .ok_or_else(not_found)?;
    let mut states =
        url::form_urlencoded::parse(query.as_bytes()).filter(|(name, _)| name == "state");
    let (_, state) = states
        .next()
        .filter(|(_, state)| !state.is_empty() && state.len() <= 256)
        .ok_or_else(not_found)?;
    if states.next().is_some() {
        return Err(not_found());
    }
    let digest = mcp::oauth_digest(&state);
    let (id, server) =
        global_tables::mcp_callback_target(&digest, &browser.session, &browser.actor)
            .await?
            .ok_or_else(not_found)?;
    let workspace = AuthorizedWorkspace::read(&principal, id).await?;
    authorize(&workspace, &principal, "settings.update")?;
    service
        .oauth_complete(workspace.scope(), &server, browser, &state, query)
        .await?;
    let mut response = Response::new(StatusCode::NO_CONTENT);
    response
        .headers_mut()
        .insert("cache-control", HeaderValue::from_static("no-store"));
    response
        .headers_mut()
        .insert("referrer-policy", HeaderValue::from_static("no-referrer"));
    Ok(response)
}

fn oauth_browser(principal: &Principal, request: &Request) -> laravel::Result<OAuthBrowser> {
    if !matches!(principal.authentication(), Authentication::Session) {
        return Err(laravel::abort(403));
    }
    Ok(OAuthBrowser {
        actor: principal.id().into(),
        session: mcp::oauth_digest(&request.session()?.id()),
    })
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
