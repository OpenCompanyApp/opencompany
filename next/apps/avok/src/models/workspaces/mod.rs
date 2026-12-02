//! Persistence for workspace settings and storage configuration.

use laravel::{
    model::{Column, model},
    str::Uuid,
    time::Timestamp,
};

use super::workspace_scope::{Direct, ScopedModel, WorkspaceOwned};

/// A configured storage disk. Its workspace column owns the whole record.
#[model(table = "workspace_disks")]
pub struct WorkspaceDisk {
    pub id: String,
    pub workspace_id: Uuid,
    pub name: String,
    pub driver: String,
    pub config: Option<String>,
    #[default]
    pub is_default: bool,
    #[default]
    pub enabled: bool,
    pub created_at: Option<Timestamp>,
    pub updated_at: Option<Timestamp>,
}

impl ScopedModel for WorkspaceDisk {
    type Owner = Direct;
}

impl WorkspaceOwned for WorkspaceDisk {
    const WORKSPACE: Column<Self, Uuid> = Self::workspace_id;
}
