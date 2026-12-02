//! Workspace ownership declarations for changes persistence.

use laravel::{
    model::{Column, model},
    str::Uuid,
    time::civil::DateTime,
};
use serde_json::Value;

use super::workspace_scope::{Direct, ScopedModel, WorkspaceOwned};

pub(crate) mod repository;

/// Append-only agent mutation with a single revert stamp.
#[model(table = "change_records")]
pub struct ChangeRecord {
    pub id: Uuid,
    pub workspace_id: Uuid,
    pub run_id: Option<Uuid>,
    pub agent_id: Option<String>,
    pub subject_type: String,
    pub subject_id: String,
    pub operation: String,
    pub before: Option<Value>,
    pub after: Option<Value>,
    pub reverted_at: Option<DateTime>,
    pub reverted_by_id: Option<String>,
    #[column("created_at")]
    pub created_on: Option<DateTime>,
}

impl ScopedModel for ChangeRecord {
    type Owner = Direct;
}

impl WorkspaceOwned for ChangeRecord {
    const WORKSPACE: Column<Self, Uuid> = Self::workspace_id;
}
