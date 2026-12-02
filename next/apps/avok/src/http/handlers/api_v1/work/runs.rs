//! Public durable-run reads and the governed revert command.

use axum::extract::{Query, rejection::QueryRejection};
use laravel::{
    http::{HeaderMap, Json},
    routing::Params,
    str::Uuid,
};
use serde::Deserialize;
use serde_json::Value;

use super::{Page, key, query};
use crate::{
    domains::{
        chat::not_found,
        work::{WorkAccess, runs, tasks::run_resource},
    },
    http::{
        api_v1::CursorPage,
        auth::{AuthorizedWorkspace, Principal},
        handlers::api_v1::chat::pagination,
    },
    models::{
        runtime::AgentRun,
        work::{replay, tasks as repository},
    },
};

#[derive(Deserialize)]
pub(crate) struct Path {
    run: String,
}

/// List durable runs visible through the same governing channel as the task.
pub(crate) async fn index(
    workspace: AuthorizedWorkspace,
    principal: Principal,
    input: Result<Query<Page>, QueryRejection>,
) -> laravel::Result<Json<CursorPage<Value>>> {
    let input = query(input)?;
    let limit = input.limit()?;
    let cursor = input.cursor.as_deref();
    pagination::validate_timestamp_cursor(cursor, "agent_runs", true)?;
    let access = WorkAccess::new(&workspace, &principal);
    let readable = access.readable().await?;
    let page = repository::runs(access.scope(), &readable)
        .filter(AgentRun::created_at.is_not_null())
        .order_by(AgentRun::created_at.expr().desc())
        .order_by(AgentRun::id.desc())
        .cursor_paginate(limit)
        .cursor(cursor)
        .await?;
    let meta = pagination::metadata(&page);
    let mut data = Vec::new();
    for row in page.into_items() {
        match runs::visible(&access, row.id).await {
            Ok(row) => data.push(run_resource(&row)),
            Err(error) if error.status() == laravel::http::StatusCode::NOT_FOUND => {}
            Err(error) => return Err(error),
        }
    }
    Ok(Json(CursorPage { data, meta }))
}

/// Read the run without publishing its private execution journal.
pub(crate) async fn show(
    workspace: AuthorizedWorkspace,
    principal: Principal,
    Params(path): Params<Path>,
) -> laravel::Result<Json<Value>> {
    let access = WorkAccess::new(&workspace, &principal);
    let id = path.run.parse::<Uuid>().map_err(|_| not_found())?;
    Ok(Json(run_resource(&runs::visible(&access, id).await?)))
}

/// Replay the committed inverse results for the same human intent.
pub(crate) async fn revert(
    workspace: AuthorizedWorkspace,
    principal: Principal,
    Params(path): Params<Path>,
    headers: HeaderMap,
) -> laravel::Result<Json<Value>> {
    let access = WorkAccess::new(&workspace, &principal);
    let id = path.run.parse::<Uuid>().map_err(|_| not_found())?;
    runs::visible(&access, id).await?;
    let result = replay(
        access.scope(),
        principal.id(),
        &format!("POST /agent-runs/{id}/revert"),
        key(&headers)?,
        &serde_json::json!({}),
        200,
        async { runs::revert(&access, runs::visible(&access, id).await?).await },
    )
    .await?;
    Ok(Json(result))
}
