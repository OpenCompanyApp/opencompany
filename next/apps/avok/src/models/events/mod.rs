//! Ownership declarations for workspace events and their current cursor state.

use laravel::{
    model::{Column, model},
    str::Uuid,
};

use super::workspace_scope::{Direct, ScopedModel, WorkspaceOwned};

/// Identity and position of an immutable event, owned directly by its workspace.
#[model(table = "workspace_events")]
pub struct WorkspaceEvent {
    pub id: Uuid,
    pub workspace_id: Uuid,
    pub position: i64,
}

impl ScopedModel for WorkspaceEvent {
    type Owner = Direct;
}

impl WorkspaceOwned for WorkspaceEvent {
    const WORKSPACE: Column<Self, Uuid> = Self::workspace_id;
}

/// The transactional high-water mark and retention floor of one workspace.
#[model(table = "workspace_event_logs")]
pub struct WorkspaceEventLog {
    #[key]
    pub workspace_id: Uuid,
    pub namespace: Uuid,
    pub position: i64,
    pub retention_floor: i64,
}

impl ScopedModel for WorkspaceEventLog {
    type Owner = Direct;
}

impl WorkspaceOwned for WorkspaceEventLog {
    const WORKSPACE: Column<Self, Uuid> = Self::workspace_id;
}
