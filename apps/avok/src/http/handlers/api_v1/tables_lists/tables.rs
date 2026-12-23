//! Translate table and row API inputs and project only the documented fields.

use std::collections::{BTreeMap, BTreeSet};

use laravel::{
    Result,
    http::{IntoResponse, Json, Request, Response, StatusCode},
    str::Uuid,
};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::{Map, Value, json};

use super::{
    Body, Input, Path, choice, created, json_page, page_params, parse_page, query_fields, replay,
    response, timestamp, uuid,
};
use crate::{
    domains::{
        events::EventLog,
        tables_lists::{
            Editor, invalid,
            row_rules::{FilterRule, RowSelection, SortRule},
            rows::{self, CellEdit, Cells, RowBase, RowConflict},
            schema,
        },
    },
    http::{
        api_v1::{CursorPage, ErrorCode, problem},
        auth::{AuthorizedWorkspace, Principal},
    },
    models::{
        tables::{
            DataTable, DataTableColumn, DataTableRow, DataTableView,
            repository::{self, ColumnFields, ViewFields},
        },
        tables_lists_page::decode_cursor,
    },
};

const COLUMN_TYPES: &[&str] = &[
    "text",
    "number",
    "date",
    "select",
    "multiselect",
    "checkbox",
    "url",
    "email",
    "user",
    "attachment",
];
const VIEW_TYPES: &[&str] = &["grid", "kanban", "gallery", "calendar"];

pub(super) fn table_resource(table: DataTable) -> Value {
    json!({
        "id": table.id, "name": table.name, "description": table.description, "icon": table.icon,
        "created_by": table.created_by, "created_at": timestamp(table.created_on),
        "updated_at": timestamp(table.updated_on),
    })
}

pub(super) fn column_resource(column: DataTableColumn) -> Value {
    json!({
        "id": column.id, "table_id": column.table_id, "name": column.name, "type": column.r#type,
        "options": column.options.map(|value| rows::cells(&value)), "order": column.order, "required": column.required,
    })
}

pub(super) fn row_resource(row: DataTableRow) -> Value {
    json!({
        "id": row.id, "table_id": row.table_id, "version": row.version,
        "data": rows::cells(&row.data), "created_by": row.created_by,
        "created_at": timestamp(row.created_on), "updated_at": timestamp(row.updated_on),
        "deleted_at": timestamp(row.deleted_at),
    })
}

/// One row with its version as the strong ETag that a later edit sends back.
fn row_response((status, Json(row)): Body) -> Response {
    let tag = row_tag(&row);
    (status, tag, Json(row)).into_response()
}

fn row_tag(row: &Value) -> [(&'static str, String); 1] {
    // A UUID needs no escaping, so its JSON form is also the quoted tag.
    [("etag", row["version"].to_string())]
}

/// Parse exactly one strong row ETag. An edit without one is refused, because
/// it could replace values its author never saw.
fn row_base(request: &Request) -> Result<Uuid> {
    let header = request.header("if-match").ok_or_else(|| {
        problem(
            StatusCode::PRECONDITION_REQUIRED,
            ErrorCode::PreconditionRequired,
            "Row updates must include the row version they are based on.",
        )
    })?;
    header
        .strip_prefix('"')
        .and_then(|value| value.strip_suffix('"'))
        .filter(|value| value.len() == 36)
        .and_then(|value| Uuid::parse_str(value).ok())
        .ok_or_else(|| invalid("if_match", "Supply the strong ETag returned for this row."))
}

/// Return the row as it is now, so the client can show both values.
fn row_conflict(conflict: &RowConflict) -> Response {
    let current = row_resource(conflict.current.clone());
    let tag = row_tag(&current);
    let body = json!({
        "message": conflict.to_string(), "code": ErrorCode::PreconditionFailed,
        "current": current, "conflicts": conflict.columns,
    });
    (StatusCode::PRECONDITION_FAILED, tag, Json(body)).into_response()
}

fn view_resource(view: DataTableView) -> Value {
    let rules = |value: Value| {
        value
            .as_array()
            .into_iter()
            .flatten()
            .map(rows::snake_keys)
            .collect::<Vec<_>>()
    };
    json!({
        "id": view.id, "table_id": view.table_id, "name": view.name, "type": view.r#type,
        "filters": view.filters.map(rules), "sorts": view.sorts.map(rules), "hidden_columns": view.hidden_columns,
        "config": view.config.as_ref().map(rows::snake_keys),
    })
}

pub(crate) async fn index(
    workspace: AuthorizedWorkspace,
    request: Request,
) -> Result<Json<CursorPage<Value>>> {
    let page =
        repository::table_page(workspace.scope(), parse_page(&query_fields(&request))?).await?;
    Ok(json_page(page, table_resource))
}

pub(crate) async fn stats(
    workspace: AuthorizedWorkspace,
    request: Request,
) -> Result<Json<CursorPage<Value>>> {
    let page =
        repository::table_page(workspace.scope(), parse_page(&query_fields(&request))?).await?;
    let mut counts = Vec::new();
    for table in &page.data {
        counts.push(repository::counts(workspace.scope(), table.id).await?);
    }
    let mut counts = counts.into_iter();
    Ok(json_page(page, |table| {
        let (column_count, row_count) = counts.next().unwrap_or_default();
        json!({"id": table.id, "column_count": column_count, "row_count": row_count})
    }))
}

pub(crate) async fn show(workspace: AuthorizedWorkspace, path: Path) -> Result<Body> {
    Ok(response(table_resource(
        repository::live_table(workspace.scope(), uuid(&path, "table")?).await?,
    )))
}

pub(crate) async fn store(
    workspace: AuthorizedWorkspace,
    principal: Principal,
    request: Request,
) -> Result<Body> {
    let input = Input::request(&request)?;
    let name = input.text("name", true, 255)?.unwrap_or_default();
    let description = input.nullable_text("description", usize::MAX)?.flatten();
    let icon = input.nullable_text("icon", 255)?.flatten();
    let columns = input
        .array("columns", false, 0, 100)?
        .into_iter()
        .enumerate()
        .map(|(order, column)| {
            let change = ColumnEdit::parse(
                &Input::object(column, &format!("columns.{order}"))?,
                true,
                false,
                false,
            )?;
            Ok(change.apply(ColumnFields {
                name: String::new(),
                kind: "text".into(),
                options: None,
                required: false,
                order: order as i32,
            }))
        })
        .collect::<Result<Vec<_>>>()?;
    let log = laravel::resolve::<EventLog>().await?;
    replay::command(
        workspace.scope(),
        principal.id(),
        &request,
        input.payload(),
        || {
            Box::pin(async {
                let result = schema::create_table(
                    &Editor::human(&workspace, principal.id(), &log),
                    name,
                    description,
                    icon,
                    columns,
                )
                .await?;
                Ok(created(table_resource(result)))
            })
        },
    )
    .await
}

pub(crate) async fn patch(
    workspace: AuthorizedWorkspace,
    principal: Principal,
    path: Path,
    request: Request,
) -> Result<Body> {
    let input = Input::request(&request)?;
    let name = input.text("name", false, 255)?;
    let description = input.nullable_text("description", usize::MAX)?;
    let icon = input.nullable_text("icon", 255)?;
    let log = laravel::resolve::<EventLog>().await?;
    let table = schema::update_table(
        &Editor::human(&workspace, principal.id(), &log),
        uuid(&path, "table")?,
        name,
        description,
        icon,
    )
    .await?;
    Ok(response(table_resource(table)))
}

pub(crate) async fn trash_definition(
    workspace: AuthorizedWorkspace,
    principal: Principal,
    path: Path,
    headers: laravel::http::HeaderMap,
) -> laravel::Result<axum::response::Response> {
    use crate::domains::work::trash::{Area, Target};
    super::super::work::trash_response(
        &workspace,
        &principal,
        Target {
            area: Area::Tables,
            id: &uuid(&path, "table")?.to_string(),
            table: None,
        },
        &headers,
    )
    .await
}

pub(crate) async fn trash_index(
    workspace: AuthorizedWorkspace,
    request: Request,
) -> Result<Json<CursorPage<Value>>> {
    let page =
        repository::trash_page(workspace.scope(), parse_page(&query_fields(&request))?).await?;
    use laravel::time::ToSpan;
    let cutoff = crate::domains::tables_lists::now().checked_sub(30.days())?;
    let requires_review = opencompany_authz::policy::preset_gate(
        opencompany_authz::policy::ActionClass::Purge,
        workspace.facts().workspace.preset,
    ) != opencompany_authz::Effect::Allow;
    let mut data = Vec::new();
    for table in page.data {
        let pending = crate::domains::work::purge::pending(
            workspace.scope(),
            table.purge_approval_id.as_deref(),
        )
        .await?;
        data.push(json!({
            "id": table.id, "name": table.name, "deleted_at": timestamp(table.deleted_at),
            "purge_in_progress": false,
            "expired_awaiting_purge_approval": requires_review && table.deleted_at.is_some_and(|at| at <= cutoff),
            "purge_approval_id": pending.map(|row| row.id),
        }));
    }
    Ok(Json(CursorPage {
        data,
        meta: super::CursorMeta {
            has_more: page.next.is_some(),
            next_cursor: page.next,
            prev_cursor: page.previous,
        },
    }))
}

pub(crate) async fn restore(
    workspace: AuthorizedWorkspace,
    principal: Principal,
    path: Path,
) -> Result<StatusCode> {
    let log = laravel::resolve::<EventLog>().await?;
    schema::table_trash(
        &Editor::human(&workspace, principal.id(), &log),
        uuid(&path, "table")?,
        schema::TrashOperation::Restore,
    )
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Return the replayable approval or the committed no-content receipt.
pub(crate) async fn purge(
    workspace: AuthorizedWorkspace,
    principal: Principal,
    path: Path,
    headers: laravel::http::HeaderMap,
) -> Result<Response> {
    let (status, body) = crate::domains::work::purge::request_table(
        &workspace,
        &principal,
        uuid(&path, "table")?,
        super::super::work::key(&headers)?,
    )
    .await?;
    if status == 204 {
        return Ok(StatusCode::NO_CONTENT.into_response());
    }
    Ok((StatusCode::ACCEPTED, Json(body)).into_response())
}

pub(crate) async fn duplicate(
    workspace: AuthorizedWorkspace,
    principal: Principal,
    path: Path,
    request: Request,
) -> Result<Body> {
    let log = laravel::resolve::<EventLog>().await?;
    let table = uuid(&path, "table")?;
    repository::live_table(workspace.scope(), table).await?;
    replay::command(
        workspace.scope(),
        principal.id(),
        &request,
        &json!({}),
        || {
            Box::pin(async {
                let copy =
                    schema::duplicate(&Editor::human(&workspace, principal.id(), &log), table)
                        .await?;
                Ok(created(table_resource(copy)))
            })
        },
    )
    .await
}

pub(crate) async fn columns_index(
    workspace: AuthorizedWorkspace,
    path: Path,
    request: Request,
) -> Result<Json<CursorPage<Value>>> {
    let page = parse_page(&query_fields(&request))?;
    let table = uuid(&path, "table")?;
    repository::live_table(workspace.scope(), table).await?;
    Ok(json_page(
        repository::column_page(workspace.scope(), table, page).await?,
        column_resource,
    ))
}

pub(crate) async fn column_show(workspace: AuthorizedWorkspace, path: Path) -> Result<Body> {
    repository::live_table(workspace.scope(), uuid(&path, "table")?).await?;
    Ok(response(column_resource(
        repository::column(
            workspace.scope(),
            uuid(&path, "table")?,
            uuid(&path, "column")?,
        )
        .await?,
    )))
}

/// Column patches use the fields present in the request only.
struct ColumnEdit {
    name: Option<String>,
    kind: Option<String>,
    options: Option<Option<Map<String, Value>>>,
    required: Option<bool>,
    order: Option<i32>,
}

impl ColumnEdit {
    fn parse(
        input: &Input,
        name_required: bool,
        type_required: bool,
        allow_order: bool,
    ) -> Result<Self> {
        let kind = input.text("type", type_required, 30)?;
        if let Some(kind) = &kind {
            choice(&input.field("type"), kind, COLUMN_TYPES)?;
        }
        Ok(Self {
            name: input.text("name", name_required, 255)?,
            kind,
            options: input.nullable_value("options")?,
            required: input.optional("required")?,
            order: if allow_order {
                input.position("order")?
            } else {
                None
            },
        })
    }

    fn apply(self, previous: ColumnFields) -> ColumnFields {
        ColumnFields {
            name: self.name.unwrap_or(previous.name),
            kind: self.kind.unwrap_or(previous.kind),
            options: self
                .options
                .map(|value| value.map(Value::Object))
                .unwrap_or(previous.options),
            required: self.required.unwrap_or(previous.required),
            order: self.order.unwrap_or(previous.order),
        }
    }
}

pub(crate) async fn column_store(
    workspace: AuthorizedWorkspace,
    principal: Principal,
    path: Path,
    request: Request,
) -> Result<Body> {
    let input = Input::request(&request)?;
    let change = ColumnEdit::parse(&input, true, true, false)?;
    let log = laravel::resolve::<EventLog>().await?;
    let table = uuid(&path, "table")?;
    repository::live_table(workspace.scope(), table).await?;
    replay::command(
        workspace.scope(),
        principal.id(),
        &request,
        input.payload(),
        || {
            Box::pin(async {
                let result = schema::save_column(
                    &Editor::human(&workspace, principal.id(), &log),
                    table,
                    None,
                    |old| Ok(change.apply(old)),
                )
                .await?;
                Ok(created(column_resource(result)))
            })
        },
    )
    .await
}

pub(crate) async fn column_patch(
    workspace: AuthorizedWorkspace,
    principal: Principal,
    path: Path,
    request: Request,
) -> Result<Body> {
    let change = ColumnEdit::parse(&Input::request(&request)?, false, false, true)?;
    let log = laravel::resolve::<EventLog>().await?;
    let result = schema::save_column(
        &Editor::human(&workspace, principal.id(), &log),
        uuid(&path, "table")?,
        Some(uuid(&path, "column")?),
        |old| Ok(change.apply(old)),
    )
    .await?;
    Ok(response(column_resource(result)))
}

pub(crate) async fn column_destroy(
    workspace: AuthorizedWorkspace,
    principal: Principal,
    path: Path,
) -> Result<StatusCode> {
    let log = laravel::resolve::<EventLog>().await?;
    schema::delete_column(
        &Editor::human(&workspace, principal.id(), &log),
        uuid(&path, "table")?,
        uuid(&path, "column")?,
    )
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

pub(crate) async fn column_order(
    workspace: AuthorizedWorkspace,
    principal: Principal,
    path: Path,
    request: Request,
) -> Result<StatusCode> {
    let positions = Input::request(&request)?
        .positions::<Uuid>(false)?
        .into_iter()
        .map(|position| (position.id, position.position))
        .collect();
    let log = laravel::resolve::<EventLog>().await?;
    schema::reorder_columns(
        &Editor::human(&workspace, principal.id(), &log),
        uuid(&path, "table")?,
        positions,
    )
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

pub(crate) async fn rows_index(
    workspace: AuthorizedWorkspace,
    path: Path,
    request: Request,
) -> Result<Json<CursorPage<Value>>> {
    let query = query_fields(&request);
    let page = page_params(&query)?;
    let limit = page.validated_limit()?;
    let cursor = page.cursor.as_deref().map(decode_cursor).transpose()?;
    let selection = row_selection(&query)?;
    let table = uuid(&path, "table")?;
    repository::live_table(workspace.scope(), table).await?;
    let rows = selection.resolve(workspace.scope(), table).await?;
    Ok(json_page(
        rows.page(workspace.scope(), table, cursor, limit).await?,
        row_resource,
    ))
}

/// Count the rows that the same parameters list, without a page limit.
pub(crate) async fn rows_count(
    workspace: AuthorizedWorkspace,
    path: Path,
    request: Request,
) -> Result<Body> {
    let selection = row_selection(&query_fields(&request))?;
    let table = uuid(&path, "table")?;
    repository::live_table(workspace.scope(), table).await?;
    let rows = selection.resolve(workspace.scope(), table).await?;
    let count = rows.count(workspace.scope(), table).await?;
    Ok(response(json!({ "count": count })))
}

/// Read the parameters that choose and order rows.
fn row_selection(query: &BTreeMap<String, String>) -> Result<RowSelection> {
    let state = choice(
        "state",
        query.get("state").map_or("live", String::as_str),
        &["live", "trashed"],
    )?;
    Ok(RowSelection {
        trashed: state == "trashed",
        search: query
            .get("search")
            .map(|value| super::bounded("search", value, 255))
            .transpose()?,
        view: query
            .get("view")
            .map(|id| Uuid::parse_str(id).map_err(|_| invalid("view", "Supply a view ID.")))
            .transpose()?,
        filters: json_param(query, "filter")?.unwrap_or_default(),
        sorts: json_param(query, "sort")?,
    })
}

/// Decode a query parameter that holds a JSON list.
fn json_param<T: DeserializeOwned>(
    query: &BTreeMap<String, String>,
    field: &str,
) -> Result<Option<Vec<T>>> {
    query
        .get(field)
        .map(|text| {
            serde_json::from_str(text)
                .map_err(|_| invalid(field, "Supply a JSON list in the documented form."))
        })
        .transpose()
}

pub(crate) async fn row_show(workspace: AuthorizedWorkspace, path: Path) -> Result<Response> {
    repository::live_table(workspace.scope(), uuid(&path, "table")?).await?;
    Ok(row_response(response(row_resource(
        repository::row(
            workspace.scope(),
            uuid(&path, "table")?,
            uuid(&path, "row")?,
            false,
        )
        .await?,
    ))))
}

fn row_cells(input: &Input) -> Result<Cells> {
    match input.payload().get("data") {
        Some(Value::Object(object)) => Ok(object.clone()),
        Some(Value::Array(values)) if values.is_empty() => Ok(Cells::new()),
        _ => Err(input.error("data", "Enter a map keyed by column ID.")),
    }
}

pub(crate) async fn row_store(
    workspace: AuthorizedWorkspace,
    principal: Principal,
    path: Path,
    request: Request,
) -> Result<Response> {
    let input = Input::request(&request)?;
    let cells = row_cells(&input)?;
    let log = laravel::resolve::<EventLog>().await?;
    let table = uuid(&path, "table")?;
    repository::live_table(workspace.scope(), table).await?;
    rows::validate_cells(workspace.scope(), table, &cells).await?;
    replay::command(
        workspace.scope(),
        principal.id(),
        &request,
        input.payload(),
        || {
            Box::pin(async {
                let result = rows::create_row(
                    &Editor::human(&workspace, principal.id(), &log),
                    table,
                    cells,
                )
                .await?;
                Ok(created(row_resource(result)))
            })
        },
    )
    .await
    .map(row_response)
}

pub(crate) async fn row_patch(
    workspace: AuthorizedWorkspace,
    principal: Principal,
    path: Path,
    request: Request,
) -> Result<Response> {
    let base = RowBase::Version(row_base(&request)?);
    let input = Input::request(&request)?;
    let cells = row_cells(&input)?;
    let mode = if input.optional::<bool>("replace")?.unwrap_or(false) {
        CellEdit::Replace
    } else {
        CellEdit::Merge
    };
    let log = laravel::resolve::<EventLog>().await?;
    let result = rows::update_row(
        &Editor::human(&workspace, principal.id(), &log),
        uuid(&path, "table")?,
        uuid(&path, "row")?,
        cells,
        mode,
        base,
    )
    .await;
    match result {
        Ok(row) => Ok(row_response(response(row_resource(row)))),
        Err(error) => match error.downcast_ref::<RowConflict>() {
            Some(conflict) => Ok(row_conflict(conflict)),
            None => Err(error),
        },
    }
}

pub(crate) async fn row_destroy(
    workspace: AuthorizedWorkspace,
    principal: Principal,
    path: Path,
    headers: laravel::http::HeaderMap,
) -> laravel::Result<axum::response::Response> {
    use crate::domains::work::trash::{Area, Target};
    super::super::work::trash_response(
        &workspace,
        &principal,
        Target {
            area: Area::TableRows,
            id: &uuid(&path, "row")?.to_string(),
            table: Some(uuid(&path, "table")?),
        },
        &headers,
    )
    .await
}

pub(crate) async fn row_restore(
    workspace: AuthorizedWorkspace,
    principal: Principal,
    path: Path,
) -> Result<Response> {
    let log = laravel::resolve::<EventLog>().await?;
    let result = rows::restore_row(
        &Editor::human(&workspace, principal.id(), &log),
        uuid(&path, "table")?,
        uuid(&path, "row")?,
    )
    .await?;
    Ok(row_response(response(row_resource(result))))
}

pub(crate) async fn bulk_create(
    workspace: AuthorizedWorkspace,
    principal: Principal,
    path: Path,
    request: Request,
) -> Result<Body> {
    let input = Input::request(&request)?;
    let batch = input
        .array("rows", true, 1, 100)?
        .into_iter()
        .enumerate()
        .map(|(index, row)| row_cells(&Input::object(row, &format!("rows.{index}"))?))
        .collect::<Result<Vec<_>>>()?;
    let log = laravel::resolve::<EventLog>().await?;
    let table = uuid(&path, "table")?;
    repository::live_table(workspace.scope(), table).await?;
    for data in &batch {
        rows::validate_cells(workspace.scope(), table, data).await?;
    }
    replay::command(
        workspace.scope(),
        principal.id(),
        &request,
        input.payload(),
        || {
            Box::pin(async {
                let result = rows::create_rows(
                    &Editor::human(&workspace, principal.id(), &log),
                    table,
                    batch,
                )
                .await?;
                Ok(created(
                    json!({"rows": result.into_iter().map(row_resource).collect::<Vec<_>>()}),
                ))
            })
        },
    )
    .await
}

pub(crate) async fn bulk_trash(
    workspace: AuthorizedWorkspace,
    principal: Principal,
    path: Path,
    request: Request,
) -> Result<StatusCode> {
    let input = Input::request(&request)?;
    let ids = input
        .array("row_ids", true, 1, 100)?
        .into_iter()
        .enumerate()
        .map(|(index, id)| {
            id.as_str()
                .and_then(|id| Uuid::parse_str(id).ok())
                .ok_or_else(|| invalid(&format!("row_ids.{index}"), "Enter a valid row ID."))
        })
        .collect::<Result<Vec<_>>>()?;
    if ids.iter().collect::<BTreeSet<_>>().len() != ids.len() {
        return Err(invalid("row_ids", "Provide distinct row IDs."));
    }
    let log = laravel::resolve::<EventLog>().await?;
    rows::trash_rows(
        &Editor::human(&workspace, principal.id(), &log),
        uuid(&path, "table")?,
        &ids,
    )
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

pub(crate) async fn views_index(
    workspace: AuthorizedWorkspace,
    path: Path,
    request: Request,
) -> Result<Json<CursorPage<Value>>> {
    let page = parse_page(&query_fields(&request))?;
    let table = uuid(&path, "table")?;
    repository::live_table(workspace.scope(), table).await?;
    Ok(json_page(
        repository::view_page(workspace.scope(), table, page).await?,
        view_resource,
    ))
}

pub(crate) async fn view_show(workspace: AuthorizedWorkspace, path: Path) -> Result<Body> {
    repository::live_table(workspace.scope(), uuid(&path, "table")?).await?;
    Ok(response(view_resource(
        repository::view(
            workspace.scope(),
            uuid(&path, "table")?,
            uuid(&path, "view")?,
        )
        .await?,
    )))
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct ViewConfig {
    #[serde(
        rename(serialize = "groupByColumnId"),
        skip_serializing_if = "Option::is_none"
    )]
    group_by_column_id: Option<Uuid>,
    #[serde(
        rename(serialize = "dateColumnId"),
        skip_serializing_if = "Option::is_none"
    )]
    date_column_id: Option<Uuid>,
    #[serde(
        rename(serialize = "titleColumnId"),
        skip_serializing_if = "Option::is_none"
    )]
    title_column_id: Option<Uuid>,
}

struct ViewEdit {
    name: Option<String>,
    kind: Option<String>,
    filters: Option<Option<Value>>,
    sorts: Option<Option<Value>>,
    hidden_columns: Option<Option<Value>>,
    config: Option<Option<Value>>,
    columns: Vec<Uuid>,
}

impl ViewEdit {
    fn parse(input: &Input, create: bool) -> Result<Self> {
        let name = input.text("name", create, 255)?;
        let kind = input.text("type", create, 30)?;
        if let Some(kind) = &kind {
            choice("type", kind, VIEW_TYPES)?;
        }
        let hidden = input.nullable_value::<Vec<Uuid>>("hidden_columns")?;
        let sorts = input.nullable_value::<Vec<SortRule>>("sorts")?;
        let config = match input.payload().get("config") {
            None => None,
            Some(Value::Null) => Some(None),
            Some(value) => {
                let nested = Input::object(value.clone(), "config")?;
                let group_by_column_id = nested.nullable_value("group_by_column_id")?.flatten();
                let date_column_id = nested.nullable_value("date_column_id")?.flatten();
                let title_column_id = nested.nullable_value("title_column_id")?.flatten();
                Some(Some(ViewConfig {
                    group_by_column_id,
                    date_column_id,
                    title_column_id,
                }))
            }
        };
        let filters = input.nullable_value::<Vec<FilterRule>>("filters")?;
        let mut columns = BTreeSet::new();
        if let Some(hidden) = hidden.as_ref().and_then(Option::as_ref) {
            columns.extend(hidden);
            if columns.len() != hidden.len() {
                return Err(invalid("hidden_columns", "Use each column only once."));
            }
        }
        if let Some(sorts) = sorts.as_ref().and_then(Option::as_ref) {
            columns.extend(sorts.iter().map(|sort| sort.column_id));
        }
        if let Some(filters) = filters.as_ref().and_then(Option::as_ref) {
            columns.extend(filters.iter().map(|filter| filter.column_id));
        }
        if let Some(config) = config.as_ref().and_then(Option::as_ref) {
            columns.extend(
                [
                    config.group_by_column_id,
                    config.date_column_id,
                    config.title_column_id,
                ]
                .into_iter()
                .flatten(),
            );
        }
        Ok(Self {
            name,
            kind,
            columns: columns.into_iter().collect(),
            filters: filters.map(|value| value.map(|v| json!(v))),
            sorts: sorts.map(|value| value.map(|v| json!(v))),
            hidden_columns: hidden.map(|value| value.map(|v| json!(v))),
            config: config.map(|value| value.map(|v| json!(v))),
        })
    }

    fn apply(self, previous: ViewFields) -> (ViewFields, Vec<Uuid>) {
        (
            ViewFields {
                name: self.name.unwrap_or(previous.name),
                kind: self.kind.unwrap_or(previous.kind),
                filters: self.filters.unwrap_or(previous.filters),
                sorts: self.sorts.unwrap_or(previous.sorts),
                hidden_columns: self.hidden_columns.unwrap_or(previous.hidden_columns),
                config: self.config.unwrap_or(previous.config),
            },
            self.columns,
        )
    }
}

pub(crate) async fn view_store(
    workspace: AuthorizedWorkspace,
    principal: Principal,
    path: Path,
    request: Request,
) -> Result<Body> {
    let input = Input::request(&request)?;
    let edit = ViewEdit::parse(&input, true)?;
    let log = laravel::resolve::<EventLog>().await?;
    let table = uuid(&path, "table")?;
    repository::live_table(workspace.scope(), table).await?;
    for &column in &edit.columns {
        repository::column(workspace.scope(), table, column).await?;
    }
    replay::command(
        workspace.scope(),
        principal.id(),
        &request,
        input.payload(),
        || {
            Box::pin(async {
                let result = schema::save_view(
                    &Editor::human(&workspace, principal.id(), &log),
                    table,
                    None,
                    |old| edit.apply(old),
                )
                .await?;
                Ok(created(view_resource(result)))
            })
        },
    )
    .await
}

pub(crate) async fn view_patch(
    workspace: AuthorizedWorkspace,
    principal: Principal,
    path: Path,
    request: Request,
) -> Result<Body> {
    let edit = ViewEdit::parse(&Input::request(&request)?, false)?;
    let log = laravel::resolve::<EventLog>().await?;
    let result = schema::save_view(
        &Editor::human(&workspace, principal.id(), &log),
        uuid(&path, "table")?,
        Some(uuid(&path, "view")?),
        |old| edit.apply(old),
    )
    .await?;
    Ok(response(view_resource(result)))
}

pub(crate) async fn view_destroy(
    workspace: AuthorizedWorkspace,
    principal: Principal,
    path: Path,
) -> Result<StatusCode> {
    let log = laravel::resolve::<EventLog>().await?;
    schema::delete_view(
        &Editor::human(&workspace, principal.id(), &log),
        uuid(&path, "table")?,
        uuid(&path, "view")?,
    )
    .await?;
    Ok(StatusCode::NO_CONTENT)
}
