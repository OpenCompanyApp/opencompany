//! Internal wire used only by the VFS supervisor and Avok's hidden worker command.

#![doc(hidden)]

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Sandbox registry names shared by the worker executable and the app.
pub const SQL: &str = "vfs_sql";
pub const RENDER: &str = "vfs_render";

/// Only the application can build these descriptors. They index a packed
/// input frame and carry no filesystem path or URL.
#[derive(Deserialize, Serialize)]
pub struct Relation {
    pub name: String,
    pub kind: InputKind,
    pub length: usize,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum InputKind {
    Rows(Vec<Column>),
    Csv,
    Json,
    Xlsx,
    Parquet,
}

/// SQL projection of a workspace column's stored JSON values.
#[derive(Deserialize, Serialize)]
pub struct Column {
    pub name: String,
    pub kind: ColumnKind,
}

#[derive(Deserialize, Serialize)]
pub enum ColumnKind {
    Boolean,
    Number,
    Text,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum OutputFormat {
    Table,
    Csv,
    Json,
}

#[derive(Deserialize, Serialize)]
pub struct Query {
    pub statement: String,
    pub relations: Vec<Relation>,
    pub format: OutputFormat,
    pub display_bytes: usize,
    pub into_bytes: Option<usize>,
    pub input_bytes: usize,
    pub memory_bytes: usize,
    pub timeout_ms: u64,
    pub rows: usize,
}

/// Machine-readable result travels separately from optional display truncation.
#[derive(Deserialize, Serialize)]
pub struct Answer {
    pub text: String,
    pub truncated: bool,
    pub into: Option<Rows>,
}

/// Full result for one explicitly requested Table insert.
#[derive(Deserialize, Serialize)]
pub struct Rows {
    pub columns: Vec<String>,
    pub rows: Vec<Vec<Value>>,
}
