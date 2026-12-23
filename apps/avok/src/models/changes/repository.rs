//! Scoped change history shared by governed edits and the run reverter.

use laravel::{Result, str::Uuid, time::civil::DateTime};
use serde_json::Value;

use super::ChangeRecord;
use crate::models::workspace_scope::{ScopedChanges, WorkspaceScope};

/// Mutation details suitable for both new and PHP-compatible change records.
pub(crate) struct Change<'a> {
    pub run: Uuid,
    pub agent: &'a str,
    pub subject_type: &'static str,
    pub subject_id: String,
    pub operation: &'static str,
    pub before: Option<Value>,
    pub after: Option<Value>,
    pub at: DateTime,
}

pub(crate) async fn record(scope: &WorkspaceScope, change: Change<'_>) -> Result<()> {
    WorkspaceScope::create(
        scope,
        Uuid::now_v7(),
        (),
        ScopedChanges::default()
            .set(ChangeRecord::run_id, Some(change.run))?
            .set(ChangeRecord::agent_id, Some(change.agent.to_owned()))?
            .set(ChangeRecord::subject_type, change.subject_type)?
            .set(ChangeRecord::subject_id, change.subject_id)?
            .set(ChangeRecord::operation, change.operation)?
            .set(ChangeRecord::before, change.before)?
            .set(ChangeRecord::after, change.after)?
            .set(ChangeRecord::created_on, Some(change.at))?,
    )
    .await?;
    Ok(())
}

pub(crate) async fn pending(
    scope: &WorkspaceScope,
    run: Uuid,
    kinds: &[&str],
) -> Result<Vec<ChangeRecord>> {
    scope
        .query::<ChangeRecord>()
        .filter(
            ChangeRecord::run_id.eq(Some(run))
                & ChangeRecord::reverted_at.is_null()
                & ChangeRecord::subject_type.is_in(kinds.iter().copied()),
        )
        .order_by(ChangeRecord::id.desc())
        .get()
        .await
}

/// Count the recorded changes of a run that nobody has undone yet.
pub(crate) async fn pending_count(scope: &WorkspaceScope, run: Uuid) -> Result<u64> {
    scope
        .query::<ChangeRecord>()
        .filter(ChangeRecord::run_id.eq(Some(run)) & ChangeRecord::reverted_at.is_null())
        .count()
        .await
}

pub(crate) async fn lock(scope: &WorkspaceScope, id: Uuid) -> Result<Option<ChangeRecord>> {
    scope.lock(id).await
}

pub(crate) async fn stamp(
    scope: &WorkspaceScope,
    id: Uuid,
    human: &str,
    at: DateTime,
) -> Result<()> {
    WorkspaceScope::update(
        scope,
        id,
        ScopedChanges::default()
            .set(ChangeRecord::reverted_at, Some(at))?
            .set(ChangeRecord::reverted_by_id, Some(human.to_owned()))?,
    )
    .await?;
    Ok(())
}
