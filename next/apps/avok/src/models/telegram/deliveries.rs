//! Durable Bot API outbox. Sending is fenced before network I/O; when a worker
//! disappears or a response is ambiguous, operations can inspect the receipt.

use laravel::{
    model::{Column, model},
    str::Uuid,
    time::Timestamp,
};
use serde_json::Value;

use crate::models::workspace_scope::{
    Direct, ScopedChanges, ScopedModel, WorkspaceOwned, WorkspaceScope,
};

/// One independently recoverable provider operation.
#[model(table = "telegram_deliveries")]
pub(crate) struct Delivery {
    pub id: Uuid,
    pub workspace_id: Uuid,
    pub integration_setting_id: String,
    pub avok_key: Option<String>,
    pub chat_id: String,
    pub topic_id: Option<String>,
    pub direct_messages_topic_id: Option<String>,
    pub status: String,
    pub telegram_message_id: Option<String>,
    pub previous_delivery_id: Option<Uuid>,
    pub request_payload: Option<Value>,
    pub available_at: Option<Timestamp>,
    pub attempts: i32,
    pub created_at: Option<Timestamp>,
    pub delivery_history_at: Timestamp,
    pub sent_at: Option<Timestamp>,
}
impl ScopedModel for Delivery {
    type Owner = Direct;
}
impl WorkspaceOwned for Delivery {
    const WORKSPACE: Column<Self, Uuid> = Self::workspace_id;
}

/// Immutable outbound operation prepared in the domain transaction.
pub(crate) struct DeliveryDraft<'a> {
    pub setting: &'a str,
    pub key: &'a str,
    pub chat_id: &'a str,
    pub topic: Option<&'a str>,
    pub direct_topic: Option<&'a str>,
    pub previous: Option<Uuid>,
    pub payload: Value,
}

/// Materialize a logical operation once. Requires the caller's workspace lock.
pub(crate) async fn enqueue(
    scope: &WorkspaceScope,
    draft: DeliveryDraft<'_>,
) -> laravel::Result<Uuid> {
    if let Some(row) = scope
        .query::<Delivery>()
        .filter(
            Delivery::integration_setting_id.eq(draft.setting)
                & Delivery::avok_key.eq(Some(draft.key.to_owned())),
        )
        .first()
        .await?
    {
        return Ok(row.id);
    }
    let id = Uuid::new_v4();
    let now = Timestamp::now();
    WorkspaceScope::create::<Delivery>(
        scope,
        id,
        (),
        ScopedChanges::default()
            .set(Delivery::integration_setting_id, draft.setting)?
            .set(Delivery::avok_key, Some(draft.key.to_owned()))?
            .set(Delivery::chat_id, draft.chat_id)?
            .set(Delivery::topic_id, draft.topic.map(str::to_owned))?
            .set(
                Delivery::direct_messages_topic_id,
                draft.direct_topic.map(str::to_owned),
            )?
            .set(Delivery::previous_delivery_id, draft.previous)?
            .set(Delivery::status, "pending")?
            .set(Delivery::request_payload, Some(draft.payload))?
            .set(Delivery::available_at, Some(now))?
            .set(Delivery::created_at, Some(now))?,
    )
    .await?;
    Ok(id)
}

/// Read a delivery without exposing another workspace's destination or content.
pub(crate) async fn delivery(
    scope: &WorkspaceScope,
    id: Uuid,
) -> laravel::Result<Option<Delivery>> {
    scope.find(id).await
}

/// Return due work or stale sends that need reconciliation.
pub(crate) async fn due_deliveries(
    scope: &WorkspaceScope,
    setting: &str,
) -> laravel::Result<Vec<Delivery>> {
    scope
        .query::<Delivery>()
        .filter(Delivery::integration_setting_id.eq(setting))
        .filter(Delivery::status.eq("pending") | Delivery::status.eq("sending"))
        .filter(Delivery::available_at.le(Some(Timestamp::now())))
        .order_by(Delivery::available_at.asc())
        .order_by(Delivery::id.asc())
        .limit(100)
        .get()
        .await
}

/// Persist the admission fence before issuing a Bot API call.
pub(crate) async fn claim_delivery(
    scope: &WorkspaceScope,
    row: &Delivery,
    lease_until: Timestamp,
) -> laravel::Result<()> {
    WorkspaceScope::update::<Delivery>(
        scope,
        row.id,
        ScopedChanges::default()
            .set(Delivery::status, "sending")?
            .set(Delivery::available_at, Some(lease_until))?
            .set(Delivery::attempts, row.attempts.saturating_add(1))?,
    )
    .await?;
    Ok(())
}

/// Settle a send or schedule a provider-rejected operation for a later attempt.
pub(crate) async fn delivery_state(
    scope: &WorkspaceScope,
    id: Uuid,
    status: &str,
    due: Option<Timestamp>,
    message_id: Option<String>,
) -> laravel::Result<()> {
    WorkspaceScope::update::<Delivery>(
        scope,
        id,
        ScopedChanges::default()
            .set(Delivery::status, status)?
            .set(Delivery::available_at, due)?
            .set(Delivery::telegram_message_id, message_id)?
            .set(Delivery::sent_at, (status == "sent").then(Timestamp::now))?,
    )
    .await?;
    Ok(())
}

/// Only successful sends in this exact lane count as replies to the bot.
pub(crate) async fn has_reply_delivery(
    scope: &WorkspaceScope,
    lane: &super::Conversation,
    id: &str,
) -> laravel::Result<bool> {
    scope
        .query::<Delivery>()
        .filter(Delivery::integration_setting_id.eq(&lane.integration_setting_id))
        .filter(
            Delivery::chat_id.eq(&lane.chat_id)
                & Delivery::topic_id.eq(lane.topic_id.clone())
                & Delivery::direct_messages_topic_id.eq(lane.direct_messages_topic_id.clone()),
        )
        .filter(Delivery::status.eq("sent") & Delivery::telegram_message_id.eq(Some(id.to_owned())))
        .exists()
        .await
}

/// Paginate by creation time and ID. Filter out undated rows as PHP does and
/// order by the generated non-null projection so Laravel can build the cursor.
pub(crate) async fn deliveries(
    scope: &WorkspaceScope,
    setting: &str,
    limit: u64,
    cursor: Option<&str>,
) -> laravel::Result<laravel::pagination::CursorPaginator<Delivery>> {
    scope
        .query::<Delivery>()
        .filter(Delivery::integration_setting_id.eq(setting) & Delivery::created_at.is_not_null())
        .order_by(Delivery::delivery_history_at.desc())
        .order_by(Delivery::id.desc())
        .cursor_paginate(limit)
        .cursor(cursor)
        .await
}

/// Count current failures without exposing payloads to diagnostics.
pub(crate) async fn failed_deliveries(
    scope: &WorkspaceScope,
    setting: &str,
    from: Timestamp,
) -> laravel::Result<u64> {
    scope
        .query::<Delivery>()
        .filter(Delivery::integration_setting_id.eq(setting) & Delivery::created_at.ge(Some(from)))
        .filter(
            Delivery::status.eq("failed")
                | Delivery::status.eq("uncertain")
                | Delivery::status.eq("blocked"),
        )
        .count()
        .await
}

/// Check the logical outbox key before creating new button tokens.
pub(crate) async fn has_delivery(
    scope: &WorkspaceScope,
    setting: &str,
    key: &str,
) -> laravel::Result<bool> {
    scope
        .query::<Delivery>()
        .filter(
            Delivery::integration_setting_id.eq(setting)
                & Delivery::avok_key.eq(Some(key.to_owned())),
        )
        .exists()
        .await
}
