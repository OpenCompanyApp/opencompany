//! Durable webhook inbox. The workspace lock arbitrates receipt deduplication
//! and claiming a complete text batch before any Messenger write.

use laravel::{
    model::{Column, model},
    str::Uuid,
    time::Timestamp,
};
use opencompany_channels::Event;
use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::models::workspace_scope::{
    Direct, ScopedChanges, ScopedModel, WorkspaceOwned, WorkspaceScope,
};

/// A verified Telegram update and its replayable routing snapshot.
#[model(table = "telegram_update_receipts")]
pub(crate) struct Receipt {
    pub id: Uuid,
    pub workspace_id: Uuid,
    pub integration_setting_id: String,
    pub update_id: String,
    pub update_type: String,
    pub payload_hash: String,
    pub payload: Value,
    pub status: String,
    pub avok_event: Option<Value>,
    pub batch_key: Option<String>,
    pub available_at: Option<Timestamp>,
    pub received_at: Timestamp,
    pub processed_at: Option<Timestamp>,
    pub duplicate_count: i32,
    pub retry_count: i32,
}
impl ScopedModel for Receipt {
    type Owner = Direct;
}
impl WorkspaceOwned for Receipt {
    const WORKSPACE: Column<Self, Uuid> = Self::workspace_id;
}

/// Store the first verified event for this provider key. Redelivery of an old
/// PHP receipt is also a duplicate and never posts it again.
pub(crate) async fn accept(
    scope: &WorkspaceScope,
    setting: &str,
    event: Event,
    batch_key: Option<String>,
    due: Timestamp,
) -> laravel::Result<Option<Uuid>> {
    let now = Timestamp::now();
    if let Some(row) = scope
        .query::<Receipt>()
        .filter(
            Receipt::integration_setting_id.eq(setting)
                & Receipt::update_id.eq(&event.idempotency_key),
        )
        .first()
        .await?
    {
        WorkspaceScope::update::<Receipt>(
            scope,
            row.id,
            ScopedChanges::default().set(
                Receipt::duplicate_count,
                row.duplicate_count.saturating_add(1),
            )?,
        )
        .await?;
        return Ok(None);
    }
    let id = Uuid::now_v7();
    let digest = hex::encode(Sha256::digest(serde_json::to_vec(&event.payload)?));
    WorkspaceScope::create::<Receipt>(
        scope,
        id,
        (),
        ScopedChanges::default()
            .set(Receipt::integration_setting_id, setting)?
            .set(Receipt::update_id, &event.idempotency_key)?
            .set(Receipt::update_type, &event.provider_kind)?
            .set(Receipt::payload_hash, digest)?
            .set(Receipt::payload, event.payload.clone())?
            .set(Receipt::status, "received")?
            .set(Receipt::avok_event, Some(serde_json::to_value(event)?))?
            .set(Receipt::batch_key, batch_key)?
            .set(Receipt::available_at, Some(due))?
            .set(Receipt::received_at, now)?,
    )
    .await?;
    Ok(Some(id))
}

/// Resolve one receipt without exposing another tenant's webhook payload.
pub(crate) async fn receipt(scope: &WorkspaceScope, id: Uuid) -> laravel::Result<Option<Receipt>> {
    scope.find(id).await
}

/// Return only pending work introduced by this application.
pub(crate) async fn due_receipts(
    scope: &WorkspaceScope,
    setting: &str,
) -> laravel::Result<Vec<Receipt>> {
    scope
        .query::<Receipt>()
        .filter(Receipt::integration_setting_id.eq(setting) & Receipt::status.eq("received"))
        .filter(Receipt::available_at.le(Some(Timestamp::now())))
        .order_by(Receipt::received_at.asc())
        .order_by(Receipt::id.asc())
        .limit(50)
        .get()
        .await
}

/// Read a bounded set that arrived by the first receipt's deadline. Later
/// arrivals keep their own deadline, so chat activity cannot postpone a turn.
pub(crate) async fn batch_for(
    scope: &WorkspaceScope,
    first: Receipt,
) -> laravel::Result<Vec<Receipt>> {
    let Some(key) = &first.batch_key else {
        return Ok(vec![first]);
    };
    let head = scope
        .query::<Receipt>()
        .filter(Receipt::integration_setting_id.eq(&first.integration_setting_id))
        .filter(Receipt::status.eq("received") & Receipt::batch_key.eq(Some(key.clone())))
        .order_by(Receipt::available_at.asc())
        .order_by(Receipt::id.asc())
        .first()
        .await?;
    let Some(deadline) = head.and_then(|head| head.available_at) else {
        return Ok(vec![first]);
    };
    scope
        .query::<Receipt>()
        .filter(Receipt::integration_setting_id.eq(&first.integration_setting_id))
        .filter(Receipt::status.eq("received") & Receipt::batch_key.eq(Some(key.clone())))
        .filter(Receipt::received_at.le(deadline))
        .order_by(Receipt::received_at.asc())
        .order_by(Receipt::id.asc())
        .limit(20)
        .get()
        .await
}

/// Move a receipt to its terminal state with the rest of the routing writes.
pub(crate) async fn set_receipt_state(
    scope: &WorkspaceScope,
    id: Uuid,
    status: &str,
) -> laravel::Result<()> {
    WorkspaceScope::update::<Receipt>(
        scope,
        id,
        ScopedChanges::default()
            .set(Receipt::status, status)?
            .set(Receipt::processed_at, Some(Timestamp::now()))?,
    )
    .await?;
    Ok(())
}

/// Paginate scoped diagnostic entries by receipt time and ID.
pub(crate) async fn receipts(
    scope: &WorkspaceScope,
    setting: &str,
    limit: u64,
    cursor: Option<&str>,
) -> laravel::Result<laravel::pagination::CursorPaginator<Receipt>> {
    scope
        .query::<Receipt>()
        .filter(Receipt::integration_setting_id.eq(setting))
        .order_by(Receipt::received_at.desc())
        .order_by(Receipt::id.desc())
        .cursor_paginate(limit)
        .cursor(cursor)
        .await
}

/// Count the receipts that ended in a failed state in a time window.
pub(crate) async fn failed_receipts(
    scope: &WorkspaceScope,
    setting: &str,
    from: Timestamp,
) -> laravel::Result<u64> {
    scope
        .query::<Receipt>()
        .filter(Receipt::integration_setting_id.eq(setting) & Receipt::received_at.ge(from))
        .filter(Receipt::status.eq("failed"))
        .count()
        .await
}

/// Requeue a verified snapshot for explicit operator replay. Current routing
/// and access are evaluated again, and the message alias prevents reposts.
pub(crate) async fn replay(scope: &WorkspaceScope, row: &Receipt) -> laravel::Result<()> {
    WorkspaceScope::update::<Receipt>(
        scope,
        row.id,
        ScopedChanges::default()
            .set(Receipt::status, "received")?
            .set(Receipt::batch_key, None::<String>)?
            .set(Receipt::available_at, Some(Timestamp::now()))?
            .set(Receipt::retry_count, row.retry_count.saturating_add(1))?,
    )
    .await?;
    Ok(())
}

/// Back off transient application errors without keeping Telegram's HTTP
/// request open. A corrupt/unprocessable snapshot eventually becomes visible
/// in operations and leaves the automatic queue.
pub(crate) async fn retry_failure(
    scope: &WorkspaceScope,
    row: &Receipt,
) -> laravel::Result<Option<i64>> {
    let count = row.retry_count.saturating_add(1);
    let delay = (count < 5).then(|| i64::from(count.max(1)) * 15);
    let now = Timestamp::now();
    let due = delay
        .map(|delay| now.checked_add(laravel::time::Span::new().seconds(delay)))
        .transpose()?;
    WorkspaceScope::update::<Receipt>(
        scope,
        row.id,
        ScopedChanges::default()
            .set(Receipt::retry_count, count)?
            .set(Receipt::batch_key, None::<String>)?
            .set(Receipt::available_at, due)?
            .set(
                Receipt::status,
                if delay.is_some() {
                    "received"
                } else {
                    "failed"
                },
            )?
            .set(Receipt::processed_at, delay.is_none().then_some(now))?,
    )
    .await?;
    Ok(delay)
}
