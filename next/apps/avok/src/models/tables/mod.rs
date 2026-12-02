//! Table ownership declarations for tables and their saved views.

use laravel::{
    model::{BelongsTo, Column, model},
    str::Uuid,
};

use super::workspace_scope::{Direct, OwnedThrough, ScopedModel, Through, WorkspaceOwned};

/// A workspace-owned table. This model projects the columns needed by the ownership example.
#[model(table = "data_tables")]
pub struct DataTable {
    pub id: Uuid,
    pub workspace_id: Uuid,
    pub name: String,
}

impl ScopedModel for DataTable {
    type Owner = Direct;
}

impl WorkspaceOwned for DataTable {
    const WORKSPACE: Column<Self, Uuid> = Self::workspace_id;
}

/// A saved view whose table determines which workspace can access it.
#[model(table = "data_table_views")]
pub struct DataTableView {
    pub id: Uuid,
    pub table_id: Uuid,
    pub name: String,
    #[belongs_to]
    pub table: BelongsTo<DataTable>,
}

impl ScopedModel for DataTableView {
    type Owner = Through<DataTable>;
}

impl OwnedThrough<DataTable> for DataTableView {
    const PARENT_KEY: Column<Self, Uuid> = Self::table_id;
}
