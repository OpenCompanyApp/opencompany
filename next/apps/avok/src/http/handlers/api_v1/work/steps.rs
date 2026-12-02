//! Public views and manual edits of execution steps.

use axum::{
    Json as RawJson,
    extract::{
        Query,
        rejection::{JsonRejection, QueryRejection},
    },
};
use laravel::{
    http::{HeaderMap, Json, StatusCode},
    routing::Params,
    str::Uuid,
};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::{
    domains::{
        chat::not_found,
        work::{WorkAccess, conflict, tasks},
    },
    http::{
        api_v1::CursorPage,
        auth::{AuthorizedWorkspace, Principal},
        handlers::api_v1::chat::pagination,
    },
    models::{
        runtime::{RunTask, ToolStep},
        work::{replay, tasks as repository},
    },
};

use super::{Page, body, key, one_of, query, tasks::TaskPath, text};

const KINDS: &[&str] = &["action", "decision", "approval", "sub_task", "message"];

#[derive(Deserialize)]
pub(crate) struct Path {
    task: String,
    step: String,
}

impl Path {
    fn ids(&self) -> laravel::Result<(Uuid, Uuid)> {
        Ok((
            self.task.parse().map_err(|_| not_found())?,
            self.step.parse().map_err(|_| not_found())?,
        ))
    }
}

/// Read the trace in execution order with a deterministic tie breaker.
pub(crate) async fn index(
    workspace: AuthorizedWorkspace,
    principal: Principal,
    Params(path): Params<TaskPath>,
    input: Result<Query<Page>, QueryRejection>,
) -> laravel::Result<Json<CursorPage<Value>>> {
    let input = query(input)?;
    let limit = input.limit()?;
    let cursor = input.cursor.as_deref();
    pagination::validate_timestamp_cursor(cursor, "task_steps", true)?;
    let access = WorkAccess::new(&workspace, &principal);
    let task = tasks::visible(&access, path.id()?).await?;
    let page = repository::steps(access.scope(), task.id)
        .filter(ToolStep::created_at.is_not_null())
        .order_by(ToolStep::created_at.expr().asc())
        .order_by(ToolStep::id.asc())
        .cursor_paginate(limit)
        .cursor(cursor)
        .await?;
    let meta = pagination::metadata(&page);
    Ok(Json(CursorPage {
        data: page.items().iter().map(tasks::step_resource).collect(),
        meta,
    }))
}

/// Return a step only if it belongs to the task from the URL.
pub(crate) async fn show(
    workspace: AuthorizedWorkspace,
    principal: Principal,
    Params(path): Params<Path>,
) -> laravel::Result<Json<Value>> {
    let access = WorkAccess::new(&workspace, &principal);
    let (task, step) = path.ids()?;
    let (_, row) = resolve(&access, task, step).await?;
    Ok(Json(tasks::step_resource(&row)))
}

/// Append one manual step, even if the request must be retried.
pub(crate) async fn store_step(
    workspace: AuthorizedWorkspace,
    principal: Principal,
    Params(path): Params<TaskPath>,
    headers: HeaderMap,
    input: Result<RawJson<Value>, JsonRejection>,
) -> laravel::Result<(StatusCode, Json<Value>)> {
    let fields = body(input, &["description", "step_type"])?;
    let description = text(&fields, "description", usize::MAX)?;
    let kind = if fields.contains_key("step_type") {
        one_of(text(&fields, "step_type", 255)?, "step_type", KINDS)?
    } else {
        "action"
    };
    let access = WorkAccess::new(&workspace, &principal);
    let scope = access.scope();
    let task = path.id()?;
    tasks::visible(&access, task).await?;
    let result = replay(
        scope,
        principal.id(),
        &format!("POST /tasks/{task}/steps"),
        key(&headers)?,
        &json!(&fields),
        201,
        async {
            let row = tasks::visible(&access, task).await?;
            let step = repository::add_step(scope, task, description, kind).await?;
            tasks::emit(&access, &row, "progress").await?;
            Ok(tasks::step_resource(&step))
        },
    )
    .await?;
    Ok((StatusCode::CREATED, Json(result)))
}

/// Edit a manual step's human-authored descriptive fields.
pub(crate) async fn patch_step(
    workspace: AuthorizedWorkspace,
    principal: Principal,
    Params(path): Params<Path>,
    input: Result<RawJson<Value>, JsonRejection>,
) -> laravel::Result<Json<Value>> {
    let fields = body(input, &["description", "step_type"])?;
    let description = fields
        .contains_key("description")
        .then(|| text(&fields, "description", usize::MAX))
        .transpose()?;
    let kind = fields
        .contains_key("step_type")
        .then(|| one_of(text(&fields, "step_type", 255)?, "step_type", KINDS))
        .transpose()?;
    let access = WorkAccess::new(&workspace, &principal);
    write(&access, path, description, kind, false).await
}

/// Complete a manual step at most once.
pub(crate) async fn complete(
    workspace: AuthorizedWorkspace,
    principal: Principal,
    Params(path): Params<Path>,
) -> laravel::Result<Json<Value>> {
    let access = WorkAccess::new(&workspace, &principal);
    write(&access, path, None, None, true).await
}

async fn resolve(
    access: &WorkAccess<'_>,
    task: Uuid,
    step: Uuid,
) -> laravel::Result<(RunTask, ToolStep)> {
    let task = tasks::visible(access, task).await?;
    let row = repository::step(access.scope(), task.id, step)
        .await?
        .ok_or_else(not_found)?;
    Ok((task, row))
}

async fn write(
    access: &WorkAccess<'_>,
    path: Path,
    description: Option<&str>,
    kind: Option<&str>,
    complete: bool,
) -> laravel::Result<Json<Value>> {
    let (task, step) = path.ids()?;
    let scope = access.scope();
    let value = scope
        .serialize(async || {
            let (task, row) = resolve(access, task, step).await?;
            if complete && row.status == "completed" {
                return Ok(tasks::step_resource(&row));
            }
            // Runtime checkpoints are evidence of executions, not editable plan steps.
            if row.tool_invocation_id.is_some() {
                return Err(conflict("Runtime-owned execution steps are read only."));
            }
            let row = repository::write_step(scope, &row, description, kind, complete).await?;
            tasks::emit(access, &task, "progress").await?;
            Ok(tasks::step_resource(&row))
        })
        .await?;
    Ok(Json(value))
}
