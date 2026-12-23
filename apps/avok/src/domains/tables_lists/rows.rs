//! Row writes serialize schema validation, cell changes, history and delivery.
//!
//! People and agents share one rule for concurrent edits. An edit may change a
//! cell when the cell still holds the value the writer read. Edits to different
//! cells of a row are merged.

use std::{collections::BTreeSet, fmt};

use laravel::{Result, http::StatusCode, str::Uuid};
use opencompany_authz::policy::ActionClass;
use serde_json::{Map, Value, json};

use super::{Editor, ROW, now};
use crate::models::{
    tables::{DataTableRow, DataTableRowVersion, repository},
    workspace_scope::WorkspaceScope,
};

/// A column-ID map. Values are opaque JSON, including null for a cleared cell.
pub type Cells = Map<String, Value>;

/// How a row edit applies its provided cells.
#[derive(Clone, Copy)]
pub enum CellEdit {
    Merge,
    Replace,
}

/// What a writer read before it edited a row. There is no variant for a writer
/// that read nothing, so no caller can skip the check by accident.
#[derive(Clone, Copy)]
pub enum RowBase {
    /// The version the writer read.
    Version(Uuid),
    /// The caller holds the table lock and compared the cells itself.
    Compared,
}

/// A refused edit: these columns hold values the writer has not read.
#[derive(Debug)]
pub struct RowConflict {
    pub current: DataTableRow,
    pub columns: Vec<String>,
}

impl fmt::Display for RowConflict {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.write_str("Someone else changed this row. Nothing was saved.")
    }
}

impl std::error::Error for RowConflict {}

/// Read a cell. A missing cell is null.
pub(crate) fn cell<'a>(cells: &'a Cells, column: &str) -> &'a Value {
    cells.get(column).unwrap_or(&Value::Null)
}

/// Columns whose value differs between two cell maps.
pub(crate) fn changed_columns(before: &Cells, after: &Cells) -> BTreeSet<String> {
    before
        .keys()
        .chain(after.keys())
        .filter(|column| cell(before, column) != cell(after, column))
        .cloned()
        .collect()
}

/// Columns where `next` replaces a value that is not in `read`. A cell that
/// already has its new value is not in the way, so a repeated edit succeeds.
pub(crate) fn unread_columns(read: &Cells, current: &Cells, next: &Cells) -> BTreeSet<String> {
    let mut columns = changed_columns(current, next);
    columns.retain(|column| cell(current, column) != cell(read, column));
    columns
}

/// Apply the shared rule to an edit based on `version`. An unknown version
/// proves nothing about what the writer read, so every change conflicts.
pub(crate) async fn stale_columns(
    scope: &WorkspaceScope,
    row: &DataTableRow,
    next: &Cells,
    version: Uuid,
    by_agent: bool,
) -> Result<BTreeSet<String>> {
    if row.version == version {
        return Ok(BTreeSet::new());
    }
    let current = cells(&row.data);
    let history = repository::versions_since(scope, row.id, version).await?;
    let Some(base) = history.first() else {
        return Ok(changed_columns(&current, next));
    };
    let mut stale = unread_columns(&cells(&base.data), &current, next);
    if !by_agent {
        // A person's edit wins over an agent's. Only another person's change
        // since that version is in the way. The history keeps the agent's value.
        let people = changed_by_people(&history, &current);
        stale.retain(|column| people.contains(column));
    }
    Ok(stale)
}

/// Columns that people changed in these entries. Each entry has the cells from
/// before its change, so the next entry, or the row itself, has the result.
fn changed_by_people(history: &[DataTableRowVersion], current: &Cells) -> BTreeSet<String> {
    let mut after = current.clone();
    let mut columns = BTreeSet::new();
    for entry in history.iter().rev() {
        let before = cells(&entry.data);
        if entry.run_id.is_none() {
            columns.extend(changed_columns(&before, &after));
        }
        after = before;
    }
    columns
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

/// Read stored view settings, whose keys are in camel case, as API fields.
pub(crate) fn snake_keys(value: &Value) -> Cells {
    cells(value)
        .into_iter()
        .map(|(key, value)| {
            let mut snake = String::new();
            for c in key.chars() {
                if c.is_ascii_uppercase() {
                    snake.push('_');
                }
                snake.push(c.to_ascii_lowercase());
            }
            (snake, value)
        })
        .collect()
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

/// Change the supplied cells, or replace all of them, when the writer has read
/// the values it replaces. Otherwise the error carries a [`RowConflict`].
pub async fn update_row(
    editor: &Editor<'_>,
    table: Uuid,
    id: Uuid,
    data: Cells,
    edit: CellEdit,
    base: RowBase,
) -> Result<DataTableRow> {
    let scope = editor.scope();
    WorkspaceScope::transaction(|| {
        Box::pin(async {
            repository::lock_table(scope, table).await?;
            let row = repository::row(scope, table, id, false).await?;
            editor.authorize(id.to_string(), ActionClass::ReversibleEdit)?;
            validate_cells(scope, table, &data).await?;
            let mut next = match edit {
                CellEdit::Merge => cells(&row.data),
                CellEdit::Replace => Cells::new(),
            };
            next.extend(data);
            if let RowBase::Version(version) = base {
                let stale =
                    stale_columns(scope, &row, &next, version, editor.run.is_some()).await?;
                if !stale.is_empty() {
                    return Err(laravel::Error::new(
                        StatusCode::PRECONDITION_FAILED,
                        RowConflict {
                            current: row,
                            columns: stale.into_iter().collect(),
                        },
                    ));
                }
            }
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

/// Soft-delete one row while retaining the before version and actor. The row
/// keeps its cells, so this loses no edit and needs no [`RowBase`].
pub async fn trash_row(editor: &Editor<'_>, table: Uuid, id: Uuid) -> Result<()> {
    change_trash(editor, table, id, true).await?;
    Ok(())
}

/// Restore a row from the same authorized table.
pub async fn restore_row(editor: &Editor<'_>, table: Uuid, id: Uuid) -> Result<DataTableRow> {
    change_trash(editor, table, id, false).await
}

/// Atomically trash a batch of live rows from one table.
pub async fn trash_rows(editor: &Editor<'_>, table: Uuid, ids: &[Uuid]) -> Result<()> {
    let scope = editor.scope();
    WorkspaceScope::transaction(|| {
        Box::pin(async {
            repository::lock_table(scope, table).await?;
            for &id in ids {
                change_trash_locked(editor, table, id, true).await?;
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
) -> Result<DataTableRow> {
    WorkspaceScope::transaction(|| {
        Box::pin(async {
            repository::lock_table(editor.scope(), table).await?;
            change_trash_locked(editor, table, id, trashed).await
        })
    })
    .await
}

async fn change_trash_locked(
    editor: &Editor<'_>,
    table: Uuid,
    id: Uuid,
    trashed: bool,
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
