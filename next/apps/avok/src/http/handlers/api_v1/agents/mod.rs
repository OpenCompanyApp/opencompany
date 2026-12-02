//! Serve the OpenAPI Agents operations over the governed workspace domain.

mod input;

use axum::{
    Json as RawJson,
    extract::{Query, rejection::JsonRejection},
};
use laravel::{
    container::Inject,
    http::{Created, HeaderMap, Json, NoContent, Response, StatusCode},
    routing::Params,
};
use opencompany_authz::facts::Context;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::{
    domains::{
        agents::{self, AgentAccess, catalog::AgentCatalog, resources},
        chat::not_found,
        events::EventLog,
    },
    http::{
        api_v1::CursorPage,
        auth::{AuthorizedWorkspace, Principal},
    },
    models::agents::{self as records, identity},
};

use super::directory_page::{PageQuery, page};

type Body = Result<RawJson<Value>, JsonRejection>;

#[derive(Deserialize)]
pub(crate) struct AgentPath {
    agent: String,
}

#[derive(Deserialize)]
pub(crate) struct FilePath {
    agent: String,
    kind: String,
}

#[derive(Deserialize)]
pub(crate) struct GrantPath {
    agent: String,
    scope: String,
}

#[derive(Deserialize)]
pub(crate) struct AvatarPath {
    avatar: String,
}

/// Return a bounded workspace roster in display order.
pub(crate) async fn list(
    workspace: AuthorizedWorkspace,
    principal: Principal,
    Query(query): Query<PageQuery>,
) -> laravel::Result<Json<CursorPage<Value>>> {
    AgentAccess {
        workspace: &workspace,
        principal: &principal,
    }
    .authorize("agent.read", None, Context::None)
    .await??;
    let (limit, cursor) = query.validate()?;
    let rows = records::page(workspace.scope(), cursor.as_ref(), limit + 1).await?;
    let page = page(rows, cursor.as_ref(), limit, |row| (&row.name, &row.id))?;
    Ok(Json(CursorPage {
        data: page.data.iter().map(resources::agent).collect(),
        meta: page.meta,
    }))
}

/// Read the agent's canonical profile.
pub(crate) async fn show(
    workspace: AuthorizedWorkspace,
    principal: Principal,
    Params(path): Params<AgentPath>,
) -> laravel::Result<Json<Value>> {
    let row = agents::read(
        &AgentAccess {
            workspace: &workspace,
            principal: &principal,
        },
        &path.agent,
    )
    .await?;
    Ok(Json(resources::agent(&row)))
}

/// Return the safe workspace model picker on the same catalog as validation.
pub(crate) async fn models(
    workspace: AuthorizedWorkspace,
    principal: Principal,
    catalog: Inject<AgentCatalog>,
) -> laravel::Result<Json<Value>> {
    AgentAccess {
        workspace: &workspace,
        principal: &principal,
    }
    .authorize("agent.read", None, Context::None)
    .await??;
    Ok(Json(
        json!({"models": catalog.options(workspace.scope()).await?}),
    ))
}

/// Provision an agent with the required replay key.
pub(crate) async fn provision(
    workspace: AuthorizedWorkspace,
    principal: Principal,
    catalog: Inject<AgentCatalog>,
    log: Inject<EventLog>,
    headers: HeaderMap,
    body: Body,
) -> laravel::Result<Created<Value>> {
    let input = input::body(body)?.create()?;
    let key = input::key(&headers)?;
    let result = agents::provision(
        &AgentAccess {
            workspace: &workspace,
            principal: &principal,
        },
        &catalog,
        &log,
        input,
        key,
    )
    .await?;
    Ok(Created(result))
}

/// Update only the supplied profile settings.
pub(crate) async fn edit_profile(
    workspace: AuthorizedWorkspace,
    principal: Principal,
    Params(path): Params<AgentPath>,
    catalog: Inject<AgentCatalog>,
    log: Inject<EventLog>,
    body: Body,
) -> laravel::Result<Json<Value>> {
    let input = input::body(body)?.profile()?;
    let row = agents::edit_profile(
        &AgentAccess {
            workspace: &workspace,
            principal: &principal,
        },
        &catalog,
        &log,
        &path.agent,
        input,
    )
    .await?;
    Ok(Json(resources::agent(&row)))
}

/// Remove a managed agent while preserving retained workspace history.
pub(crate) async fn remove(
    workspace: AuthorizedWorkspace,
    principal: Principal,
    Params(path): Params<AgentPath>,
    log: Inject<EventLog>,
) -> laravel::Result<NoContent> {
    agents::remove(
        &AgentAccess {
            workspace: &workspace,
            principal: &principal,
        },
        &log,
        &path.agent,
    )
    .await?;
    Ok(NoContent)
}

/// List the fixed files for the agent's authorized prompt tree.
pub(crate) async fn files(
    workspace: AuthorizedWorkspace,
    principal: Principal,
    Params(path): Params<AgentPath>,
) -> laravel::Result<Json<Value>> {
    let row = agents::read(
        &AgentAccess {
            workspace: &workspace,
            principal: &principal,
        },
        &path.agent,
    )
    .await?;
    let files = identity::files(workspace.scope(), &row)
        .await?
        .into_iter()
        .map(resources::file)
        .collect::<Vec<_>>();
    Ok(Json(json!({"files": files})))
}

/// Replace one fixed identity slot.
pub(crate) async fn replace_file(
    workspace: AuthorizedWorkspace,
    principal: Principal,
    Params(path): Params<FilePath>,
    log: Inject<EventLog>,
    body: Body,
) -> laravel::Result<Json<Value>> {
    let content = input::body(body)?.content()?;
    let doc = agents::replace_identity(
        &AgentAccess {
            workspace: &workspace,
            principal: &principal,
        },
        &log,
        &path.agent,
        &path.kind,
        &content,
    )
    .await?;
    Ok(Json(resources::file(doc)))
}

/// Replace the admin-managed tool override set.
pub(crate) async fn tools(
    workspace: AuthorizedWorkspace,
    principal: Principal,
    Params(path): Params<AgentPath>,
    log: Inject<EventLog>,
    catalog: Inject<AgentCatalog>,
    body: Body,
) -> laravel::Result<NoContent> {
    let grants = input::body(body)?.tool_grants()?;
    agents::replace_grants(
        &AgentAccess {
            workspace: &workspace,
            principal: &principal,
        },
        &catalog,
        &log,
        &path.agent,
        "tool",
        grants,
    )
    .await?;
    Ok(NoContent)
}

/// Replace one admin-managed resource allowlist.
pub(crate) async fn grants(
    workspace: AuthorizedWorkspace,
    principal: Principal,
    Params(path): Params<GrantPath>,
    log: Inject<EventLog>,
    catalog: Inject<AgentCatalog>,
    body: Body,
) -> laravel::Result<NoContent> {
    let kind = match path.scope.as_str() {
        "channels" => "channel",
        "document-folders" => "folder",
        "file-folders" => "file_folder",
        "integrations" => "integration",
        _ => return Err(not_found()),
    };
    let grants = input::body(body)?.access_grants()?;
    agents::replace_grants(
        &AgentAccess {
            workspace: &workspace,
            principal: &principal,
        },
        &catalog,
        &log,
        &path.agent,
        kind,
        grants,
    )
    .await?;
    Ok(NoContent)
}

/// Read related settings using the same scoped authorization as the roster.
pub(crate) async fn overview(
    workspace: AuthorizedWorkspace,
    principal: Principal,
    Params(path): Params<AgentPath>,
) -> laravel::Result<Json<Value>> {
    Ok(Json(
        agents::overview(
            &AgentAccess {
                workspace: &workspace,
                principal: &principal,
            },
            &path.agent,
        )
        .await?,
    ))
}

/// Serve a generated immutable avatar with an explicit media type. Malformed
/// assets have an empty 404 response, independent of the Accept header.
pub(crate) async fn avatar(Params(path): Params<AvatarPath>) -> Response {
    let Some(svg) = agents::avatar::svg(&path.avatar) else {
        return Response::new(StatusCode::NOT_FOUND);
    };
    Response::new(svg).with_headers([
        ("content-type", "image/svg+xml"),
        ("x-content-type-options", "nosniff"),
        ("cache-control", "public, max-age=31536000, immutable"),
    ])
}
