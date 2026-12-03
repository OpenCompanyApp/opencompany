//! Read-only table and list projections for the VFS. The caller's authorized
//! workspace capability includes its agent and represented human.

use laravel::{Result, str::Uuid};
use serde_json::{Value, json};

use crate::{
    domains::workspace_view::WorkspaceView,
    models::{
        lists::{ListItem, repository as lists},
        tables::{DataTable, DataTableColumn, DataTableRow, repository as tables},
        tables_lists_page::{Page, PageRequest},
        workspaces,
    },
};

use super::rows;

/// Load a bounded page in the catalog's stable name order.
pub(crate) async fn tables(view: &WorkspaceView, limit: u32) -> Result<Vec<DataTable>> {
    Ok(
        tables::table_page(view.scope(), PageRequest::parse(limit, None)?)
            .await?
            .data,
    )
}

/// Resolve a live table by its authorized opaque ID.
pub(crate) async fn live_table(view: &WorkspaceView, id: Uuid) -> Result<DataTable> {
    tables::live_table(view.scope(), id).await
}

/// Return governed table schema including stable column IDs.
pub(crate) async fn schema(view: &WorkspaceView, table: &DataTable) -> Result<Value> {
    let columns = columns(view, table).await?;
    let ids: serde_json::Map<_, _> = columns
        .iter()
        .map(|column| (column.name.clone(), json!(column.id)))
        .collect();
    Ok(json!({
        "id": table.id, "name": table.name, "description": table.description,
        "canonical_path": format!("/tables/by-id/{}", table.id),
        "columns": columns.iter().map(column_wire).collect::<Vec<_>>(),
        "column_ids": ids,
        "row_shape": "{\"id\",\"path\",\"version\",\"data\":{ColumnName: value},\"data_by_column_id\":{columnId: value}}",
    }))
}

/// Query row records in recent-first order using the Tables repository's
/// keyset. The outer VFS cursor authenticates the opaque repository position.
pub(crate) async fn row_page(
    view: &WorkspaceView,
    table: &DataTable,
    trashed: bool,
    limit: u32,
    cursor: Option<&str>,
) -> Result<Page<DataTableRow>> {
    tables::row_page(
        view.scope(),
        table.id,
        trashed,
        None,
        PageRequest::parse(limit, cursor)?,
    )
    .await
}

pub(crate) async fn columns(
    view: &WorkspaceView,
    table: &DataTable,
) -> Result<Vec<DataTableColumn>> {
    tables::columns(view.scope(), table.id).await
}

pub(crate) async fn row(
    view: &WorkspaceView,
    table: &DataTable,
    id: Uuid,
    trashed: bool,
) -> Result<DataTableRow> {
    tables::row(view.scope(), table.id, id, trashed).await
}

/// Format one row with names for display and stable UUID keys for changes.
pub(crate) async fn row_payload(
    view: &WorkspaceView,
    table: &DataTable,
    row: &DataTableRow,
    columns: &[DataTableColumn],
) -> Result<Value> {
    let version =
        rows::version_token(view.scope(), table.id, row.id, row.deleted_at.is_some()).await?;
    Ok(render_row(table, row, columns, version))
}

/// Render a persisted row or its staged counterpart from the same fields.
pub(crate) fn render_row(
    table: &DataTable,
    row: &DataTableRow,
    columns: &[DataTableColumn],
    version: Option<String>,
) -> Value {
    let mut duplicates = std::collections::BTreeSet::new();
    let mut data = serde_json::Map::new();
    for column in columns {
        if data
            .insert(
                column.name.clone(),
                row.data
                    .get(column.id.to_string())
                    .cloned()
                    .unwrap_or(Value::Null),
            )
            .is_some()
        {
            duplicates.insert(&column.name);
        }
    }
    for name in &duplicates {
        data.remove(name.as_str());
    }
    let trashed = row.deleted_at.is_some();
    let mut value = json!({
        "id": row.id, "table_id": table.id, "path": format!("/tables/by-id/{}/rows/by-id/{}.json", table.id, row.id),
        "data": data, "data_by_column_id": row.data, "version": version,
        "columns": columns.iter().map(column_wire).collect::<Vec<_>>(),
        "ambiguous_column_names": duplicates,
    });
    if trashed {
        value["trashed"] = json!(true);
        value["deleted_at"] = json!(row.deleted_at);
    }
    value
}

fn column_wire(column: &DataTableColumn) -> Value {
    json!({ "id": column.id, "name": column.name, "type": column.r#type,
        "required": column.required, "order": column.order, "options": column.options })
}

pub(crate) async fn saved_views(view: &WorkspaceView, table: &DataTable) -> Result<Vec<Value>> {
    Ok(tables::views(view.scope(), table.id)
        .await?
        .into_iter()
        .map(|row| {
            json!({
                "id": row.id, "name": row.name, "type": row.r#type,
                "config": row.config, "table_id": table.id,
            })
        })
        .collect())
}

/// Read one list item with the requested trash state.
pub(crate) async fn item(view: &WorkspaceView, id: &str, trashed: bool) -> Result<ListItem> {
    lists::item(view.scope(), id, Some(trashed)).await
}

pub(crate) async fn items(
    view: &WorkspaceView,
    parent: Option<&str>,
    folder: Option<bool>,
    trashed: bool,
    limit: u32,
) -> Result<Vec<ListItem>> {
    Ok(lists::item_page(
        view.scope(),
        trashed,
        folder,
        parent,
        PageRequest::parse(limit, None)?,
    )
    .await?
    .data)
}

/// Identity of a list record revision, including mutable metadata.
pub(crate) fn list_version(item: &ListItem) -> String {
    use sha2::{Digest, Sha256};
    hex::encode(Sha256::digest(
        json!([
            item.updated_on,
            item.title,
            item.description,
            item.status,
            item.priority,
            item.assignee_id,
            item.due_date,
            item.parent_id,
            item.deleted_at,
        ])
        .to_string(),
    ))
}

/// Build markdown front matter with escaped scalars, preserving multiline body
/// bytes. JSON-quoted strings are valid YAML scalar syntax.
pub(crate) async fn item_markdown(view: &WorkspaceView, item: &ListItem) -> Result<String> {
    let assignee = match item.assignee_id.as_deref() {
        Some(id) => workspaces::participant(view.scope(), id)
            .await?
            .map(|person| person.name),
        None => None,
    };
    let project = match item.parent_id.as_deref() {
        Some(id) => Some(lists::item(view.scope(), id, None).await?.title),
        None => None,
    };
    let mut text = "---\n".to_owned();
    for (key, value) in [
        ("id", json!(item.id)),
        ("title", json!(item.title)),
        ("status", json!(item.status)),
        ("priority", json!(item.priority)),
        ("assignee", json!(assignee)),
        ("assignee_id", json!(item.assignee_id)),
        ("due_date", json!(item.due_date)),
        ("project", json!(project)),
        ("project_id", json!(item.parent_id)),
        ("version", json!(list_version(item))),
    ] {
        let value = if value.is_null() {
            "~".to_owned()
        } else {
            value.to_string()
        };
        text.push_str(&format!("{key}: {value}\n"));
    }
    text.push_str("---\n\n");
    text.push_str(&item.description);
    Ok(text)
}

/// Lock the live table for an adapter's version and per-cell precondition
/// checks. The caller must keep its transaction through the domain write.
pub(crate) async fn lock_table(view: &WorkspaceView, table: Uuid) -> Result<()> {
    tables::lock_table(view.scope(), table).await.map(|_| ())
}
