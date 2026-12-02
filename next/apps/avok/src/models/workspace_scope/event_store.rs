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
// The scan reads only the fields that can appear in the client projection.
// Legacy rows participate in pagination but have no trusted audience.
use crate::domains::events::{EventAudience, EventRoute};
use laravel::db::AnyRow;
use opencompany_stream::{Actor, EventEnvelope as Projection};

/// Workspace history and earliest safe resume position.
#[derive(Clone, Copy, Debug)]
pub(crate) struct LogState {
    pub(crate) high: Cursor,
    pub(crate) floor: u64,
}

/// A committed candidate to be routed and authorized before projection.
#[derive(Clone, Debug)]
pub(crate) struct StoredEvent {
    pub(crate) event: Projection,
    pub(crate) route: Option<EventRoute>,
    pub(crate) audience: EventAudience,
}

/// An inspected position. Historical or unprojectable rows still count.
pub(crate) struct ScannedRow {
    pub(crate) position: u64,
    pub(crate) event: Option<StoredEvent>,
}

/// Bounded scan and the state from the very same database snapshot.
pub(crate) struct Scan {
    pub(crate) state: LogState,
    pub(crate) rows: Vec<ScannedRow>,
    pub(crate) complete: bool,
}

const RAW_PAGE: usize = 64;

/// Read the committed fence before a lane enters its catch-up scan.
pub(crate) async fn state(scope: &WorkspaceScope) -> Result<LogState> {
    let row = laravel::db::default_connection()?
        .query("SELECT namespace, position AS high, retention_floor FROM public.workspace_event_logs WHERE workspace_id = $1")
        .bind(scope.id())
        .use_write_connection()
        .select_one()
        .await?
        .ok_or_else(missing_log)?;
    decode_state(&row)
}

/// Check lineage without exposing which other workspace owns a namespace.
pub(crate) async fn retired(scope: &WorkspaceScope, namespace: [u8; 16]) -> Result<bool> {
    Ok(laravel::db::default_connection()?
        .query("SELECT EXISTS (SELECT 1 FROM public.workspace_event_retired_namespaces WHERE workspace_id = $1 AND namespace = $2)")
        .bind(scope.id())
        .bind(Uuid::from_bytes(namespace))
        .scalar::<bool>()
        .await?
        .unwrap_or(false))
}

/// Scan committed positions, wrapping a missing range and metadata in one MVCC snapshot.
/// Stop at a caller fence or the visible end, with one lookahead for sparse pages.
pub(crate) async fn scan(scope: &WorkspaceScope, after: Cursor, through: u64) -> Result<Scan> {
    let from = i64::try_from(after.position()).unwrap_or(i64::MAX);
    let to = i64::try_from(through).unwrap_or(i64::MAX);
    let rows = laravel::db::default_connection()?
        .query(
            "SELECT log.namespace, log.position AS high, log.retention_floor,
                    event.position, event.id, event.type, event.source, event.subject,
                    event.actor_type, event.actor_id,
                    to_char(event.occurred_at, 'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"') AS occurred,
                    to_char(event.recorded_at, 'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"') AS recorded,
                    event.causality_id, event.depth, event.run_id,
                    event.audience::text AS audience, event.route::text AS route,
                    CASE WHEN octet_length(event.public_payload::text) <= 56320
                         THEN event.public_payload::text END AS public_payload
             FROM public.workspace_event_logs log
             LEFT JOIN LATERAL (
                 SELECT * FROM public.workspace_events
                 WHERE workspace_id = log.workspace_id AND log.namespace = $2
                   AND $3 >= log.retention_floor AND position > $3 AND position <= $4
                 ORDER BY position
                 LIMIT $5
             ) event ON true
             WHERE log.workspace_id = $1
             ORDER BY event.position",
        )
        .bind(scope.id())
        .bind(Uuid::from_bytes(after.namespace()))
        .bind(from)
        .bind(to)
        .bind((RAW_PAGE + 1) as i64)
        .use_write_connection()
        .select()
        .await?;
    let state = decode_state(rows.first().ok_or_else(missing_log)?)?;
    let complete = rows.len() <= RAW_PAGE;
    let rows = rows
        .into_iter()
        .take(RAW_PAGE)
        .filter_map(|row| match row.try_get::<Option<i64>>("position") {
            Ok(Some(position)) => Some(decode_event(scope, &row, position)),
            Ok(None) => None,
            Err(error) => Some(Err(error)),
        })
        .collect::<Result<Vec<_>>>()?;
    Ok(Scan {
        state,
        rows,
        complete,
    })
}

/// Reject corrupt persisted metadata without logging row values.
fn bad_metadata() -> laravel::Error {
    laravel::Error::msg("Invalid event log metadata.")
}

/// Missing logs are unavailable even when a workspace used to exist.
fn missing_log() -> laravel::Error {
    laravel::Error::msg("Workspace event log is unavailable.")
}

/// Typed current generation and floor.
fn decode_state(row: &AnyRow) -> Result<LogState> {
    Ok(LogState {
        high: cursor(row.try_get("namespace")?, row.try_get("high")?)?,
        floor: u64::try_from(row.try_get::<i64>("retention_floor")?).map_err(|_| bad_metadata())?,
    })
}

/// Decode the audience and bounded projection candidates. Historical rows
/// came from PHP and have no trusted access scope, so their body stays private.
fn decode_event(scope: &WorkspaceScope, row: &AnyRow, position: i64) -> Result<ScannedRow> {
    let position = u64::try_from(position).map_err(|_| bad_metadata())?;
    let Some(audience) = decode_json::<EventAudience>(row, "audience")? else {
        return Ok(ScannedRow {
            position,
            event: None,
        });
    };
    if audience == EventAudience::Internal {
        return Ok(ScannedRow {
            position,
            event: None,
        });
    }
    let actor_type = match row.try_get::<String>("actor_type")?.as_str() {
        "human" => ActorType::Human,
        "agent" => ActorType::Agent,
        "connection" => ActorType::Connection,
        "system" => ActorType::System,
        "form_visitor" => ActorType::FormVisitor,
        "host" => ActorType::Host,
        _ => return Err(bad_metadata()),
    };
    let event = Projection {
        id: row
            .try_get::<Uuid>("id")?
            .to_string()
            .parse()
            .map_err(|_| bad_metadata())?,
        workspace_id: scope.id().to_string().parse().map_err(|_| bad_metadata())?,
        event_type: row
            .try_get::<String>("type")?
            .try_into()
            .map_err(|_| bad_metadata())?,
        source: row
            .try_get::<String>("source")?
            .try_into()
            .map_err(|_| bad_metadata())?,
        source_ref: None,
        subject: row.try_get::<Option<String>>("subject")?.filter(|subject| {
            // The producer can use a canonical resource reference for an
            // invalidation. External URLs and untrusted VFS references stay private.
            let prefix = format!("/api/v1/workspaces/{}/", scope.id());
            subject.strip_prefix(&prefix).is_some_and(|path| {
                !path.is_empty()
                    && path.split('/').all(|segment| {
                        !segment.is_empty() && segment.parse::<opencompany_stream::Id>().is_ok()
                    })
            })
        }),
        actor: Actor {
            kind: actor_type,
            id: if matches!(actor_type, ActorType::Human | ActorType::Agent) {
                row.try_get::<Option<String>>("actor_id")?
                    .and_then(|id| id.try_into().ok())
            } else {
                None
            },
        },
        occurred_at: row
            .try_get::<String>("occurred")?
            .try_into()
            .map_err(|_| bad_metadata())?,
        recorded_at: row
            .try_get::<String>("recorded")?
            .try_into()
            .map_err(|_| bad_metadata())?,
        idempotency_key: None,
        payload: decode_json(row, "public_payload")?,
        causality_id: row
            .try_get::<Uuid>("causality_id")?
            .to_string()
            .parse()
            .map_err(|_| bad_metadata())?,
        parent_event_id: None,
        depth: u32::try_from(row.try_get::<i64>("depth")?).map_err(|_| bad_metadata())?,
        run_id: row
            .try_get::<Option<Uuid>>("run_id")?
            .map(|id| id.to_string().parse())
            .transpose()
            .map_err(|_| bad_metadata())?,
    };
    Ok(ScannedRow {
        position,
        event: Some(StoredEvent {
            event,
            route: decode_json(row, "route")?,
            audience,
        }),
    })
}

/// Decode only a fixed known projection column. The DB error carries no fields.
fn decode_json<T: serde::de::DeserializeOwned>(row: &AnyRow, column: &str) -> Result<Option<T>> {
    row.try_get::<Option<String>>(column)?
        .map(|value| serde_json::from_str(&value).map_err(|_| bad_metadata()))
        .transpose()
}
// Reconnection and periodic wakeups never advance a log cursor. Only a
// successful committed-position scan can do so.
pub(crate) async fn listen(database: String, wake: tokio::sync::watch::Sender<()>) {
    use laravel::db::sqlx::postgres::PgListener;
    use tokio::time::{Duration, sleep};

    loop {
        if let Ok(mut listener) = PgListener::connect(&database).await
            && listener.listen(NOTIFY_CHANNEL).await.is_ok()
        {
            wake.send_replace(());
            // try_recv also yields after replacing a lost connection, even
            // when no new notification arrived during the reconnect.
            while listener.try_recv().await.is_ok() {
                wake.send_replace(());
            }
        }
        sleep(Duration::from_secs(5)).await;
    }
}
// Retention and rebuild are explicit catalog operations. They share the append
// lock so readers can see either side of the change, never a partial history.
pub(crate) async fn prune_through(
    scope: &WorkspaceScope,
    through: Cursor,
    tx: &mut WorkspaceTransaction<'_>,
) -> Result<bool> {
    let owner = scope.id();
    let Ok(position) = i64::try_from(through.position()) else {
        return Ok(false);
    };
    let floor = tx
        .query(
            "UPDATE public.workspace_event_logs
         SET retention_floor = greatest(retention_floor, $3)
         WHERE workspace_id = $1 AND namespace = $2 AND position >= $3
         RETURNING retention_floor",
        )
        .bind(owner)
        .bind(Uuid::from_bytes(through.namespace()))
        .bind(position)
        .scalar::<i64>()
        .await?;
    let Some(floor) = floor else {
        return Ok(false);
    };
    tx.query("DELETE FROM public.workspace_events WHERE workspace_id = $1 AND position <= $2")
        .bind(owner)
        .bind(floor)
        .statement()
        .await?;
    Ok(true)
}

/// Register a retired generation and rotate atomically when the retained
/// history is rebuilt or restored. Existing entries keep their positions.
pub(crate) async fn rotate_generation(
    scope: &WorkspaceScope,
    tx: &mut WorkspaceTransaction<'_>,
) -> Result<Cursor> {
    let id = scope.id();
    let old = tx
        .query(
            "SELECT namespace FROM public.workspace_event_logs WHERE workspace_id = $1 FOR UPDATE",
        )
        .bind(id)
        .scalar::<Uuid>()
        .await?
        .ok_or_else(missing_log)?;
    tx.query(
        "INSERT INTO public.workspace_event_retired_namespaces (workspace_id, namespace) VALUES ($1, $2)"
    ).bind(id).bind(old).statement().await?;
    let namespace = Uuid::new_v4();
    let position = tx.query(
        "UPDATE public.workspace_event_logs SET namespace = $2 WHERE workspace_id = $1 RETURNING position"
    ).bind(id).bind(namespace).scalar::<i64>().await?.ok_or_else(missing_log)?;
    cursor(namespace, position)
}
