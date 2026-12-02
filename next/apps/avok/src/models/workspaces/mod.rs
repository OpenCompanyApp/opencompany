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

use super::{global_tables, workspace_scope::WorkspaceScope};

/// The workspace-authorized projection used by chat and agent callers.
#[derive(Clone, Debug, serde::Serialize, laravel::db::FromRow)]
pub struct Participant {
    pub id: String,
    pub name: String,
    #[serde(rename = "type")]
    pub kind: String,
    pub avatar: Option<String>,
    pub agent_type: Option<String>,
    pub status: String,
    pub presence: String,
}

/// Resolve one ID through the human membership or the agent's workspace owner.
pub async fn participant(scope: &WorkspaceScope, id: &str) -> laravel::Result<Option<Participant>> {
    Ok(participants(scope, &[id.to_owned()])
        .await?
        .into_iter()
        .next())
}

/// Resolve explicit IDs. An empty set returns no participants.
pub async fn participants(
    scope: &WorkspaceScope,
    ids: &[String],
) -> laravel::Result<Vec<Participant>> {
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    global_tables::scoped_participants(scope, Some(ids)).await
}

/// List all human members and resident agents in the authorized workspace.
pub async fn list_participants(scope: &WorkspaceScope) -> laravel::Result<Vec<Participant>> {
    global_tables::scoped_participants(scope, None).await
}
