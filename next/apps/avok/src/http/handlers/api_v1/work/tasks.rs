//! HTTP adapters for task metadata, lifecycle, and execution evidence.

use axum::{
    Json as RawJson,
    extract::{
        Query,
        rejection::{JsonRejection, QueryRejection},
    },
};
use laravel::{
    http::{HeaderMap, Json, NoContent, StatusCode},
    pagination::CursorPaginator,
    routing::Params,
    str::Uuid,
};
use serde::Deserialize;
use serde_json::{Map, Value, json};

use crate::{
    domains::{
        chat::{invalid, not_found},
        runtime::worker::ProcessAgentRun,
        work::{WorkAccess, tasks},
    },
    http::{
        api_v1::CursorPage,
        auth::{AuthorizedWorkspace, Principal},
        handlers::api_v1::chat::pagination,
    },
    models::{
        runtime::RunTask,
        work::{
            replay,
            tasks::{self as repository, TaskDraft},
        },
    },
};

use super::{Page, body, key, nullable_text, one_of, query, text, valid_text};

const TYPES: &[&str] = &[
    "ticket", "request", "analysis", "content", "research", "custom",
];
const PRIORITIES: &[&str] = &["low", "normal", "high", "urgent"];
const STATUSES: &[&str] = &[
    "pending",
    "active",
    "paused",
    "completed",
    "failed",
    "cancelled",
];

#[derive(Deserialize)]
pub(crate) struct TaskPath {
    task: String,
}

impl TaskPath {
    pub(super) fn id(&self) -> laravel::Result<Uuid> {
        self.task.parse().map_err(|_| not_found())
    }
}

#[derive(Deserialize)]
pub(crate) struct List {
    #[serde(flatten)]
    page: Page,
    status: Option<String>,
    agent_id: Option<String>,
    requester_id: Option<String>,
    channel_id: Option<String>,
    #[serde(rename = "type")]
    kind: Option<String>,
    priority: Option<String>,
    source: Option<String>,
    search: Option<String>,
}

/// List root tasks after applying the request filters and channel policy.
pub(crate) async fn index(
    workspace: AuthorizedWorkspace,
    principal: Principal,
    input: Result<Query<List>, QueryRejection>,
) -> laravel::Result<Json<CursorPage<Value>>> {
    let list = query(input)?;
    let limit = list.page.limit()?;
    let cursor = list.page.cursor.as_deref();
    pagination::validate_timestamp_cursor(cursor, "tasks", true)?;
    let access = WorkAccess::new(&workspace, &principal);
    let readable = access.readable().await?;
    let mut tasks =
        repository::tasks(access.scope(), &readable).filter(RunTask::parent_task_id.is_null());
    if let Some(value) = list.status.as_deref() {
        if value.len() > 63 {
            return Err(invalid("status", "Invalid status filter."));
        }
        let status = value
            .split(',')
            .map(|status| one_of(status, "status", STATUSES))
            .collect::<laravel::Result<Vec<_>>>()?;
        tasks = tasks.filter(RunTask::status.is_in(status));
    }
    for (field, value) in [
        ("agent_id", list.agent_id),
        ("requester_id", list.requester_id),
        ("channel_id", list.channel_id),
        ("type", list.kind),
        ("priority", list.priority),
        ("source", list.source),
        ("search", list.search),
    ] {
        let Some(value) = value else {
            continue;
        };
        if !valid_text(&value, 255) {
            return Err(invalid(field, "Invalid filter."));
        }
        let condition = match field {
            "agent_id" => RunTask::agent_id.eq(value),
            "requester_id" => RunTask::requester_id.eq(value),
            "channel_id" => RunTask::channel_id.eq(value),
            "type" => RunTask::kind.eq(one_of(&value, field, TYPES)?),
            "priority" => RunTask::priority.eq(one_of(&value, field, PRIORITIES)?),
            "source" => RunTask::source.eq(value),
            _ => {
                let pattern = format!("%{value}%");
                RunTask::title.like(&pattern) | RunTask::description.like(&pattern)
            }
        };
        tasks = tasks.filter(condition);
    }
    let page = tasks
        .filter(RunTask::created_at.is_not_null())
        .order_by(RunTask::created_at.expr().desc())
        .order_by(RunTask::id.desc())
        .cursor_paginate(limit)
        .cursor(cursor)
        .await?;
    task_page(&access, &readable, page).await
}

/// Return root task counters with the same visibility as the collection.
pub(crate) async fn counts(
    workspace: AuthorizedWorkspace,
    principal: Principal,
) -> laravel::Result<Json<Value>> {
    let access = WorkAccess::new(&workspace, &principal);
    let readable = access.readable().await?;
    let roots =
        || repository::tasks(access.scope(), &readable).filter(RunTask::parent_task_id.is_null());
    Ok(Json(json!({
        "total": roots().count().await?,
        "pending": roots().filter(RunTask::status.eq("pending")).count().await?,
        "active": roots().filter(RunTask::status.eq("active")).count().await?,
        "completed": roots().filter(RunTask::status.eq("completed")).count().await?,
    })))
}

/// Read a task, its visible relationships, and the runtime trace.
pub(crate) async fn show(
    workspace: AuthorizedWorkspace,
    principal: Principal,
    Params(path): Params<TaskPath>,
) -> laravel::Result<Json<Value>> {
    let access = WorkAccess::new(&workspace, &principal);
    Ok(Json(
        tasks::detail(&access, tasks::visible(&access, path.id()?).await?).await?,
    ))
}

/// List the direct children of an authorized task.
pub(crate) async fn subtasks(
    workspace: AuthorizedWorkspace,
    principal: Principal,
    Params(path): Params<TaskPath>,
    input: Result<Query<Page>, QueryRejection>,
) -> laravel::Result<Json<CursorPage<Value>>> {
    let input = query(input)?;
    let limit = input.limit()?;
    let cursor = input.cursor.as_deref();
    pagination::validate_timestamp_cursor(cursor, "tasks", true)?;
    let access = WorkAccess::new(&workspace, &principal);
    let root = tasks::visible(&access, path.id()?).await?;
    let readable = access.readable().await?;
    let page = repository::tasks(access.scope(), &readable)
        .filter(RunTask::parent_task_id.eq(root.id))
        .filter(RunTask::created_at.is_not_null())
        .order_by(RunTask::created_at.expr().asc())
        .order_by(RunTask::id.asc())
        .cursor_paginate(limit)
        .cursor(cursor)
        .await?;
    task_page(&access, &readable, page).await
}

async fn task_page(
    access: &WorkAccess<'_>,
    readable: &[String],
    page: CursorPaginator<RunTask>,
) -> laravel::Result<Json<CursorPage<Value>>> {
    let meta = pagination::metadata(&page);
    let mut data = Vec::with_capacity(page.items().len());
    for row in page.into_items() {
        data.push(tasks::summary(access, readable, &row).await?);
    }
    Ok(Json(CursorPage { data, meta }))
}

/// Validate all writable metadata with separate create and update field sets.
fn draft(fields: &Map<String, Value>, creating: bool) -> laravel::Result<TaskDraft> {
    let read = |field, limit| -> laravel::Result<_> {
        if fields.contains_key(field) {
            text(fields, field, limit).map(|s| Some(s.to_owned()))
        } else {
            Ok(None)
        }
    };
    let nullable = |field, limit| -> laravel::Result<_> {
        fields
            .contains_key(field)
            .then(|| nullable_text(fields, field, limit).map(|s| s.map(str::to_owned)))
            .transpose()
    };
    let reference = |field| -> laravel::Result<_> {
        let value = nullable(field, 255)?;
        if value
            .as_ref()
            .and_then(Option::as_ref)
            .is_some_and(|id| id.trim().is_empty())
        {
            return Err(invalid(field, "Invalid reference."));
        }
        Ok(value)
    };
    let title = if creating {
        Some(text(fields, "title", 255)?.to_owned())
    } else {
        read("title", 255)?
    };
    let kind = read("type", 255)?
        .map(|v| one_of(&v, "type", TYPES).map(str::to_owned))
        .transpose()?;
    let priority = read("priority", 255)?
        .map(|v| one_of(&v, "priority", PRIORITIES).map(str::to_owned))
        .transpose()?;
    let due = nullable("due_at", 255)?
        .map(|value| {
            value
                .map(|time| {
                    time.parse()
                        .map_err(|_| invalid("due_at", "Invalid timestamp."))
                })
                .transpose()
        })
        .transpose()?;
    Ok(TaskDraft {
        title,
        kind,
        priority,
        due,
        description: nullable("description", usize::MAX)?,
        agent: reference("agent_id")?,
        channel: reference("channel_id")?,
        parent: reference("parent_task_id")?
            .flatten()
            .map(|value| value.parse().map_err(|_| not_found()))
            .transpose()?,
        item: reference("list_item_id")?.flatten(),
    })
}

const EDITABLE: &[&str] = &[
    "title",
    "description",
    "type",
    "priority",
    "agent_id",
    "channel_id",
    "due_at",
];

/// Create a task on behalf of the authenticated human, with a durable receipt.
pub(crate) async fn store_task(
    workspace: AuthorizedWorkspace,
    principal: Principal,
    headers: HeaderMap,
    input: Result<RawJson<Value>, JsonRejection>,
) -> laravel::Result<(StatusCode, Json<Value>)> {
    let allowed = [EDITABLE, &["parent_task_id", "list_item_id"]].concat();
    let fields = body(input, &allowed)?;
    let draft = draft(&fields, true)?;
    let access = WorkAccess::new(&workspace, &principal);
    let scope = access.scope();
    tasks::references(&access, &draft).await?;
    let value = replay(
        scope,
        principal.id(),
        "POST /tasks",
        key(&headers)?,
        &json!(&fields),
        201,
        async {
            tasks::references(&access, &draft).await?;
            let row = repository::create_task(scope, principal.id(), &draft).await?;
            tasks::emit(&access, &row, "created").await?;
            tasks::summary(&access, &access.readable().await?, &row).await
        },
    )
    .await?;
    Ok((StatusCode::CREATED, Json(value)))
}

/// Edit public task metadata, with reassignment guarded by runtime state.
pub(crate) async fn patch_task(
    workspace: AuthorizedWorkspace,
    principal: Principal,
    Params(path): Params<TaskPath>,
    input: Result<RawJson<Value>, JsonRejection>,
) -> laravel::Result<Json<Value>> {
    let draft = draft(&body(input, EDITABLE)?, false)?;
    let access = WorkAccess::new(&workspace, &principal);
    let row = tasks::edit_task(&access, path.id()?, &draft).await?;
    Ok(Json(
        tasks::summary(&access, &access.readable().await?, &row).await?,
    ))
}

/// Remove a task that has no live lease or pending worker.
pub(crate) async fn remove_task(
    workspace: AuthorizedWorkspace,
    principal: Principal,
    Params(path): Params<TaskPath>,
) -> laravel::Result<NoContent> {
    tasks::remove_task(&WorkAccess::new(&workspace, &principal), path.id()?).await?;
    Ok(NoContent)
}

/// Commit the transition before publishing any assigned runtime work.
pub(crate) async fn transition(
    workspace: AuthorizedWorkspace,
    principal: Principal,
    Params(path): Params<TaskPath>,
    headers: HeaderMap,
    input: Result<RawJson<Value>, JsonRejection>,
) -> laravel::Result<Json<Value>> {
    let fields = body(input, &["action", "result", "reason"])?;
    let action = one_of(
        text(&fields, "action", 255)?,
        "action",
        &["start", "pause", "resume", "cancel", "complete", "fail"],
    )?;
    let result = match action {
        "complete" => match fields.get("result") {
            Some(value) if !value.is_object() && !value.is_array() && !value.is_null() => {
                return Err(invalid("result", "Expected an object, array, or null."));
            }
            value => value.cloned(),
        },
        "fail" => Some(json!({"error": nullable_text(&fields, "reason", usize::MAX)?})),
        _ => None,
    };
    for (field, accepted) in [("result", "complete"), ("reason", "fail")] {
        if fields.contains_key(field) && action != accepted {
            return Err(invalid(
                field,
                "This field is not allowed for this transition.",
            ));
        }
    }
    let access = WorkAccess::new(&workspace, &principal);
    let scope = access.scope();
    let id = path.id()?;
    tasks::visible(&access, id).await?;
    let mut dispatch = None;
    let operation = async {
        let (row, run) = tasks::transition(&access, id, action, result).await?;
        dispatch = run;
        tasks::summary(&access, &access.readable().await?, &row).await
    };
    // PHP accepts an optional replay header on the transition command.
    let response = if headers.contains_key("idempotency-key") {
        replay(
            scope,
            principal.id(),
            &format!("POST /tasks/{id}/transitions"),
            key(&headers)?,
            &json!(&fields),
            200,
            operation,
        )
        .await?
    } else {
        scope.serialize(async || operation.await).await?
    };
    if let Some(run) = dispatch {
        ProcessAgentRun::publish(scope, run).await?;
    }
    Ok(Json(response))
}
