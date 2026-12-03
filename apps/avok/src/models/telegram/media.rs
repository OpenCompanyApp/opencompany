//! Receipt-backed Telegram file capture leases. Jobs carry only the scoped
//! message-alias ID, and no Bot API file references leave this repository path.

use super::conversations::Mapping;
use crate::models::{
    files::WorkspaceFile,
    workspace_scope::{ScopedChanges, WorkspaceScope},
};
use laravel::{
    str::Uuid,
    time::{Span, Timestamp},
};

/// List due work for one bot, including a capture worker that lost its lease.
pub(crate) async fn due_media(scope: &WorkspaceScope, setting: &str) -> laravel::Result<Vec<Uuid>> {
    Ok(scope
        .query::<Mapping>()
        .filter(Mapping::integration_setting_id.eq(setting))
        .filter(
            Mapping::media_state.eq(Some("pending".to_owned()))
                | Mapping::media_state.eq(Some("capturing".to_owned())),
        )
        .filter(Mapping::media_due_at.le(Some(Timestamp::now())))
        .order_by(Mapping::media_due_at.asc())
        .limit(50)
        .get()
        .await?
        .into_iter()
        .map(|row| row.id)
        .collect())
}

/// Claim a bounded attempt under the workspace lock before network download.
pub(crate) async fn claim_media(
    scope: &WorkspaceScope,
    id: Uuid,
) -> laravel::Result<Option<Mapping>> {
    let Some(row) = scope.find::<Mapping>(id).await?.filter(|row| {
        row.avok_media.is_some()
            && matches!(row.media_state.as_deref(), Some("pending" | "capturing"))
            && row
                .media_due_at
                .is_some_and(|deadline| deadline <= Timestamp::now())
    }) else {
        return Ok(None);
    };
    if row.media_attempts >= 3 {
        media_state(scope, row.id, "failed", None).await?;
        return Ok(None);
    }
    let due = Timestamp::now() + Span::new().minutes(5);
    WorkspaceScope::update::<Mapping>(
        scope,
        id,
        ScopedChanges::default()
            .set(Mapping::media_state, Some("capturing".to_owned()))?
            .set(Mapping::media_due_at, Some(due))?
            .set(
                Mapping::media_attempts,
                row.media_attempts.saturating_add(1),
            )?,
    )
    .await?;
    scope.find(id).await
}

/// Return whether this worker's attempt still owns the capture.
pub(crate) async fn owns_media(
    scope: &WorkspaceScope,
    id: Uuid,
    attempt: i32,
) -> laravel::Result<bool> {
    Ok(scope.find::<Mapping>(id).await?.is_some_and(|row| {
        row.media_state.as_deref() == Some("capturing")
            && row.media_attempts == attempt
            && row.media_due_at.is_some_and(|due| due > Timestamp::now())
    }))
}

/// Update the durable state after a queue attempt completes or is deferred.
pub(crate) async fn media_state(
    scope: &WorkspaceScope,
    id: Uuid,
    state: &str,
    due: Option<Timestamp>,
) -> laravel::Result<()> {
    WorkspaceScope::update::<Mapping>(
        scope,
        id,
        ScopedChanges::default()
            .set(Mapping::media_state, Some(state.to_owned()))?
            .set(Mapping::media_due_at, due)?,
    )
    .await?;
    Ok(())
}

/// Project enrichment on the new chat-only File. Existing user-supplied
/// metadata is not touched because the File was created in this transaction.
pub(crate) async fn enrich_file(
    scope: &WorkspaceScope,
    id: &str,
    metadata: serde_json::Value,
) -> laravel::Result<()> {
    WorkspaceScope::update::<WorkspaceFile>(
        scope,
        id.to_owned(),
        ScopedChanges::default().set(WorkspaceFile::metadata, Some(metadata))?,
    )
    .await?;
    Ok(())
}
