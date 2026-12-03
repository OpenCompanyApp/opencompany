//! OpenAPI adapters for routine definitions, scheduling and Developer tools.

mod replay;
mod resources;

use std::collections::{BTreeMap, BTreeSet};

use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use laravel::{
    http::{Json, Request, StatusCode},
    routing::Params,
    str::Uuid,
    time::Timestamp,
    validation::InvalidInput,
};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::{
    domains::{
        events::Causality,
        routines::{self as domain, Change, TrashAction, invalid},
    },
    http::{
        api_v1::{CursorPage, CursorQuery},
        auth::{AuthorizedWorkspace, Principal},
        handlers::api_v1::chat::pagination::{
            metadata, validate_time_key_cursor, validate_timestamp_cursor,
        },
    },
    models::{agents, routines},
};

/// Named identifiers inside the authorized workspace.
#[derive(Deserialize)]
pub(crate) struct Target {
    routine: String,
    revision: Option<String>,
}

type Page = Json<CursorPage<Value>>;

/// List definitions by name and identifier.
pub(crate) async fn index(
    workspace: AuthorizedWorkspace,
    request: Request,
) -> laravel::Result<Page> {
    let (limit, cursor) = pagination(&request)?;
    validate_definition_cursor(cursor.as_deref(), false)?;
    let scope = workspace.scope();
    let page = routines::definitions(scope, false, limit, cursor.as_deref()).await?;
    let meta = metadata(&page);
    let mut data = Vec::new();
    for row in page.items() {
        data.push(resources::routine(scope, row).await?);
    }
    Ok(Json(CursorPage { data, meta }))
}

/// Read the active definition inside the selected workspace.
pub(crate) async fn show(
    workspace: AuthorizedWorkspace,
    Params(path): Params<Target>,
) -> laravel::Result<Json<Value>> {
    let row = domain::definition(workspace.scope(), &path.routine, false).await?;
    Ok(Json(resources::routine(workspace.scope(), &row).await?))
}

/// Validate and admit before storing an idempotent first version.
pub(crate) async fn store(
    workspace: AuthorizedWorkspace,
    principal: Principal,
    request: Request,
) -> laravel::Result<(StatusCode, Json<Value>)> {
    let scope = workspace.scope();
    let payload = body(&request)?;
    let change = Change::parse(payload.clone(), true)?;
    change.validate_agent(scope).await?;
    let result = replay::execute(
        scope,
        principal.id(),
        &request,
        &payload,
        StatusCode::CREATED,
        Box::pin(async {
            let row = domain::save(scope, principal.id(), &change, None).await?;
            Ok((resources::routine(scope, &row).await?, Vec::new()))
        }),
    )
    .await?;
    Ok((StatusCode::CREATED, Json(result)))
}

/// Patch only documented fields and keep the original run principal.
pub(crate) async fn patch(
    workspace: AuthorizedWorkspace,
    principal: Principal,
    Params(path): Params<Target>,
    request: Request,
) -> laravel::Result<Json<Value>> {
    let scope = workspace.scope();
    domain::definition(scope, &path.routine, false).await?;
    let change = Change::parse(body(&request)?, false)?;
    let row = scope
        .serialize(async || domain::save(scope, principal.id(), &change, Some(&path.routine)).await)
        .await?;
    Ok(Json(resources::routine(scope, &row).await?))
}

/// List the trash without exposing source bodies.
pub(crate) async fn trash(
    workspace: AuthorizedWorkspace,
    request: Request,
) -> laravel::Result<Page> {
    let (limit, cursor) = pagination(&request)?;
    validate_definition_cursor(cursor.as_deref(), true)?;
    let page = routines::definitions(workspace.scope(), true, limit, cursor.as_deref()).await?;
    let meta = metadata(&page);
    let mut data = Vec::new();
    let cutoff =
        Timestamp::now().checked_sub(laravel::time::SignedDuration::from_secs(30 * 86_400))?;
    let requires_review = crate::domains::work::purge::requires_approval(&workspace);
    for row in page.into_items() {
        let active = crate::domains::work::purge::pending(
            workspace.scope(),
            row.purge_approval_id.as_deref(),
        )
        .await?;
        data.push(json!({
            "id": row.id, "name": row.name, "deleted_at": row.deleted_at.map(|time| time.to_string()),
            "purge_in_progress": false,
            "expired_awaiting_purge_approval": requires_review && row.deleted_at.is_some_and(|at| at <= cutoff),
            "purge_approval_id": active.map(|approval| approval.id),
        }));
    }
    Ok(Json(CursorPage { data, meta }))
}

/// Move the definition to trash; work history remains addressable in Work.
pub(crate) async fn trash_one(
    workspace: AuthorizedWorkspace,
    principal: Principal,
    Params(path): Params<Target>,
    headers: laravel::http::HeaderMap,
) -> laravel::Result<axum::response::Response> {
    use crate::domains::work::trash::{Area, Target};
    super::work::trash_response(
        &workspace,
        &principal,
        Target {
            area: Area::Routines,
            id: &path.routine,
            table: None,
        },
        &headers,
    )
    .await
}

/// Restore without replaying missed slots.
pub(crate) async fn restore(
    workspace: AuthorizedWorkspace,
    principal: Principal,
    Params(path): Params<Target>,
) -> laravel::Result<StatusCode> {
    trash_action(&workspace, &principal, &path.routine, TrashAction::Restore).await
}

/// Return the Work decision or remove the routine directly in Personal.
pub(crate) async fn purge(
    workspace: AuthorizedWorkspace,
    principal: Principal,
    Params(path): Params<Target>,
    headers: laravel::http::HeaderMap,
) -> laravel::Result<axum::response::Response> {
    use axum::response::IntoResponse;
    let (status, body) = crate::domains::work::purge::request_routine(
        &workspace,
        &principal,
        &path.routine,
        super::work::key(&headers)?,
    )
    .await?;
    if status == 204 {
        return Ok(StatusCode::NO_CONTENT.into_response());
    }
    Ok((StatusCode::ACCEPTED, axum::Json(body)).into_response())
}

async fn trash_action(
    workspace: &AuthorizedWorkspace,
    principal: &Principal,
    id: &str,
    action: TrashAction,
) -> laravel::Result<StatusCode> {
    let scope = workspace.scope();
    let preset = workspace.facts().workspace.preset;
    scope
        .serialize(async || {
            Box::pin(domain::mutate_trash(
                scope,
                principal.id(),
                preset,
                id,
                action,
            ))
            .await
        })
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Validate the entire selection before mutating, skipping built-in entries.
pub(crate) async fn bulk_delete(
    workspace: AuthorizedWorkspace,
    principal: Principal,
    request: Request,
) -> laravel::Result<Json<Value>> {
    let (_, ids) = selection(&request)?;
    let scope = workspace.scope();
    let preset = workspace.facts().workspace.preset;
    let deleted = scope
        .serialize(async || {
            let rows = domain::selection(scope, &ids).await?;
            let mut deleted = 0;
            for row in rows.into_iter().filter(|row| row.kind != "builtin") {
                Box::pin(domain::mutate_trash(
                    scope,
                    principal.id(),
                    preset,
                    &row.id,
                    TrashAction::Delete,
                ))
                .await?;
                deleted += 1;
            }
            Ok(deleted)
        })
        .await?;
    Ok(Json(json!({"deleted": deleted})))
}

/// List the routine's persisted Work tasks, including pre-cutover history.
pub(crate) async fn runs(
    workspace: AuthorizedWorkspace,
    Params(path): Params<Target>,
    request: Request,
) -> laravel::Result<Page> {
    let scope = workspace.scope();
    let (limit, cursor) = pagination(&request)?;
    validate_time_key_cursor(cursor.as_deref(), "tasks", "routine_history_at", true)?;
    domain::definition(scope, &path.routine, false).await?;
    let page = routines::history(scope, &path.routine, limit, cursor.as_deref()).await?;
    let meta = metadata(&page);
    let mut data = Vec::new();
    for row in page.items() {
        data.push(resources::run(scope, row).await?);
    }
    Ok(Json(CursorPage { data, meta }))
}

/// Accept one manual run. Its principal is the persisted routine owner.
pub(crate) async fn start(
    workspace: AuthorizedWorkspace,
    principal: Principal,
    Params(path): Params<Target>,
    request: Request,
) -> laravel::Result<(StatusCode, Json<Value>)> {
    let scope = workspace.scope();
    domain::definition(scope, &path.routine, false).await?;
    let result = replay::execute(
        scope,
        principal.id(),
        &request,
        &Value::Null,
        StatusCode::ACCEPTED,
        Box::pin(async {
            let row = domain::definition(scope, &path.routine, false).await?;
            let run = Box::pin(domain::dispatch(scope, &row, Causality::root(), false)).await?;
            Ok((
                json!({"triggered": 1, "skipped": 0}),
                run.into_iter().collect(),
            ))
        }),
    )
    .await?;
    Ok((StatusCode::ACCEPTED, Json(result)))
}

/// Queue all active routines in one idempotent transaction.
pub(crate) async fn start_bulk(
    workspace: AuthorizedWorkspace,
    principal: Principal,
    request: Request,
) -> laravel::Result<(StatusCode, Json<Value>)> {
    let (payload, ids) = selection(&request)?;
    let scope = workspace.scope();
    domain::selection(scope, &ids).await?;
    let result = replay::execute(
        scope,
        principal.id(),
        &request,
        &payload,
        StatusCode::ACCEPTED,
        Box::pin(async {
            let rows = domain::selection(scope, &ids).await?;
            let mut runs = Vec::new();
            let mut count = 0;
            for row in rows.iter().filter(|row| row.is_active) {
                runs.extend(
                    Box::pin(domain::dispatch(scope, row, Causality::root(), false)).await?,
                );
                count += 1;
            }
            Ok((
                json!({"triggered": count, "skipped": rows.len() - count}),
                runs,
            ))
        }),
    )
    .await?;
    Ok((StatusCode::ACCEPTED, Json(result)))
}

/// List historical source metadata under a visible parent.
pub(crate) async fn revisions(
    workspace: AuthorizedWorkspace,
    Params(path): Params<Target>,
    request: Request,
) -> laravel::Result<Page> {
    let scope = workspace.scope();
    let (limit, cursor) = pagination(&request)?;
    validate_timestamp_cursor(cursor.as_deref(), "routine_script_revisions", true)?;
    domain::definition(scope, &path.routine, false).await?;
    let page = routines::revisions(scope, &path.routine, limit, cursor.as_deref()).await?;
    let meta = metadata(&page);
    let data = page
        .items()
        .iter()
        .map(resources::revision_summary)
        .collect();
    Ok(Json(CursorPage { data, meta }))
}

/// Read one exact historical source. Validate both the workspace and parent.
pub(crate) async fn revision(
    workspace: AuthorizedWorkspace,
    Params(path): Params<Target>,
) -> laravel::Result<Json<Value>> {
    let scope = workspace.scope();
    let id = path
        .revision
        .as_deref()
        .and_then(|id| Uuid::parse_str(id).ok())
        .ok_or_else(|| laravel::abort(404))?;
    domain::definition(scope, &path.routine, false).await?;
    let row = routines::revision(scope, &path.routine, id)
        .await?
        .ok_or_else(|| laravel::abort(404))?;
    Ok(Json(resources::revision(&row)))
}

/// Return the next five instants in UTC using the selected named timezone.
pub(crate) async fn preview(
    _: AuthorizedWorkspace,
    request: Request,
) -> laravel::Result<Json<Value>> {
    let fields = query(&request);
    let cron = fields.get("cron_expression").map_or("", String::as_str);
    let zone = fields.get("timezone").map_or("UTC", String::as_str);
    let times = domain::schedule::occurrences::<5>(cron, zone, Timestamp::now())?
        .map(|time| time.to_string());
    Ok(Json(json!({"next_runs": times})))
}

/// Describe the available bridge without probing or executing a tool.
pub(crate) async fn catalog(workspace: AuthorizedWorkspace) -> laravel::Result<Json<Value>> {
    Ok(Json(domain::ruby::catalog(
        !agents::page(workspace.scope(), None, 1).await?.is_empty(),
    )))
}

/// Validate or execute standalone code with an empty capability set.
pub(crate) async fn console(
    _: AuthorizedWorkspace,
    request: Request,
) -> laravel::Result<Json<domain::ruby::Outcome>> {
    let payload = body(&request)?;
    let code = payload["code"]
        .as_str()
        .filter(|s| !s.trim().is_empty() && s.len() <= domain::ruby::SOURCE_LIMIT);
    let mode = payload
        .get("mode")
        .map_or(Some("execute"), Value::as_str)
        .filter(|m| matches!(*m, "validate" | "execute"));
    let mut errors = InvalidInput::new();
    if code.is_none() {
        errors.add("code", "Supply Ruby source within the source size limit.");
    }
    if mode.is_none() {
        errors.add("mode", "Choose validate or execute.");
    }
    let (Some(code), Some(mode)) = (code, mode) else {
        return Err(errors.into());
    };
    Ok(Json(
        domain::ruby::console(code.to_owned(), mode == "validate").await?,
    ))
}

fn body(request: &Request) -> laravel::Result<Value> {
    let payload: Value = request
        .json()
        .map_err(|_| invalid("body", "Supply the documented JSON object."))?;
    if !payload.is_object() {
        return Err(invalid("body", "Supply the documented JSON object."));
    }
    Ok(payload)
}

fn selection(request: &Request) -> laravel::Result<(Value, Vec<String>)> {
    let payload = body(request)?;
    let error = || {
        invalid(
            "routine_ids",
            "Supply between 1 and 100 distinct routine identifiers.",
        )
    };
    let input = payload["routine_ids"]
        .as_array()
        .filter(|ids| (1..=100).contains(&ids.len()))
        .ok_or_else(error)?;
    let mut unique = BTreeSet::new();
    let mut ids = Vec::with_capacity(input.len());
    for id in input {
        let id = id
            .as_str()
            .filter(|id| (1..=255).contains(&id.chars().count()) && !id.contains('\0'))
            .ok_or_else(error)?;
        if !unique.insert(id) {
            return Err(error());
        }
        ids.push(id.to_owned());
    }
    Ok((payload, ids))
}

fn query(request: &Request) -> BTreeMap<String, String> {
    url::form_urlencoded::parse(request.uri().query().unwrap_or_default().as_bytes())
        .into_owned()
        .collect()
}

fn pagination(request: &Request) -> laravel::Result<(u64, Option<String>)> {
    let mut fields = query(request);
    let query = CursorQuery {
        cursor: fields.remove("cursor"),
        limit: fields
            .remove("limit")
            .map(|value| value.parse())
            .transpose()
            .map_err(|_| invalid("limit", "Enter an integer from 1 to 100."))?,
    };
    Ok((u64::from(query.validated_limit()?), query.cursor))
}

/// A malformed or mismatched native cursor never reaches a tenant query.
fn validate_definition_cursor(encoded: Option<&str>, trashed: bool) -> laravel::Result<()> {
    let Some(encoded) = encoded else {
        return Ok(());
    };
    let payload = URL_SAFE_NO_PAD
        .decode(encoded)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok());
    let text = |value: &Value, field: &str| {
        value[field]
            .as_str()
            .is_some_and(|s| (1..=255).contains(&s.chars().count()) && !s.contains('\0'))
    };
    if payload.is_some_and(|value| {
        value
            .as_object()
            .is_some_and(|object| object.len() == if trashed { 2 } else { 3 })
            && value["_pointsToNextItems"].is_boolean()
            && text(&value, "routines.id")
            && (trashed || text(&value, "routines.name"))
    }) {
        return Ok(());
    }
    Err(invalid("cursor", "The cursor does not match this list."))
}
