//! Workspace calendar records, recurrence reads, RSVP and private feed transport.

use crate::{
    domains::calendar::{self as service, EventDetails, EventDraft},
    http::{
        api_v1::{CursorPage, CursorQuery},
        auth::{AuthorizedWorkspace, Principal},
    },
    models::{
        calendar::{self as rows, CalendarAttendee, CalendarEvent, CalendarFeed},
        workspace_scope::WorkspaceScope,
        workspaces,
    },
};
use laravel::{
    http::{HeaderMap, Json, NoContent, StatusCode, UploadedFile, header},
    routing::Params,
    time::{
        civil::DateTime,
        tz::{Offset, TimeZone},
    },
    validation::Valid,
};
use serde::Deserialize;
use serde_json::{Map, Value, json};
use std::{cmp::Reverse, collections::BTreeMap};

use super::{digest, invalid, pagination, person, read_query, replay, uuid};

type Path = Params<BTreeMap<String, String>>;
type Body = Json<Map<String, Value>>;
type PrivateJson = ([(header::HeaderName, &'static str); 1], Json<Value>);

fn path_id(path: &Path, key: &str) -> laravel::Result<laravel::str::Uuid> {
    uuid(path.0.get(key).ok_or_else(|| laravel::abort(404))?)
}

fn private(body: Value) -> PrivateJson {
    ([(header::CACHE_CONTROL, "no-store")], Json(body))
}

#[derive(Deserialize)]
pub(crate) struct EventQuery {
    cursor: Option<String>,
    limit: Option<u32>,
    starts_at: Option<String>,
    ends_at: Option<String>,
    participant_id: Option<String>,
}

/// Wire projection for an RSVP includes only public workspace identity.
async fn attendee_resource(
    scope: &WorkspaceScope,
    row: &CalendarAttendee,
) -> laravel::Result<Value> {
    let participant = workspaces::participant(scope, &row.user_id)
        .await?
        .map(person);
    Ok(json!({"id": row.id, "user_id": row.user_id, "status": row.status, "user": participant}))
}

fn timestamp(value: DateTime) -> laravel::Result<String> {
    Ok(Offset::UTC.to_timestamp(value)?.to_string())
}

async fn event_resource(
    scope: &WorkspaceScope,
    event: &EventDetails,
    occurrence: Option<&calendar::Occurrence<'_>>,
) -> laravel::Result<Value> {
    let row = &event.row;
    let creator = match &row.created_by {
        Some(id) => workspaces::participant(scope, id).await?.map(person),
        None => None,
    };
    let mut attendees = Vec::new();
    for attendee in &event.attendees {
        attendees.push(attendee_resource(scope, attendee).await?);
    }
    let start = occurrence.map_or(row.start_at, |item| item.start_at);
    let end = occurrence.map_or(row.end_at, |item| item.end_at);
    let is_occurrence = occurrence.is_some_and(|item| item.is_recurrence_instance);
    Ok(json!({
        "id": row.id, "title": row.title, "description": row.description,
        "start_at": timestamp(start)?, "end_at": end.map(timestamp).transpose()?,
        "all_day": row.all_day, "location": row.location, "color": row.color,
        "recurrence_rule": row.recurrence_rule,
        "recurrence_end": row.recurrence_end.map(timestamp).transpose()?,
        "is_occurrence": is_occurrence, "creator_id": row.created_by, "creator": creator,
        "attendees": attendees,
        "created_at": row.created_at.filter(|_| !is_occurrence).map(|time| time.to_string()),
        "updated_at": row.updated_at.filter(|_| !is_occurrence).map(|time| time.to_string()),
    }))
}

async fn event_response(scope: &WorkspaceScope, row: CalendarEvent) -> laravel::Result<Value> {
    let attendees = rows::attendees(scope, row.id).await?;
    event_resource(scope, &EventDetails { row, attendees }, None).await
}

/// List series by ID or project individual occurrences inside the supplied window.
pub(crate) async fn list_events(
    workspace: AuthorizedWorkspace,
    query: Result<axum::extract::Query<EventQuery>, axum::extract::rejection::QueryRejection>,
) -> laravel::Result<Json<CursorPage<Value>>> {
    let query = read_query(query)?;
    let scope = workspace.scope();
    let window = service::window(query.starts_at.as_deref(), query.ends_at.as_deref())?;
    if let Some(id) = &query.participant_id {
        service::require_participant(scope, id).await?;
    }
    let page_query = CursorQuery {
        cursor: query.cursor,
        limit: query.limit,
    };
    let events = service::details(scope, window, query.participant_id.as_deref()).await?;
    let mut data = Vec::new();
    let meta = if window.start.is_none() {
        let page = pagination::page(events, &page_query, |event| event.row.id, |_| true)?;
        for event in page.data {
            data.push(event_resource(scope, &event, None).await?);
        }
        page.meta
    } else {
        let cores: Vec<_> = events.iter().map(EventDetails::core).collect();
        let by_id: BTreeMap<_, _> = cores
            .iter()
            .zip(&events)
            .map(|(core, row)| (core.id.as_str(), row))
            .collect();
        let listing = calendar::list(&cores, window, &TimeZone::UTC)?;
        let page = pagination::page(
            listing.occurrences,
            &page_query,
            |item| (item.start_at, item.event.id.clone()),
            |(start, id)| start.year() > 0 && uuid(id).is_ok(),
        )?;
        for occurrence in page.data {
            let event = by_id
                .get(occurrence.event.id.as_str())
                .ok_or_else(|| laravel::Error::msg("Occurrence series was not loaded."))?;
            data.push(event_resource(scope, event, Some(&occurrence)).await?);
        }
        page.meta
    };
    Ok(Json(CursorPage { data, meta }))
}

/// Return one stored series record.
pub(crate) async fn get_event(
    workspace: AuthorizedWorkspace,
    path: Path,
) -> laravel::Result<Json<Value>> {
    let scope = workspace.scope();
    Ok(Json(
        event_response(
            scope,
            service::event(scope, path_id(&path, "event")?).await?,
        )
        .await?,
    ))
}

/// Create once per caller-supplied request key, including attendee synchronization.
pub(crate) async fn create_event(
    workspace: AuthorizedWorkspace,
    actor: Principal,
    headers: HeaderMap,
    axum::extract::OriginalUri(path): axum::extract::OriginalUri,
    Json(input): Body,
) -> laravel::Result<(StatusCode, Json<Value>)> {
    let scope = workspace.scope();
    let draft = EventDraft::parse(scope, &input, true).await?;
    let result = replay(
        &headers,
        &path,
        &workspace,
        &actor,
        StatusCode::CREATED,
        &input,
        async { event_response(scope, draft.save(scope, None, actor.id()).await?).await },
    )
    .await?;
    Ok((StatusCode::CREATED, Json(result)))
}

/// Patch a stored series or event, preserving omitted fields.
pub(crate) async fn update_event(
    workspace: AuthorizedWorkspace,
    actor: Principal,
    path: Path,
    Json(input): Body,
) -> laravel::Result<Json<Value>> {
    let scope = workspace.scope();
    let id = path_id(&path, "event")?;
    service::event(scope, id).await?;
    let draft = EventDraft::parse(scope, &input, false).await?;
    Ok(Json(
        event_response(scope, draft.save(scope, Some(id), actor.id()).await?).await?,
    ))
}

/// Delete a stored event. The foreign key also removes its RSVPs.
pub(crate) async fn delete_event(
    workspace: AuthorizedWorkspace,
    path: Path,
) -> laravel::Result<NoContent> {
    rows::remove::<CalendarEvent>(workspace.scope(), path_id(&path, "event")?).await?;
    Ok(NoContent)
}

/// List the RSVPs belonging to the named event.
pub(crate) async fn list_attendees(
    workspace: AuthorizedWorkspace,
    path: Path,
    query: Result<axum::extract::Query<CursorQuery>, axum::extract::rejection::QueryRejection>,
) -> laravel::Result<Json<CursorPage<Value>>> {
    let query = read_query(query)?;
    let scope = workspace.scope();
    let event = service::event(scope, path_id(&path, "event")?).await?;
    let page = pagination::page(
        rows::attendees(scope, event.id).await?,
        &query,
        |row| row.id,
        |_| true,
    )?;
    let mut data = Vec::new();
    for row in page.data {
        data.push(attendee_resource(scope, &row).await?);
    }
    Ok(Json(CursorPage {
        data,
        meta: page.meta,
    }))
}

/// Add a participant or return the existing RSVP when already invited.
pub(crate) async fn add_attendee(
    workspace: AuthorizedWorkspace,
    path: Path,
    Json(input): Body,
) -> laravel::Result<(StatusCode, Json<Value>)> {
    let scope = workspace.scope();
    let event = service::event(scope, path_id(&path, "event")?).await?;
    let user = service::required_string(&input, "user_id", 255)?;
    let (row, created) = service::invite(scope, event.id, user).await?;
    Ok((
        if created {
            StatusCode::CREATED
        } else {
            StatusCode::OK
        },
        Json(attendee_resource(scope, &row).await?),
    ))
}

async fn resolve_attendee(
    scope: &WorkspaceScope,
    path: &Path,
) -> laravel::Result<CalendarAttendee> {
    service::attendee(scope, path_id(path, "event")?, path_id(path, "attendee")?).await
}

/// Show an RSVP through the route's named event.
pub(crate) async fn get_attendee(
    workspace: AuthorizedWorkspace,
    path: Path,
) -> laravel::Result<Json<Value>> {
    let scope = workspace.scope();
    Ok(Json(
        attendee_resource(scope, &resolve_attendee(scope, &path).await?).await?,
    ))
}

/// Update only the selected RSVP's state.
pub(crate) async fn update_attendee(
    workspace: AuthorizedWorkspace,
    path: Path,
    Json(input): Body,
) -> laravel::Result<Json<Value>> {
    let scope = workspace.scope();
    let attendee = resolve_attendee(scope, &path).await?;
    let status = service::required_string(&input, "status", 20)?;
    if !matches!(status, "pending" | "accepted" | "declined" | "tentative") {
        return Err(invalid("status", "The selected RSVP status is invalid."));
    }
    Ok(Json(
        attendee_resource(scope, &rows::respond(scope, attendee.id, status).await?).await?,
    ))
}

/// Remove only an RSVP belonging to the event in the path.
pub(crate) async fn delete_attendee(
    workspace: AuthorizedWorkspace,
    path: Path,
) -> laravel::Result<NoContent> {
    let scope = workspace.scope();
    let attendee = resolve_attendee(scope, &path).await?;
    rows::remove::<CalendarAttendee>(scope, attendee.id).await?;
    Ok(NoContent)
}

/// Feed URLs are personal credentials. The caller must send this with no-store.
fn feed_resource(feed: &CalendarFeed) -> Value {
    json!({"id": feed.id, "name": feed.name, "url": laravel::url::to(&format!("/cal/{}.ics", feed.token)),
        "created_at": feed.created_at.map(|time| time.to_string())})
}

/// List the actor's own subscriptions in descending ID order.
pub(crate) async fn list_feeds(
    workspace: AuthorizedWorkspace,
    actor: Principal,
    query: Result<axum::extract::Query<CursorQuery>, axum::extract::rejection::QueryRejection>,
) -> laravel::Result<PrivateJson> {
    let query = read_query(query)?;
    let page = pagination::page(
        rows::feeds(workspace.scope(), actor.id()).await?,
        &query,
        |feed| Reverse(feed.id),
        |_| true,
    )?;
    let data: Vec<_> = page.data.iter().map(feed_resource).collect();
    Ok(private(json!(CursorPage {
        data,
        meta: page.meta
    })))
}

/// Issue a personal feed token and retain an encrypted replay receipt.
pub(crate) async fn create_feed(
    workspace: AuthorizedWorkspace,
    actor: Principal,
    headers: HeaderMap,
    axum::extract::OriginalUri(path): axum::extract::OriginalUri,
    Json(input): Body,
) -> laravel::Result<impl laravel::http::IntoResponse> {
    let name = if input.contains_key("name") {
        service::required_string(&input, "name", 255)?
    } else {
        "My Calendar"
    };
    let result = replay(
        &headers,
        &path,
        &workspace,
        &actor,
        StatusCode::CREATED,
        &input,
        async {
            Ok(feed_resource(
                &rows::save_feed(workspace.scope(), actor.id(), None, name).await?,
            ))
        },
    )
    .await?;
    let (headers, body) = private(result);
    Ok((StatusCode::CREATED, headers, body))
}

/// Reveal the feed URL only to its authenticated owner.
pub(crate) async fn get_feed(
    workspace: AuthorizedWorkspace,
    actor: Principal,
    path: Path,
) -> laravel::Result<PrivateJson> {
    Ok(private(feed_resource(
        &service::subscription(workspace.scope(), actor.id(), path_id(&path, "feed")?).await?,
    )))
}

/// Rename a subscription without changing its credential.
pub(crate) async fn update_feed(
    workspace: AuthorizedWorkspace,
    actor: Principal,
    path: Path,
    Json(input): Body,
) -> laravel::Result<PrivateJson> {
    let scope = workspace.scope();
    let feed = service::subscription(scope, actor.id(), path_id(&path, "feed")?).await?;
    if !input.contains_key("name") {
        return Ok(private(feed_resource(&feed)));
    }
    let name = service::required_string(&input, "name", 255)?;
    Ok(private(feed_resource(
        &rows::save_feed(scope, actor.id(), Some(feed.id), name).await?,
    )))
}

/// Revoke a subscription by deleting the exact tenant/owner record.
pub(crate) async fn delete_feed(
    workspace: AuthorizedWorkspace,
    actor: Principal,
    path: Path,
) -> laravel::Result<NoContent> {
    let scope = workspace.scope();
    let feed = service::subscription(scope, actor.id(), path_id(&path, "feed")?).await?;
    rows::remove::<CalendarFeed>(scope, feed.id).await?;
    Ok(NoContent)
}

/// Export events as an iCalendar attachment.
pub(crate) async fn export(
    workspace: AuthorizedWorkspace,
    query: Result<axum::extract::Query<EventQuery>, axum::extract::rejection::QueryRejection>,
) -> laravel::Result<impl laravel::http::IntoResponse> {
    let query = read_query(query)?;
    let window = service::window(query.starts_at.as_deref(), query.ends_at.as_deref())?;
    let body = service::export(workspace.scope(), window, None, None).await?;
    Ok((
        [
            (header::CONTENT_TYPE, "text/calendar; charset=utf-8"),
            (
                header::CONTENT_DISPOSITION,
                "attachment; filename=\"calendar.ics\"",
            ),
        ],
        body,
    ))
}

/// A token is the complete authorization for this bounded personal feed.
pub(crate) async fn public_feed(path: Path) -> laravel::Result<impl laravel::http::IntoResponse> {
    let token = path
        .0
        .get("token")
        .and_then(|token| token.strip_suffix(".ics"))
        .ok_or_else(|| laravel::abort(404))?;
    let body = service::public_feed(token).await?;
    Ok((
        [
            (header::CONTENT_TYPE, "text/calendar; charset=utf-8"),
            (header::CACHE_CONTROL, "private, no-store"),
        ],
        body,
    ))
}

#[laravel::input]
#[validate(anyone)]
pub(crate) struct IcsUpload {
    #[validate(required)]
    file: UploadedFile,
}

/// Validate the multipart upload and import each supported VEVENT atomically.
pub(crate) async fn import_file(
    workspace: AuthorizedWorkspace,
    actor: Principal,
    headers: HeaderMap,
    axum::extract::OriginalUri(path): axum::extract::OriginalUri,
    Valid(input): Valid<IcsUpload>,
) -> laravel::Result<Json<Value>> {
    let file = input.file;
    if file.size() > service::MAX_ICS_BYTES as u64
        || !file
            .client_name()
            .rsplit_once('.')
            .is_some_and(|(_, ext)| matches!(ext.to_ascii_lowercase().as_str(), "ics" | "txt"))
    {
        return Err(invalid("file", "Supply an ICS or TXT file under 2 MiB."));
    }
    let bytes = file.bytes().await?;
    let payload = json!({"sha256": digest(&bytes), "name": file.client_name(), "media_type": file.content_type()});
    Ok(Json(replay(&headers, &path, &workspace, &actor, StatusCode::OK, &payload, async {
        Ok(json!({"imported_count": service::import(workspace.scope(), actor.id(), &bytes).await?}))
    }).await?))
}

/// Import only from the public, size-limited network client.
pub(crate) async fn import_url(
    workspace: AuthorizedWorkspace,
    actor: Principal,
    headers: HeaderMap,
    axum::extract::OriginalUri(path): axum::extract::OriginalUri,
    Json(input): Body,
) -> laravel::Result<Json<Value>> {
    let url = service::required_string(&input, "url", 2048)?;
    Ok(Json(replay(&headers, &path, &workspace, &actor, StatusCode::OK, &input, async {
        let bytes = service::fetch(url).await?;
        Ok(json!({"imported_count": service::import(workspace.scope(), actor.id(), &bytes).await?}))
    }).await?))
}
