//! Workspace ownership declarations for tables persistence.

use laravel::{
    model::{Column, model},
    str::Uuid,
    time::civil::DateTime,
};
use serde_json::Value;

use super::workspace_scope::{Direct, OwnedThrough, ScopedModel, Through, WorkspaceOwned};

mod cells;
pub(crate) mod repository;
pub(crate) mod row_query;

/// The workspace-owned table model.
pub type DataTable = TableDefinition;

/// Workspace catalog entry and owning record for its schema and rows.
#[model(table = "data_tables")]
pub struct TableDefinition {
    pub id: Uuid,
    pub workspace_id: Uuid,
    pub name: String,
    pub description: Option<String>,
    pub icon: Option<String>,
    pub created_by: Option<String>,
    #[column("created_at")]
    pub created_on: Option<DateTime>,
    #[column("updated_at")]
    pub updated_on: Option<DateTime>,
    pub deleted_at: Option<DateTime>,
    pub purge_approval_id: Option<String>,
}

impl ScopedModel for TableDefinition {
    type Owner = Direct;
}

impl WorkspaceOwned for TableDefinition {
    const WORKSPACE: Column<Self, Uuid> = Self::workspace_id;
}

/// Typed table column. Options remain opaque JSON for legacy compatibility.
#[model(table = "data_table_columns")]
pub struct DataTableColumn {
    pub id: Uuid,
    pub table_id: Uuid,
    pub name: String,
    pub r#type: String,
    pub options: Option<Value>,
    pub order: i32,
    pub required: bool,
    #[column("created_at")]
    pub created_on: Option<DateTime>,
    #[column("updated_at")]
    pub updated_on: Option<DateTime>,
}

impl ScopedModel for DataTableColumn {
    type Owner = Through<DataTable>;
}

impl OwnedThrough<DataTable> for DataTableColumn {
    const PARENT_KEY: Column<Self, Uuid> = Self::table_id;
}

/// Row data keyed by column UUID, including its soft-delete state.
#[model(table = "data_table_rows")]
#[derive(serde::Deserialize)]
pub struct DataTableRow {
    pub id: Uuid,
    pub table_id: Uuid,
    /// Opaque token of this state of the row. Every write replaces it.
    /// A change set frozen before the column existed reads as the nil version.
    #[serde(default)]
    pub version: Uuid,
    pub data: Value,
    pub created_by: Option<String>,
    #[column("created_at")]
    pub created_on: Option<DateTime>,
    #[column("updated_at")]
    pub updated_on: Option<DateTime>,
    pub deleted_at: Option<DateTime>,
    pub deleted_by: Option<String>,
}

/// Project an inserted row without issuing a database write.
pub(crate) fn draft_row(
    table_id: Uuid,
    id: Uuid,
    data: Value,
    actor: &str,
    at: DateTime,
) -> DataTableRow {
    DataTableRow {
        __connection: Default::default(),
        id,
        table_id,
        version: Uuid::nil(),
        data,
        created_by: Some(actor.to_owned()),
        created_on: Some(at),
        updated_on: Some(at),
        deleted_at: None,
        deleted_by: None,
    }
}

impl ScopedModel for DataTableRow {
    type Owner = Through<DataTable>;
}

impl OwnedThrough<DataTable> for DataTableRow {
    const PARENT_KEY: Column<Self, Uuid> = Self::table_id;
}

/// Saved view whose table determines which workspace can access it.
#[model(table = "data_table_views")]
pub struct DataTableView {
    pub id: Uuid,
    pub table_id: Uuid,
    pub name: String,
    pub r#type: String,
    pub filters: Option<Value>,
    pub sorts: Option<Value>,
    pub hidden_columns: Option<Value>,
    pub config: Option<Value>,
    #[column("created_at")]
    pub created_on: Option<DateTime>,
    #[column("updated_at")]
    pub updated_on: Option<DateTime>,
}

impl ScopedModel for DataTableView {
    type Owner = Through<DataTable>;
}

impl OwnedThrough<DataTable> for DataTableView {
    const PARENT_KEY: Column<Self, Uuid> = Self::table_id;
}

/// History owned by the row through its real foreign key. Legacy workspace and table fields are metadata.
#[model(table = "data_table_row_versions")]
pub struct DataTableRowVersion {
    pub id: Uuid,
    pub row_id: Uuid,
    pub workspace_id: String,
    pub table_id: Uuid,
    pub version_number: i32,
    pub data: Value,
    pub author_id: Option<String>,
    pub run_id: Option<String>,
    pub before_version: Option<String>,
    pub after_version: Option<String>,
    pub change_description: Option<String>,
    #[column("created_at")]
    pub created_on: Option<DateTime>,
    #[column("updated_at")]
    pub updated_on: Option<DateTime>,
}

impl ScopedModel for DataTableRowVersion {
    type Owner = Through<DataTableRow>;
}

impl OwnedThrough<DataTableRow> for DataTableRowVersion {
    const PARENT_KEY: Column<Self, Uuid> = Self::row_id;
}
