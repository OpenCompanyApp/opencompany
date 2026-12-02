//! Private persistence boundary. The owner condition is installed before any
//! caller-specific selection, and the query builder stays in this module.

use laravel::db::{col, table};

use super::WorkspaceScope;

/// Tables whose `workspace_id` column directly owns each row. Relationship
/// ownership goes through a separate scoped operation that joins to its parent.
pub(super) enum WorkspaceTable {
    Disk,
}

/// Resolve a record in its owning workspace. An identical record ID in another
/// workspace yields false, and no raw connection or query handle is returned.
pub(super) async fn contains(
    scope: &WorkspaceScope,
    source: WorkspaceTable,
    record_id: &str,
) -> laravel::Result<bool> {
    let source = match source {
        WorkspaceTable::Disk => "public.workspace_disks",
    };
    table(source)
        .filter(col("workspace_id").eq(scope.id()))
        .filter(col("id").eq(record_id))
        .exists()
        .await
}
