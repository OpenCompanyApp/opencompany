//! An explicit workspace bound to every workspace-owned data operation.

mod query;

use laravel::str::Uuid;

/// Capability used by workspace repositories. Callers obtain the ID from their
/// authorized workspace context. Constructing a scope is not an authorization check.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct WorkspaceScope {
    id: Uuid,
}

impl WorkspaceScope {
    /// Bind operations to the workspace resolved and authorized by the caller.
    pub fn new(authorized_workspace_id: Uuid) -> Self {
        Self {
            id: authorized_workspace_id,
        }
    }

    /// The scoped workspace's stable ID.
    pub fn id(&self) -> Uuid {
        self.id
    }

    /// Check whether this workspace owns the disk, including disabled disks.
    /// No row data or unscoped query handle crosses the repository boundary.
    pub async fn contains_disk(&self, disk_id: &str) -> laravel::Result<bool> {
        query::contains(self, query::WorkspaceTable::Disk, disk_id).await
    }
}
