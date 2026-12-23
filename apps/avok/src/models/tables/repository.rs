//! Queries and persistence for table schemas, live rows, trash and version history.

use laravel::{Result, str::Uuid, time::civil::DateTime, validation::InvalidInput};
use serde_json::Value;

use super::{DataTable, DataTableColumn, DataTableRow, DataTableRowVersion, DataTableView};
use crate::models::{
    tables_lists_page::{Page, PageRequest, page_by},
    workspace_scope::{ScopedChanges, ScopedQuery, WorkspaceScope},
};

/// Resolve the table in the workspace.
pub(crate) async fn live_table(scope: &WorkspaceScope, id: Uuid) -> Result<DataTable> {
    found(
        scope
            .query::<DataTable>()
            .filter(DataTable::id.eq(id) & DataTable::deleted_at.is_null())
            .first()
            .await?,
    )
}

/// Lock the owning table before a schema or row mutation. This serializes
/// schema validation with deletion and fixes lock order for batch writes.
pub(crate) async fn lock_table(scope: &WorkspaceScope, id: Uuid) -> Result<DataTable> {
    lock_table_state(scope, id, false).await
}

/// Resolve the expected definition state while holding the table lock.
pub(crate) async fn lock_table_state(
    scope: &WorkspaceScope,
    id: Uuid,
    trashed: bool,
) -> Result<DataTable> {
    found(
        scope
            .lock::<DataTable>(id)
            .await?
            .filter(|table| table.deleted_at.is_some() == trashed),
    )
}

/// Hide or restore a definition without changing any child trash states.
pub(crate) async fn set_table_trash(
    scope: &WorkspaceScope,
    id: Uuid,
    deleted: Option<DateTime>,
    now: DateTime,
) -> Result<()> {
    WorkspaceScope::update(
        scope,
        id,
        ScopedChanges::default()
            .set(DataTable::deleted_at, deleted)?
            .set(DataTable::purge_approval_id, None::<String>)?
            .set(DataTable::updated_on, Some(now))?,
    )
    .await?;
    Ok(())
}

/// Pin the pending decision to the table's currently locked trash visit.
pub(crate) async fn attach_purge(scope: &WorkspaceScope, id: Uuid, approval: &str) -> Result<()> {
    WorkspaceScope::update(
        scope,
        id,
        ScopedChanges::default().set(DataTable::purge_approval_id, Some(approval.to_owned()))?,
    )
    .await?;
    Ok(())
}

/// Conceal missing and foreign records identically.
pub(crate) fn found<T>(value: Option<T>) -> Result<T> {
    value.ok_or_else(|| laravel::abort(404))
}

/// Resolve a column through the specific table in the path.
pub(crate) async fn column(
    scope: &WorkspaceScope,
    table: Uuid,
    id: Uuid,
) -> Result<DataTableColumn> {
    found(
        scope
            .query::<DataTableColumn>()
            .filter(DataTableColumn::table_id.eq(table) & DataTableColumn::id.eq(id))
            .first()
            .await?,
    )
}

/// Resolve a view through the specific table in the path.
pub(crate) async fn view(scope: &WorkspaceScope, table: Uuid, id: Uuid) -> Result<DataTableView> {
    found(
        scope
            .query::<DataTableView>()
            .filter(DataTableView::table_id.eq(table) & DataTableView::id.eq(id))
            .first()
            .await?,
    )
}

/// Resolve a row only in the expected table and trash state.
pub(crate) async fn row(
    scope: &WorkspaceScope,
    table: Uuid,
    id: Uuid,
    trashed: bool,
) -> Result<DataTableRow> {
    found(
        row_query(scope, table, trashed)
            .filter(DataTableRow::id.eq(id))
            .first()
            .await?,
    )
}

/// All rows of one table in one trash state.
pub(super) fn row_query(
    scope: &WorkspaceScope,
    table: Uuid,
    trashed: bool,
) -> ScopedQuery<DataTableRow> {
    let state = if trashed {
        DataTableRow::deleted_at.is_not_null()
    } else {
        DataTableRow::deleted_at.is_null()
    };
    scope
        .query::<DataTableRow>()
        .filter(DataTableRow::table_id.eq(table) & state)
}

/// Resolve an active row by UUID, with ownership enforced through its table.
pub(crate) async fn live_row(scope: &WorkspaceScope, id: Uuid) -> Result<DataTableRow> {
    found(
        scope
            .query::<DataTableRow>()
            .filter(DataTableRow::id.eq(id) & DataTableRow::deleted_at.is_null())
            .first()
            .await?,
    )
}

/// Offset pagination is retained for the legacy Ruby table tool contract.
pub(crate) async fn ruby_rows(
    scope: &WorkspaceScope,
    table: Uuid,
    search: Option<&str>,
    offset: u64,
    limit: u64,
) -> Result<Vec<DataTableRow>> {
    let mut query = row_query(scope, table, false);
    if let Some(search) = search {
        query = query.filter(DataTableRow::data.expr().contains(search));
    }
    query
        .order_by(DataTableRow::created_on.desc())
        .order_by(DataTableRow::id.desc())
        .offset(offset)
        .limit(limit)
        .get()
        .await
}

/// Count live rows and column definitions for the catalog.
pub(crate) async fn counts(scope: &WorkspaceScope, table: Uuid) -> Result<(u64, u64)> {
    Ok((
        scope
            .query::<DataTableColumn>()
            .filter(DataTableColumn::table_id.eq(table))
            .count()
            .await?,
        row_query(scope, table, false).count().await?,
    ))
}

/// Read all schema columns in saved order for validation and cloning.
pub(crate) async fn columns(scope: &WorkspaceScope, table: Uuid) -> Result<Vec<DataTableColumn>> {
    scope
        .query::<DataTableColumn>()
        .filter(DataTableColumn::table_id.eq(table))
        .order_by(DataTableColumn::order.asc())
        .order_by(DataTableColumn::id.asc())
        .get()
        .await
}

/// Read all views for schema duplication.
pub(crate) async fn views(scope: &WorkspaceScope, table: Uuid) -> Result<Vec<DataTableView>> {
    scope
        .query::<DataTableView>()
        .filter(DataTableView::table_id.eq(table))
        .get()
        .await
}

/// Read live rows by UUID batches for a stable duplication or export scan.
pub(crate) async fn rows_after(
    scope: &WorkspaceScope,
    table: Uuid,
    after: Option<Uuid>,
) -> Result<Vec<DataTableRow>> {
    let mut query = row_query(scope, table, false);
    if let Some(after) = after {
        query = query.filter(DataTableRow::id.gt(after));
    }
    query
        .order_by(DataTableRow::id.asc())
        .limit(100)
        .get()
        .await
}

pub(crate) async fn table_page(
    scope: &WorkspaceScope,
    request: PageRequest<DateTime, Uuid>,
) -> Result<Page<DataTable>> {
    page_by(
        scope
            .query::<DataTable>()
            .filter(DataTable::deleted_at.is_null()),
        request,
        DataTable::created_on.expr(),
        DataTable::id.expr(),
        true,
        |row| (row.created_on, row.id),
    )
    .await
}

pub(crate) async fn trash_page(
    scope: &WorkspaceScope,
    request: PageRequest<Uuid, Uuid>,
) -> Result<Page<DataTable>> {
    page_by(
        scope
            .query::<DataTable>()
            .filter(DataTable::deleted_at.is_not_null()),
        request,
        DataTable::id.expr(),
        DataTable::id.expr(),
        false,
        |row| (Some(row.id), row.id),
    )
    .await
}

pub(crate) async fn column_page(
    scope: &WorkspaceScope,
    table: Uuid,
    request: PageRequest<i32, Uuid>,
) -> Result<Page<DataTableColumn>> {
    page_by(
        scope
            .query::<DataTableColumn>()
            .filter(DataTableColumn::table_id.eq(table)),
        request,
        DataTableColumn::order.expr(),
        DataTableColumn::id.expr(),
        false,
        |row| (Some(row.order), row.id),
    )
    .await
}

pub(crate) async fn view_page(
    scope: &WorkspaceScope,
    table: Uuid,
    request: PageRequest<DateTime, Uuid>,
) -> Result<Page<DataTableView>> {
    page_by(
        scope
            .query::<DataTableView>()
            .filter(DataTableView::table_id.eq(table)),
        request,
        DataTableView::created_on.expr(),
        DataTableView::id.expr(),
        false,
        |row| (row.created_on, row.id),
    )
    .await
}

/// Editable table metadata shared by create, patch and duplicate.
pub(crate) struct TableFields {
    pub name: String,
    pub description: Option<String>,
    pub icon: Option<String>,
}

/// Persist mutable table fields, with insertion and update sharing defaults
/// chosen by the domain. Nullable fields can be deliberately cleared.
pub(crate) async fn save_table(
    scope: &WorkspaceScope,
    id: Uuid,
    new: bool,
    fields: TableFields,
    creator: Option<String>,
    now: DateTime,
) -> Result<DataTable> {
    let fields = ScopedChanges::default()
        .set(DataTable::name, fields.name)?
        .set(DataTable::description, fields.description)?
        .set(DataTable::icon, fields.icon)?
        .set(DataTable::updated_on, Some(now))?;
    if new {
        return found(
            WorkspaceScope::create(
                scope,
                id,
                (),
                fields
                    .set(DataTable::created_by, creator)?
                    .set(DataTable::created_on, Some(now))?,
            )
            .await?,
        );
    }
    WorkspaceScope::update(scope, id, fields).await?;
    live_table(scope, id).await
}

pub(crate) async fn remove_table(scope: &WorkspaceScope, id: Uuid) -> Result<()> {
    found((WorkspaceScope::delete::<DataTable>(scope, id).await? == 1).then_some(()))
}

/// Values shared by column create, patch and duplicate.
pub(crate) struct ColumnFields {
    pub name: String,
    pub kind: String,
    pub options: Option<Value>,
    pub required: bool,
    pub order: i32,
}

pub(crate) async fn save_column(
    scope: &WorkspaceScope,
    table: Uuid,
    id: Option<Uuid>,
    fields: ColumnFields,
    now: DateTime,
) -> Result<DataTableColumn> {
    let changes = ScopedChanges::default()
        .set(DataTableColumn::name, fields.name)?
        .set(DataTableColumn::r#type, fields.kind)?
        .set(DataTableColumn::options, fields.options)?
        .set(DataTableColumn::required, fields.required)?
        .set(DataTableColumn::order, fields.order)?
        .set(DataTableColumn::updated_on, Some(now))?;
    if let Some(id) = id {
        WorkspaceScope::update(scope, id, changes).await?;
        column(scope, table, id).await
    } else {
        found(
            WorkspaceScope::create(
                scope,
                Uuid::new_v4(),
                table,
                changes.set(DataTableColumn::created_on, Some(now))?,
            )
            .await?,
        )
    }
}

pub(crate) async fn remove_column(scope: &WorkspaceScope, table: Uuid, id: Uuid) -> Result<()> {
    column(scope, table, id).await?;
    WorkspaceScope::delete::<DataTableColumn>(scope, id).await?;
    Ok(())
}

pub(crate) async fn set_column_position(
    scope: &WorkspaceScope,
    table: Uuid,
    id: Uuid,
    order: i32,
    now: DateTime,
) -> Result<()> {
    column(scope, table, id).await?;
    WorkspaceScope::update(
        scope,
        id,
        ScopedChanges::default()
            .set(DataTableColumn::order, order)?
            .set(DataTableColumn::updated_on, Some(now))?,
    )
    .await?;
    Ok(())
}

/// Saved view storage fields. Nested keys use the historical casing.
pub(crate) struct ViewFields {
    pub name: String,
    pub kind: String,
    pub filters: Option<Value>,
    pub sorts: Option<Value>,
    pub hidden_columns: Option<Value>,
    pub config: Option<Value>,
}

pub(crate) async fn save_view(
    scope: &WorkspaceScope,
    table: Uuid,
    id: Option<Uuid>,
    fields: ViewFields,
    now: DateTime,
) -> Result<DataTableView> {
    let changes = ScopedChanges::default()
        .set(DataTableView::name, fields.name)?
        .set(DataTableView::r#type, fields.kind)?
        .set(DataTableView::filters, fields.filters)?
        .set(DataTableView::sorts, fields.sorts)?
        .set(DataTableView::hidden_columns, fields.hidden_columns)?
        .set(DataTableView::config, fields.config)?
        .set(DataTableView::updated_on, Some(now))?;
    if let Some(id) = id {
        WorkspaceScope::update(scope, id, changes).await?;
        view(scope, table, id).await
    } else {
        found(
            WorkspaceScope::create(
                scope,
                Uuid::new_v4(),
                table,
                changes.set(DataTableView::created_on, Some(now))?,
            )
            .await?,
        )
    }
}

pub(crate) async fn remove_view(scope: &WorkspaceScope, table: Uuid, id: Uuid) -> Result<()> {
    view(scope, table, id).await?;
    WorkspaceScope::delete::<DataTableView>(scope, id).await?;
    Ok(())
}

/// Insert a row while the caller owns the table lock.
pub(crate) async fn insert_row(
    scope: &WorkspaceScope,
    table: Uuid,
    data: Value,
    creator: Option<&str>,
    now: DateTime,
) -> Result<DataTableRow> {
    insert_row_at(scope, table, Uuid::new_v4(), data, creator, now).await
}

/// Refuse a NUL character. PostgreSQL stores it in JSON but cannot read any
/// cell of such a row, so one row would break every filter and sort.
fn check_readable(data: &Value) -> Result<()> {
    fn holds_nul(value: &Value) -> bool {
        match value {
            Value::String(text) => text.contains('\0'),
            Value::Array(items) => items.iter().any(holds_nul),
            Value::Object(fields) => fields
                .iter()
                .any(|(key, value)| key.contains('\0') || holds_nul(value)),
            _ => false,
        }
    }
    if holds_nul(data) {
        return Err(InvalidInput::new()
            .with("data", "A cell cannot hold a NUL character.")
            .into());
    }
    Ok(())
}

/// Insert a row under the ID allocated by a workspace-bound draft.
pub(crate) async fn insert_row_at(
    scope: &WorkspaceScope,
    table: Uuid,
    id: Uuid,
    data: Value,
    creator: Option<&str>,
    now: DateTime,
) -> Result<DataTableRow> {
    check_readable(&data)?;
    found(
        WorkspaceScope::create(
            scope,
            id,
            table,
            ScopedChanges::default()
                .set(DataTableRow::version, Uuid::new_v4())?
                .set(DataTableRow::data, data)?
                .set(DataTableRow::created_by, creator.map(str::to_owned))?
                .set(DataTableRow::created_on, Some(now))?
                .set(DataTableRow::updated_on, Some(now))?,
        )
        .await?,
    )
}

/// Replace a locked row's cells without changing ownership or trash state.
pub(crate) async fn replace_cells(
    scope: &WorkspaceScope,
    row: &DataTableRow,
    data: Value,
    now: DateTime,
) -> Result<DataTableRow> {
    check_readable(&data)?;
    WorkspaceScope::update(
        scope,
        row.id,
        ScopedChanges::default()
            .set(DataTableRow::version, Uuid::new_v4())?
            .set(DataTableRow::data, data)?
            .set(DataTableRow::updated_on, Some(now))?,
    )
    .await?;
    self::row(scope, row.table_id, row.id, false).await
}

/// Change the trash state of a locked row, retaining its data and attribution.
pub(crate) async fn set_row_trash(
    scope: &WorkspaceScope,
    row: &DataTableRow,
    actor: Option<&str>,
    trashed: bool,
    now: DateTime,
) -> Result<DataTableRow> {
    WorkspaceScope::update(
        scope,
        row.id,
        ScopedChanges::default()
            .set(DataTableRow::version, Uuid::new_v4())?
            .set(DataTableRow::deleted_at, trashed.then_some(now))?
            .set(
                DataTableRow::deleted_by,
                actor.filter(|_| trashed).map(str::to_owned),
            )?
            .set(DataTableRow::updated_on, Some(now))?,
    )
    .await?;
    self::row(scope, row.table_id, row.id, trashed).await
}

/// Read what happened to a row since `version`, oldest first. Each entry holds
/// the cells from before its change, so the first one holds the cells of
/// `version`. Empty when the history has no such version.
pub(crate) async fn versions_since(
    scope: &WorkspaceScope,
    row: Uuid,
    version: Uuid,
) -> Result<Vec<DataTableRowVersion>> {
    let history = || {
        scope
            .query::<DataTableRowVersion>()
            .filter(DataTableRowVersion::row_id.eq(row))
    };
    let Some(first) = history()
        .filter(DataTableRowVersion::before_version.eq(Some(version.to_string())))
        .first()
        .await?
    else {
        return Ok(Vec::new());
    };
    history()
        .filter(DataTableRowVersion::version_number.ge(first.version_number))
        .order_by(DataTableRowVersion::version_number.asc())
        .get()
        .await
}

/// Record the change that produced `row` while the table lock serializes
/// numbering. The entry keeps the previous cells and links both versions.
pub(crate) async fn append_version(
    scope: &WorkspaceScope,
    row: &DataTableRow,
    previous: Option<&DataTableRow>,
    author: &str,
    run: Option<Uuid>,
    description: &str,
    now: DateTime,
) -> Result<()> {
    let last = scope
        .query::<DataTableRowVersion>()
        .filter(DataTableRowVersion::row_id.eq(row.id))
        .order_by(DataTableRowVersion::version_number.desc())
        .first()
        .await?
        .map_or(0, |version| version.version_number);
    let next = last
        .checked_add(1)
        .ok_or_else(|| laravel::Error::msg("Row history limit reached."))?;
    found(
        WorkspaceScope::create(
            scope,
            row.version,
            row.id,
            ScopedChanges::default()
                .set(DataTableRowVersion::workspace_id, scope.id().to_string())?
                .set(DataTableRowVersion::table_id, row.table_id)?
                .set(DataTableRowVersion::version_number, next)?
                .set(
                    DataTableRowVersion::data,
                    previous.map_or_else(|| serde_json::json!({}), |old| old.data.clone()),
                )?
                .set(DataTableRowVersion::author_id, Some(author.to_owned()))?
                .set(DataTableRowVersion::run_id, run.map(|id| id.to_string()))?
                .set(
                    DataTableRowVersion::before_version,
                    previous.map(|old| old.version.to_string()),
                )?
                .set(
                    DataTableRowVersion::after_version,
                    Some(row.version.to_string()),
                )?
                .set(
                    DataTableRowVersion::change_description,
                    Some(description.to_owned()),
                )?
                .set(DataTableRowVersion::created_on, Some(now))?
                .set(DataTableRowVersion::updated_on, Some(now))?,
        )
        .await?,
    )?;
    Ok(())
}

/// Resolve a row by ID inside the workspace for a checked change record.
pub(crate) async fn revert_target(
    scope: &WorkspaceScope,
    id: Uuid,
) -> Result<Option<DataTableRow>> {
    scope.find::<DataTableRow>(id).await
}

/// Populate the stale trash checked by the two-person purge browser flow.
pub(crate) async fn seed_retired_inventory(
    scope: &WorkspaceScope,
    owner: &str,
    now: DateTime,
) -> Result<()> {
    let expired = now.checked_sub(laravel::time::Span::new().days(31))?;
    for scheme in ["light", "dark"] {
        let name = format!("Retired inventory ({scheme})");
        let table = scope
            .query::<DataTable>()
            .filter(DataTable::name.eq(name.as_str()))
            .first()
            .await?;
        let table = match table {
            Some(table) => table,
            None => {
                save_table(
                    scope,
                    Uuid::new_v4(),
                    true,
                    TableFields {
                        name,
                        description: None,
                        icon: None,
                    },
                    Some(owner.into()),
                    now,
                )
                .await?
            }
        };
        if table.deleted_at.is_none() {
            set_table_trash(scope, table.id, Some(expired), now).await?;
        }
    }
    Ok(())
}

/// Install the table used by the backend-neutral browser tests. Caller is
/// the test-only seeder, which serializes fixture adoption per workspace.
pub(crate) async fn seed_inventory(
    scope: &WorkspaceScope,
    owner: &str,
    now: DateTime,
) -> Result<()> {
    let table = scope
        .query::<DataTable>()
        .filter(DataTable::name.eq("Reference Inventory") & DataTable::deleted_at.is_null())
        .first()
        .await?;
    let table = match table {
        Some(table) => table,
        None => {
            save_table(
                scope,
                Uuid::new_v4(),
                true,
                TableFields {
                    name: "Reference Inventory".into(),
                    description: Some("Shared office equipment".into()),
                    icon: Some("ph:package".into()),
                },
                Some(owner.into()),
                now,
            )
            .await?
        }
    };
    let column = match columns(scope, table.id)
        .await?
        .into_iter()
        .find(|column| column.name == "Equipment")
    {
        Some(column) => column,
        None => {
            save_column(
                scope,
                table.id,
                None,
                ColumnFields {
                    name: "Equipment".into(),
                    kind: "text".into(),
                    options: None,
                    order: 0,
                    required: false,
                },
                now,
            )
            .await?
        }
    };
    if !row_query(scope, table.id, false)
        .filter(DataTableRow::created_by.eq(owner))
        .exists()
        .await?
    {
        insert_row(
            scope,
            table.id,
            serde_json::json!({ column.id.to_string(): "Desk lamp" }),
            Some(owner),
            now,
        )
        .await?;
    }
    Ok(())
}

/// Select a bounded batch of table definitions eligible for retention review.
pub(crate) async fn expired_definitions(
    scope: &WorkspaceScope,
    cutoff: DateTime,
    after: Option<Uuid>,
) -> Result<Vec<DataTable>> {
    let mut query = scope
        .query::<DataTable>()
        .filter(DataTable::deleted_at.le(Some(cutoff)));
    if let Some(after) = after {
        query = query.filter(DataTable::id.gt(after));
    }
    query.order_by(DataTable::id.asc()).limit(100).get().await
}
