//! Workspace calendar behavior over the shared cron and ICS crate.

use std::{collections::BTreeSet, time::Duration};

use calendar::{Attendee, Event, RecurrenceRule, Window, feed, ics};
use laravel::{
    str::Uuid,
    time::{
        Timestamp,
        civil::DateTime,
        tz::{Offset, TimeZone},
    },
    validation::InvalidInput,
};
use serde_json::{Map, Value};

use crate::models::{
    calendar::{self as rows, CalendarAttendee, CalendarEvent, CalendarFeed, EventFields},
    workspace_scope::WorkspaceScope,
    workspaces::{self, Participant},
};

/// Maximum ICS file and fetched body size.
pub(crate) const MAX_ICS_BYTES: usize = 2 * 1024 * 1024;

fn invalid(field: &str, message: &str) -> laravel::Error {
    InvalidInput::new().with(field, message).into()
}

/// Parse an explicit ISO 8601 instant and normalize it to the database's UTC wall clock.
pub(crate) fn instant(field: &str, value: &str) -> laravel::Result<DateTime> {
    let error = || invalid(field, "Supply an ISO 8601 timestamp with an offset.");
    if value.as_bytes().get(10) != Some(&b'T') || value.len() < 20 {
        return Err(error());
    }
    let timestamp = value.parse::<Timestamp>().map_err(|_| error())?;
    Ok(
        Offset::UTC
            .to_datetime(Timestamp::from_second(timestamp.as_second()).map_err(|_| error())?),
    )
}

/// Validate paired inclusive bounds before reading or expanding any rows.
pub(crate) fn window(start: Option<&str>, end: Option<&str>) -> laravel::Result<Window> {
    let Some(start) = start.map(|value| instant("starts_at", value)).transpose()? else {
        return if end.is_none() {
            Ok(Window::default())
        } else {
            Err(invalid(
                "starts_at",
                "The start is required when the end is supplied.",
            ))
        };
    };
    let end = instant(
        "ends_at",
        end.ok_or_else(|| invalid("ends_at", "The end is required."))?,
    )?;
    let span = Offset::UTC.to_timestamp(end)? - Offset::UTC.to_timestamp(start)?;
    if span.is_negative() || span > laravel::time::SignedDuration::from_secs(366 * 86_400) {
        return Err(invalid(
            "ends_at",
            "The calendar window must span between zero and 366 days.",
        ));
    }
    Ok(Window {
        start: Some(start),
        end: Some(end),
    })
}

/// Load a path event from the authorized workspace.
pub(crate) async fn event(scope: &WorkspaceScope, id: Uuid) -> laravel::Result<CalendarEvent> {
    rows::get_event(scope, id)
        .await?
        .ok_or_else(|| laravel::abort(404))
}

/// Resolve an attendee through both the authorized workspace and the named event.
pub(crate) async fn attendee(
    scope: &WorkspaceScope,
    event: Uuid,
    id: Uuid,
) -> laravel::Result<CalendarAttendee> {
    rows::get_attendee(scope, id)
        .await?
        .filter(|row| row.event_id == event)
        .ok_or_else(|| laravel::abort(404))
}

/// Resolve a personal feed. The credential is visible only to its own issuer.
pub(crate) async fn subscription(
    scope: &WorkspaceScope,
    owner: &str,
    id: Uuid,
) -> laravel::Result<CalendarFeed> {
    rows::get_feed(scope, id)
        .await?
        .filter(|row| row.user_id == owner)
        .ok_or_else(|| laravel::abort(404))
}

/// A series or event bundled with its current attendee set.
pub(crate) struct EventDetails {
    pub row: CalendarEvent,
    pub attendees: Vec<CalendarAttendee>,
}

impl EventDetails {
    /// Adapt the database row to the framework-free calendar crate.
    pub fn core(&self) -> Event {
        let row = &self.row;
        Event {
            id: row.id.to_string(),
            title: row.title.clone(),
            description: row.description.clone(),
            location: row.location.clone(),
            start_at: row.start_at,
            end_at: row.end_at,
            all_day: row.all_day,
            recurrence_rule: row.recurrence_rule.clone(),
            recurrence_end: row.recurrence_end,
            created_at: row
                .created_at
                .map(|time| Offset::UTC.to_datetime(time))
                .unwrap_or(row.start_at),
            updated_at: row
                .updated_at
                .map(|time| Offset::UTC.to_datetime(time))
                .unwrap_or(row.start_at),
            attendees: Vec::new(),
        }
    }
}

/// Gather matching rows for listing, export or a feed. Participant filters
/// are evaluated before recurrence expansion and derive only from creator/RSVP.
pub(crate) async fn details(
    scope: &WorkspaceScope,
    window: Window,
    participant: Option<&str>,
) -> laravel::Result<Vec<EventDetails>> {
    let mut result = Vec::new();
    for row in rows::events(scope, window).await? {
        let attendees = rows::attendees(scope, row.id).await?;
        if participant.is_none_or(|id| {
            row.created_by.as_deref() == Some(id)
                || attendees.iter().any(|attendee| attendee.user_id == id)
        }) {
            result.push(EventDetails { row, attendees });
        }
    }
    Ok(result)
}

/// Check explicit participant references. An agent must reside in the path workspace.
pub(crate) async fn require_participant(
    scope: &WorkspaceScope,
    id: &str,
) -> laravel::Result<Participant> {
    if id.trim().is_empty() || id.len() > 255 || id.contains('\0') {
        return Err(invalid("user_id", "Supply a workspace participant ID."));
    }
    workspaces::participant(scope, id)
        .await?
        .ok_or_else(|| laravel::abort(404))
}

/// Validated event patch. Nullable field presence is kept distinct from omission.
pub(crate) struct EventDraft {
    fields: EventFields,
    participants: Option<BTreeSet<String>>,
}

impl EventDraft {
    /// Validate allowed field types, range rules and the complete attendee set.
    pub async fn parse(
        scope: &WorkspaceScope,
        input: &Map<String, Value>,
        creating: bool,
    ) -> laravel::Result<Self> {
        let fields = EventFields {
            title: (creating || input.contains_key("title"))
                .then(|| required_string(input, "title", 255).map(str::to_owned))
                .transpose()?,
            description: text_field(input, "description", usize::MAX)?,
            start: (creating || input.contains_key("start_at"))
                .then(|| instant("start_at", required_string(input, "start_at", 40)?))
                .transpose()?,
            end: optional_time(input, "end_at")?,
            all_day: input
                .get("all_day")
                .map(|value| {
                    value
                        .as_bool()
                        .ok_or_else(|| invalid("all_day", "The all day field must be a boolean."))
                })
                .transpose()?,
            location: text_field(input, "location", 255)?,
            color: text_field(input, "color", 255)?,
            recurrence_rule: text_field(input, "recurrence_rule", 100)?,
            recurrence_end: optional_time(input, "recurrence_end")?,
        };
        if fields
            .recurrence_rule
            .as_ref()
            .and_then(Option::as_deref)
            .is_some_and(|rule| RecurrenceRule::parse(rule).is_err())
        {
            return Err(invalid(
                "recurrence_rule",
                "The recurrence rule must be a valid cron expression.",
            ));
        }
        if fields
            .color
            .as_ref()
            .and_then(Option::as_deref)
            .is_some_and(|color| {
                !matches!(
                    color,
                    "blue" | "green" | "red" | "purple" | "yellow" | "orange" | "pink" | "indigo"
                )
            })
        {
            return Err(invalid("color", "The selected color is invalid."));
        }
        let mut attendees = None;
        if let Some(value) = input.get("attendee_ids") {
            let ids = value
                .as_array()
                .filter(|items| items.len() <= 100)
                .ok_or_else(|| {
                    invalid(
                        "attendee_ids",
                        "Supply at most 100 distinct participant IDs.",
                    )
                })?;
            let mut unique = BTreeSet::new();
            for id in ids {
                let id = id
                    .as_str()
                    .ok_or_else(|| invalid("attendee_ids", "Supply participant IDs as strings."))?;
                if !unique.insert(id.to_owned()) {
                    return Err(invalid("attendee_ids", "Supply distinct participant IDs."));
                }
                require_participant(scope, id).await?;
            }
            attendees = Some(unique);
        }
        Ok(Self {
            fields,
            participants: attendees,
        })
    }

    /// Save a series and synchronize attendees in one transaction. Parent row
    /// locking prevents competing edits from validating against stale bounds.
    pub async fn save(
        self,
        scope: &WorkspaceScope,
        id: Option<Uuid>,
        creator: &str,
    ) -> laravel::Result<CalendarEvent> {
        WorkspaceScope::transaction(|| {
            Box::pin(async move {
                let (start, end) = if let Some(id) = id {
                    let current = rows::lock_event(scope, id)
                        .await?
                        .ok_or_else(|| laravel::abort(404))?;
                    (
                        self.fields.start.unwrap_or(current.start_at),
                        self.fields.end.unwrap_or(current.end_at),
                    )
                } else {
                    (
                        self.fields
                            .start
                            .ok_or_else(|| invalid("start_at", "The start is required."))?,
                        self.fields.end.flatten(),
                    )
                };
                if end.is_some_and(|end| end < start) {
                    return Err(invalid("end_at", "The end must be at or after the start."));
                }
                let event = rows::save_event(scope, id, self.fields, creator).await?;
                if let Some(mut pending) = self.participants {
                    for attendee in rows::attendees(scope, event.id).await? {
                        if !pending.remove(&attendee.user_id) {
                            rows::remove::<CalendarAttendee>(scope, attendee.id).await?;
                        }
                    }
                    for user in pending {
                        rows::insert_attendee(scope, event.id, &user).await?;
                    }
                }
                Ok(event)
            })
        })
        .await
    }
}

fn optional_string<'a>(
    field: &str,
    value: &'a Value,
    max: usize,
) -> laravel::Result<Option<&'a str>> {
    if value.is_null() {
        return Ok(None);
    }
    value
        .as_str()
        .filter(|value| value.chars().count() <= max && !value.contains('\0'))
        .map(Some)
        .ok_or_else(|| {
            invalid(
                field,
                "Supply a valid string within the field length limit.",
            )
        })
}

pub(crate) fn required_string<'a>(
    input: &'a Map<String, Value>,
    field: &str,
    max: usize,
) -> laravel::Result<&'a str> {
    optional_string(field, input.get(field).unwrap_or(&Value::Null), max)?
        .filter(|value| !value.trim().is_empty())
        .ok_or_else(|| invalid(field, "This field is required."))
}

fn text_field(
    input: &Map<String, Value>,
    field: &str,
    max: usize,
) -> laravel::Result<Option<Option<String>>> {
    input
        .get(field)
        .map(|value| optional_string(field, value, max).map(|value| value.map(str::to_owned)))
        .transpose()
}

fn optional_time(
    input: &Map<String, Value>,
    field: &str,
) -> laravel::Result<Option<Option<DateTime>>> {
    input
        .get(field)
        .map(|value| {
            optional_string(field, value, 40)?
                .map(|value| instant(field, value))
                .transpose()
        })
        .transpose()
}

/// Add a participant once, keeping the existing RSVP when retried.
pub(crate) async fn invite(
    scope: &WorkspaceScope,
    event: Uuid,
    user: &str,
) -> laravel::Result<(CalendarAttendee, bool)> {
    require_participant(scope, user).await?;
    WorkspaceScope::transaction(|| {
        Box::pin(async move {
            rows::lock_event(scope, event)
                .await?
                .ok_or_else(|| laravel::abort(404))?;
            if let Some(row) = rows::attendees(scope, event)
                .await?
                .into_iter()
                .find(|row| row.user_id == user)
            {
                return Ok((row, false));
            }
            Ok((rows::insert_attendee(scope, event, user).await?, true))
        })
    })
    .await
}

/// Render recurring VEVENTs through the shared codec, keeping series stamps.
pub(crate) async fn export(
    scope: &WorkspaceScope,
    window: Window,
    participant: Option<&str>,
    name: Option<Option<&str>>,
) -> laravel::Result<String> {
    let mut events = Vec::new();
    for details in details(scope, window, participant).await? {
        let mut core = details.core();
        for attendee in details.attendees {
            let person = workspaces::participant(scope, &attendee.user_id).await?;
            core.attendees.push(Attendee {
                name: person.map(|person| person.name),
                email: rows::participant_email(scope, &attendee.user_id).await?,
            });
        }
        events.push(core);
    }
    let listing = calendar::list(&events, window, &TimeZone::UTC)?;
    let calendar = name
        .map(|name| ics::Calendar::Feed { name })
        .unwrap_or(ics::Calendar::Export);
    Ok(ics::encode(
        &listing,
        &TimeZone::UTC,
        &ics::IcsOptions {
            calendar,
            now: Offset::UTC.to_datetime(Timestamp::now()),
        },
    )?)
}

/// Derive the personal feed window only after validating the exact capability token.
pub(crate) async fn public_feed(token: &str) -> laravel::Result<String> {
    if !(1..=64).contains(&token.len()) || !token.bytes().all(|byte| byte.is_ascii_alphanumeric()) {
        return Err(laravel::abort(404));
    }
    let feed = rows::redeem_feed(token).await?;
    let scope = WorkspaceScope::new(feed.workspace_id);
    require_participant(&scope, &feed.user_id).await?;
    let window = feed::window(Offset::UTC.to_datetime(Timestamp::now()), &TimeZone::UTC)?;
    export(
        &scope,
        window,
        Some(&feed.user_id),
        Some(feed.name.as_deref()),
    )
    .await
}

/// Fetch bounded ICS from a public HTTP origin with revalidated redirects.
pub(crate) async fn fetch(url: &str) -> laravel::Result<Vec<u8>> {
    let mut policy = net::NetPolicy::new();
    policy
        .redirects(net::RedirectPolicy::revalidate(3))
        .total_timeout(Duration::from_secs(5));
    let invalid = || {
        invalid(
            "url",
            "Could not fetch a public calendar under 2 MiB from this URL.",
        )
    };
    let client = net::SafeClient::new(policy).map_err(|_| invalid())?;
    let response = client
        .get(url)
        .map_err(|_| invalid())?
        .fetch_bytes(MAX_ICS_BYTES as u64)
        .await
        .map_err(|_| invalid())?;
    if !response.status.is_success() {
        return Err(invalid());
    }
    Ok(response.bytes.to_vec())
}

/// Import one ICS document. The request's replay transaction owns atomicity.
pub(crate) async fn import(
    scope: &WorkspaceScope,
    actor: &str,
    bytes: &[u8],
) -> laravel::Result<usize> {
    let invalid = || invalid("file", "Supply a valid UTF-8 calendar under 2 MiB.");
    if bytes.len() > MAX_ICS_BYTES {
        return Err(invalid());
    }
    let text = std::str::from_utf8(bytes).map_err(|_| invalid())?;
    let events = ics::import(text, &TimeZone::UTC).map_err(|_| invalid())?;
    let mut imported = 0;
    for event in events {
        if event.title.chars().count() > 255
            || event.location.chars().count() > 255
            || [&event.title, &event.description, &event.location]
                .iter()
                .any(|text| text.contains('\0'))
            || event.end_at.is_some_and(|end| end < event.start_at)
        {
            continue;
        }
        rows::save_event(
            scope,
            None,
            EventFields {
                title: Some(event.title),
                description: Some(Some(event.description)),
                start: Some(event.start_at),
                end: Some(event.end_at),
                all_day: Some(event.all_day),
                location: Some(Some(event.location)),
                ..Default::default()
            },
            actor,
        )
        .await?;
        imported += 1;
    }
    Ok(imported)
}
