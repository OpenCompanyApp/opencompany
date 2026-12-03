//! Scan the runtime usage ledger in bounded batches for workspace reports.

use laravel::{str::Uuid, time::Timestamp};

use crate::models::{runtime::UsageRow, workspace_scope::WorkspaceScope};

/// Iterate a fixed time window without loading provider diagnostics.
pub(crate) async fn batch(
    scope: &WorkspaceScope,
    lower: Option<Timestamp>,
    upper: Timestamp,
    after: Option<Uuid>,
) -> laravel::Result<Vec<UsageRow>> {
    let mut query = scope
        .query::<UsageRow>()
        .filter(UsageRow::occurred_at.le(upper));
    if let Some(lower) = lower {
        query = query.filter(UsageRow::occurred_at.ge(lower));
    }
    if let Some(after) = after {
        query = query.filter(UsageRow::id.gt(after));
    }
    query.order_by(UsageRow::id.asc()).limit(500).get().await
}
