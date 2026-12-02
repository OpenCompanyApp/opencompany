//! Row writes serialize schema validation, cell changes, history and delivery.

use laravel::{Result, http::StatusCode, str::Uuid};
use opencompany_authz::policy::ActionClass;
use serde_json::{Map, Value, json};

use super::{Editor, ROW, now};
use crate::{
    http::api_v1::{ErrorCode, problem},
    models::{
        tables::{DataTableRow, repository},
        workspace_scope::WorkspaceScope,
    },
};

/// A column-ID map. Values are opaque JSON, including null for a cleared cell.
pub type Cells = Map<String, Value>;

/// How a row edit applies its provided cells.
#[derive(Clone, Copy)]
pub enum CellEdit {
    Merge,
    Replace,
}

/// Read a legacy cell map. PHP can store an empty map as an empty JSON array.
pub(crate) fn cells(data: &Value) -> Cells {
    match data {
        Value::Object(object) => object.clone(),
        Value::Array(values) => values
            .iter()
            .enumerate()
            .map(|(index, value)| (index.to_string(), value.clone()))
            .collect(),
        _ => Cells::new(),
    }
}

pub(crate) async fn validate_cells(
    scope: &WorkspaceScope,
    table: Uuid,
    data: &Cells,
) -> Result<()> {
    for key in data.keys() {
        let id = Uuid::parse_str(key).map_err(|_| laravel::abort(404))?;
        let column = repository::column(scope, table, id).await?;
        if column.id.to_string() != *key {
            return Err(laravel::abort(404));
        }
    }
    Ok(())
}

/// Create a row with an attributed initial version and a transactional event.
pub async fn create_row(editor: &Editor<'_>, table: Uuid, data: Cells) -> Result<DataTableRow> {
    let scope = editor.scope();
    WorkspaceScope::transaction(|| {
        Box::pin(async {
            repository::lock_table(scope, table).await?;
            editor.authorize(table.to_string(), ActionClass::ReversibleEdit)?;
            insert_locked(editor, table, data).await
        })
    })
    .await
}

/// Publish a staged row with its original virtual identity.
pub(crate) async fn create_row_at(
    editor: &Editor<'_>,
    table: Uuid,
    id: Uuid,
    data: Cells,
) -> Result<DataTableRow> {
    let scope = editor.scope();
    repository::lock_table(scope, table).await?;
    editor.authorize(table.to_string(), ActionClass::ReversibleEdit)?;
    validate_cells(scope, table, &data).await?;
    let row = repository::insert_row_at(
        scope,
        table,
        id,
        Value::Object(data),
        Some(editor.actor),
        now(),
    )
    .await?;
    version_and_event(editor, None, &row, "created").await?;
    Ok(row)
}

/// Atomically create rows for HTTP bulk create or an already decoded import.
pub async fn create_rows(
    editor: &Editor<'_>,
    table: Uuid,
    rows: Vec<Cells>,
) -> Result<Vec<DataTableRow>> {
    let scope = editor.scope();
    WorkspaceScope::transaction(|| {
        Box::pin(async {
            repository::lock_table(scope, table).await?;
            editor.authorize(table.to_string(), ActionClass::ReversibleEdit)?;
            let mut inserted = Vec::new();
            for data in rows {
                inserted.push(insert_locked(editor, table, data).await?);
            }
            Ok(inserted)
        })
    })
    .await
}

pub(super) async fn insert_locked(
    editor: &Editor<'_>,
    table: Uuid,
    data: Cells,
) -> Result<DataTableRow> {
    validate_cells(editor.scope(), table, &data).await?;
    let row = repository::insert_row(
        editor.scope(),
        table,
        Value::Object(data),
        Some(editor.actor),
        now(),
    )
    .await?;
    version_and_event(editor, None, &row, "created").await?;
    Ok(row)
}

/// Merge against the latest committed cells or replace them. A VFS caller can
/// supply the version token it read, checked while holding the table lock.
pub async fn update_row(
    editor: &Editor<'_>,
    table: Uuid,
    id: Uuid,
    data: Cells,
    edit: CellEdit,
    expected_version: Option<&str>,
) -> Result<DataTableRow> {
    let scope = editor.scope();
    WorkspaceScope::transaction(|| {
        Box::pin(async {
            repository::lock_table(scope, table).await?;
            let row = repository::row(scope, table, id, false).await?;
            editor.authorize(id.to_string(), ActionClass::ReversibleEdit)?;
            check_version(scope, id, expected_version).await?;
            validate_cells(scope, table, &data).await?;
            let mut next = match edit {
                CellEdit::Merge => cells(&row.data),
                CellEdit::Replace => Cells::new(),
            };
            next.extend(data);
            if next == cells(&row.data) {
                return Ok(row);
            }
            let result = repository::replace_cells(scope, &row, Value::Object(next), now()).await?;
            version_and_event(editor, Some(&row), &result, "updated").await?;
            Ok(result)
        })
    })
    .await
}

/// Soft-delete one row while retaining the before version and actor.
pub async fn trash_row(
    editor: &Editor<'_>,
    table: Uuid,
    id: Uuid,
    expected_version: Option<&str>,
) -> Result<()> {
    change_trash(editor, table, id, true, expected_version).await?;
    Ok(())
}

/// Restore a row from the same authorized table.
pub async fn restore_row(
    editor: &Editor<'_>,
    table: Uuid,
    id: Uuid,
    expected_version: Option<&str>,
) -> Result<DataTableRow> {
    change_trash(editor, table, id, false, expected_version).await
}

/// Atomically trash a batch of live rows from one table.
pub async fn trash_rows(editor: &Editor<'_>, table: Uuid, ids: &[Uuid]) -> Result<()> {
    let scope = editor.scope();
    WorkspaceScope::transaction(|| {
        Box::pin(async {
            repository::lock_table(scope, table).await?;
            for &id in ids {
                change_trash_locked(editor, table, id, true, None).await?;
            }
            Ok(())
        })
    })
    .await
}

async fn change_trash(
    editor: &Editor<'_>,
    table: Uuid,
    id: Uuid,
    trashed: bool,
    expected: Option<&str>,
) -> Result<DataTableRow> {
    WorkspaceScope::transaction(|| {
        Box::pin(async {
            repository::lock_table(editor.scope(), table).await?;
            change_trash_locked(editor, table, id, trashed, expected).await
        })
    })
    .await
}

async fn change_trash_locked(
    editor: &Editor<'_>,
    table: Uuid,
    id: Uuid,
    trashed: bool,
    expected: Option<&str>,
) -> Result<DataTableRow> {
    let scope = editor.scope();
    let row = repository::row(scope, table, id, !trashed).await?;
    editor.authorize(
        id.to_string(),
        if trashed {
            ActionClass::Delete
        } else {
            ActionClass::ReversibleEdit
        },
    )?;
    check_version(scope, id, expected).await?;
    let result = repository::set_row_trash(scope, &row, Some(editor.actor), trashed, now()).await?;
    version_and_event(
        editor,
        Some(&row),
        &result,
        if trashed { "deleted" } else { "restored" },
    )
    .await?;
    Ok(result)
}

async fn check_version(scope: &WorkspaceScope, id: Uuid, expected: Option<&str>) -> Result<()> {
    if let Some(expected) = expected {
        let actual = repository::latest_version(scope, id)
            .await?
            .and_then(|version| version.after_version);
        if actual.as_deref() != Some(expected) {
            return Err(problem(
                StatusCode::CONFLICT,
                ErrorCode::Conflict,
                "The row has changed.",
            ));
        }
    }
    Ok(())
}

/// Record a complete row-cell before image. Merge conflicts are decided
/// against the saved cell map, including a same-run sequence of edits.
pub(super) async fn version_and_event(
    editor: &Editor<'_>,
    before: Option<&DataTableRow>,
    row: &DataTableRow,
    operation: &'static str,
) -> Result<()> {
    let at = now();
    repository::append_version(
        editor.scope(),
        row,
        before,
        editor.actor,
        editor.run.as_ref().map(|run| run.run_id),
        operation,
        at,
    )
    .await?;
    let snapshot = |row: &DataTableRow| json!({"data": cells(&row.data)});
    editor
        .record(
            ROW,
            row.id.to_string(),
            operation,
            before.map(snapshot),
            Some(snapshot(row)),
            at,
        )
        .await?;
    let event = match operation {
        "created" => "table.row.created",
        "updated" => "table.row.updated",
        "deleted" => "table.row.deleted",
        _ => "table.row.restored",
    };
    editor
        .emit(
            event,
            format!("tables/{}/rows/{}", row.table_id, row.id),
            "internal",
        )
        .await
}

/// Resolve CSV headers and validate every row against the locked current schema.
/// Any late parse error rolls back rows, history and notifications.
pub(crate) async fn import_rows(
    editor: &Editor<'_>,
    table: Uuid,
    format: super::transfer::Format,
    bytes: &[u8],
) -> Result<u64> {
    let scope = editor.scope();
    WorkspaceScope::transaction(|| {
        Box::pin(async {
            repository::lock_table(scope, table).await?;
            editor.authorize(table.to_string(), ActionClass::ReversibleEdit)?;
            let columns = repository::columns(scope, table).await?;
            let rows = super::transfer::import_cells(format, bytes, &columns)?;
            let ids: std::collections::BTreeSet<_> =
                columns.iter().map(|column| column.id.to_string()).collect();
            let mut count = 0;
            for data in rows {
                let data = data?;
                if !data.keys().all(|id| ids.contains(id)) {
                    return Err(laravel::abort(404));
                }
                let row = repository::insert_row(
                    scope,
                    table,
                    Value::Object(data),
                    Some(editor.actor),
                    now(),
                )
                .await?;
                version_and_event(editor, None, &row, "created").await?;
                count += 1;
            }
            Ok(count)
        })
    })
    .await
}

/// Resolve a row's current opaque history token for mount preconditions.
/// The caller has already authorized reading this workspace and table.
pub async fn version_token(
    scope: &WorkspaceScope,
    table: Uuid,
    row: Uuid,
    trashed: bool,
) -> Result<Option<String>> {
    repository::live_table(scope, table).await?;
    repository::row(scope, table, row, trashed).await?;
    Ok(repository::latest_version(scope, row)
        .await?
        .and_then(|version| version.after_version))
}
