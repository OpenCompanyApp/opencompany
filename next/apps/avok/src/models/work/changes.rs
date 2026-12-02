//! Scoped change records for the governed run reversion command.

use laravel::{
    model::{Column, model},
    str::Uuid,
    time::Timestamp,
};
use serde_json::Value;

use crate::models::workspace_scope::{
    Direct, ScopedChanges, ScopedModel, WorkspaceOwned, WorkspaceScope,
};

/// Existing before- and after-images. These are private and may contain
/// arbitrary user data; only conflict identities can go on the wire.
#[model(table = "change_records")]
pub(crate) struct RunChange {
    pub id: Uuid,
    pub workspace_id: Uuid,
    run_id: Option<Uuid>,
    pub subject_type: String,
    pub subject_id: String,
    pub operation: String,
    pub before: Option<Value>,
    pub after: Option<Value>,
    pub created_at: Option<Timestamp>,
    reverted_at: Option<Timestamp>,
    reverted_by_id: Option<String>,
}
impl ScopedModel for RunChange {
    type Owner = Direct;
}
impl WorkspaceOwned for RunChange {
    const WORKSPACE: Column<Self, Uuid> = Self::workspace_id;
}

/// Return pending inverses newest first. The reverter holds the workspace lock.
pub(crate) async fn pending(scope: &WorkspaceScope, run: Uuid) -> laravel::Result<Vec<RunChange>> {
    scope
        .query::<RunChange>()
        .filter(RunChange::run_id.eq(run))
        .filter(RunChange::reverted_at.is_null())
        .order_by(RunChange::id.desc())
        .get()
        .await
}

/// Stamp the successful inverse in the same commit as the governed write.
pub(crate) async fn mark_reverted(
    scope: &WorkspaceScope,
    id: Uuid,
    actor: &str,
) -> laravel::Result<()> {
    WorkspaceScope::update::<RunChange>(
        scope,
        id,
        ScopedChanges::default()
            .set(RunChange::reverted_at, Timestamp::now())?
            .set(RunChange::reverted_by_id, actor)?,
    )
    .await?;
    Ok(())
}
