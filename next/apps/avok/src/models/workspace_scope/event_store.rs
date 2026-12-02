//! Fixed PostgreSQL operations behind the workspace scope. Explicit transactions
//! and the counter lock keep domain changes and their stream position atomic.

use laravel::{Result, str::Uuid};
use opencompany_stream::{ActorType, Cursor};

use super::{WorkspaceScope, WorkspaceTransaction};
use crate::domains::events::{AppendedEvent, EventEnvelope};

/// The only notification payload is the new event ID. The listener treats this
/// as a wake signal and reads ordered committed rows back from the writer.
pub(crate) const NOTIFY_CHANNEL: &str = "oc_workspace_event";

/// Join the ambient transaction without permitting an independent commit.
pub(crate) async fn in_caller_transaction<T>(
    callback: impl AsyncFnOnce(&mut WorkspaceTransaction<'_>) -> Result<T>,
) -> Result<T> {
    laravel::db::transaction(async move |tx| {
        if tx.level() < 2 {
            return Err(laravel::Error::msg(
                "Event append requires an active domain transaction.",
            ));
        }
        callback(tx).await
    })
    .await
}

/// Persist under the caller's lock and workspace. The unique constraint is a
/// backstop. Locking before lookup lets concurrent retries see the first commit.
pub(crate) async fn append(
    scope: &WorkspaceScope,
    event: EventEnvelope,
    tx: &mut WorkspaceTransaction<'_>,
) -> Result<AppendedEvent> {
    let workspace = scope.id();
    let namespace = tx
        .query(
            "SELECT namespace FROM public.workspace_event_logs WHERE workspace_id = $1 FOR UPDATE",
        )
        .bind(workspace)
        .scalar::<Uuid>()
        .await?
        .ok_or_else(|| laravel::Error::msg("Workspace event log is unavailable."))?;

    if let Some(key) = &event.idempotency_key
        && let Some(row) = tx
            .query("SELECT id, position FROM public.workspace_events WHERE workspace_id = $1 AND idempotency_key = $2")
            .bind(workspace)
            .bind(key.as_str())
            .select_one()
            .await?
    {
        return Ok(AppendedEvent {
            id: row.try_get("id")?,
            cursor: cursor(namespace, row.try_get("position")?)?,
        });
    }

    let position = tx
        .query("UPDATE public.workspace_event_logs SET position = position + 1 WHERE workspace_id = $1 RETURNING position")
        .bind(workspace)
        .scalar::<i64>()
        .await?
        .ok_or_else(|| laravel::Error::msg("Workspace event log is unavailable."))?;
    let id = Uuid::new_v4();
    let actor_type = match event.actor.kind {
        ActorType::Human => "human",
        ActorType::Agent => "agent",
        ActorType::Connection => "connection",
        ActorType::System => "system",
        ActorType::FormVisitor => "form_visitor",
        ActorType::Host => "host",
    };
    // Persist the envelope without transforming its private payload. Values are
    // sensitive binds and UTC timestamps are written independent of session TZ.
    tx.query(
        "INSERT INTO public.workspace_events (
            id, workspace_id, position, type, source, source_ref, subject, actor_type,
            actor_id, occurred_at, recorded_at, idempotency_key, payload, causality_id,
            parent_event_id, depth, run_id, route, audience, public_payload
         ) VALUES (
            $1, $2, $3, $4, $5, $6, $7, $8, $9,
            coalesce($10::text::timestamptz, statement_timestamp()) AT TIME ZONE 'UTC',
            statement_timestamp() AT TIME ZONE 'UTC', $11, $12::text::json, $13, $14, $15,
            $16, $17::text::jsonb, $18::text::jsonb, $19::text::jsonb
         )",
    )
    .bind(id)
    .bind(workspace)
    .bind(position)
    .bind(event.event_type.as_str())
    .bind(event.source.as_str())
    .bind(event.source_ref.as_ref().map(|value| value.as_str()))
    .bind(event.subject.as_deref())
    .bind(actor_type)
    .bind(event.actor.id.as_ref().map(|value| value.as_str()))
    .bind(event.occurred_at.as_ref().map(|value| value.as_str()))
    .bind(event.idempotency_key.as_deref())
    .bind(event.payload.as_ref().map(serde_json::Value::to_string))
    .bind(event.causality.id())
    .bind(event.causality.parent_event_id())
    .bind(i64::from(event.causality.depth()))
    .bind(event.run_id)
    .bind(
        event
            .route
            .as_ref()
            .map(serde_json::to_string)
            .transpose()
            .map_err(|_| laravel::Error::msg("Invalid event log metadata."))?,
    )
    .bind(
        serde_json::to_string(&event.audience)
            .map_err(|_| laravel::Error::msg("Invalid event log metadata."))?,
    )
    .bind(
        event
            .public_payload
            .as_ref()
            .map(serde_json::Value::to_string),
    )
    .statement()
    .await?;

    // pg_notify is transactional and PostgreSQL emits it only on root commit.
    tx.query("SELECT pg_notify($1, $2)")
        .bind(NOTIFY_CHANNEL)
        .bind(id.to_string())
        .statement()
        .await?;

    Ok(AppendedEvent {
        id,
        cursor: cursor(namespace, position)?,
    })
}

/// Convert a checked persisted position into the wire token.
fn cursor(namespace: Uuid, position: i64) -> Result<Cursor> {
    let position =
        u64::try_from(position).map_err(|_| laravel::Error::msg("Invalid event log metadata."))?;
    Ok(Cursor::new(*namespace.as_bytes(), position))
}
