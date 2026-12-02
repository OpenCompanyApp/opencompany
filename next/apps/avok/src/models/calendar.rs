//! Calendar rows and scoped repositories. The public feed token is the only
//! global lookup and returns a scope bound to that credential.

use super::workspace_scope::{
    Direct, OwnedThrough, ScopedChanges, ScopedModel, Through, WorkspaceOwned, WorkspaceScope,
};
use laravel::{
    model::{Column, model},
    str::Uuid,
    time::{Timestamp, civil::DateTime},
};

/// The persistent series or single event. Occurrences are computed in memory.
#[model(table = "calendar_events")]
pub struct CalendarEvent {
    pub id: Uuid,
    pub workspace_id: Uuid,
    pub title: String,
    pub description: Option<String>,
    pub start_at: DateTime,
    pub end_at: Option<DateTime>,
    pub all_day: bool,
    pub location: Option<String>,
    pub color: Option<String>,
    pub recurrence_rule: Option<String>,
    pub recurrence_end: Option<DateTime>,
    pub created_by: Option<String>,
    pub created_at: Option<Timestamp>,
    pub updated_at: Option<Timestamp>,
}
impl ScopedModel for CalendarEvent {
    type Owner = Direct;
}
impl WorkspaceOwned for CalendarEvent {
    const WORKSPACE: Column<Self, Uuid> = Self::workspace_id;
}

/// An RSVP belongs to the event, even when the attendee has left the workspace.
#[model(table = "calendar_event_attendees")]
pub struct CalendarAttendee {
    pub id: Uuid,
    pub event_id: Uuid,
    pub user_id: String,
    pub status: String,
    pub created_at: Option<Timestamp>,
    pub updated_at: Option<Timestamp>,
}
impl ScopedModel for CalendarAttendee {
    type Owner = Through<CalendarEvent>;
}
impl OwnedThrough<CalendarEvent> for CalendarAttendee {
    const PARENT_KEY: Column<Self, Uuid> = Self::event_id;
}

/// A personal calendar subscription. Its opaque token is a bearer credential.
#[model(table = "calendar_feeds")]
pub struct CalendarFeed {
    pub id: Uuid,
    pub workspace_id: Uuid,
    pub user_id: String,
    pub token: String,
    pub name: Option<String>,
    pub created_at: Option<Timestamp>,
    pub updated_at: Option<Timestamp>,
}
impl ScopedModel for CalendarFeed {
    type Owner = Direct;
}
impl WorkspaceOwned for CalendarFeed {
    const WORKSPACE: Column<Self, Uuid> = Self::workspace_id;
}

/// Read attendee rows after the caller has resolved the event within the scope.
pub(crate) async fn attendees(
    scope: &WorkspaceScope,
    event: Uuid,
) -> laravel::Result<Vec<CalendarAttendee>> {
    scope
        .query::<CalendarAttendee>()
        .filter(CalendarAttendee::event_id.eq(event))
        .order_by(CalendarAttendee::id.asc())
        .get()
        .await
}

/// Return only the actor's subscriptions, including for workspace owners.
pub(crate) async fn feeds(
    scope: &WorkspaceScope,
    owner: &str,
) -> laravel::Result<Vec<CalendarFeed>> {
    scope
        .query::<CalendarFeed>()
        .filter(CalendarFeed::user_id.eq(owner))
        .order_by(CalendarFeed::id.desc())
        .get()
        .await
}

/// Calendar patch where nested options distinguish omitted fields from explicit null.
#[derive(Default)]
pub(crate) struct EventFields {
    pub title: Option<String>,
    pub description: Option<Option<String>>,
    pub start: Option<DateTime>,
    pub end: Option<Option<DateTime>>,
    pub all_day: Option<bool>,
    pub location: Option<Option<String>>,
    pub color: Option<Option<String>>,
    pub recurrence_rule: Option<Option<String>>,
    pub recurrence_end: Option<Option<DateTime>>,
}

/// Resolve one event in the named workspace.
pub(crate) async fn get_event(
    scope: &WorkspaceScope,
    id: Uuid,
) -> laravel::Result<Option<CalendarEvent>> {
    scope.find(id).await
}

/// Read the current event under lock before validating a partial update.
pub(crate) async fn lock_event(
    scope: &WorkspaceScope,
    id: Uuid,
) -> laravel::Result<Option<CalendarEvent>> {
    scope.lock(id).await
}

/// Resolve one attendee in the workspace; callers additionally check its event.
pub(crate) async fn get_attendee(
    scope: &WorkspaceScope,
    id: Uuid,
) -> laravel::Result<Option<CalendarAttendee>> {
    scope.find(id).await
}

/// Resolve one feed in the workspace; callers additionally check its issuer.
pub(crate) async fn get_feed(
    scope: &WorkspaceScope,
    id: Uuid,
) -> laravel::Result<Option<CalendarFeed>> {
    scope.find(id).await
}

/// Insert an event or save validated changes while the calendar transaction holds its lock.
pub(crate) async fn save_event(
    scope: &WorkspaceScope,
    id: Option<Uuid>,
    fields: EventFields,
    creator: &str,
) -> laravel::Result<CalendarEvent> {
    let mut changes = ScopedChanges::default();
    macro_rules! field {
        ($column:ident, $field:ident) => {
            if let Some(value) = fields.$field {
                changes = changes.set(CalendarEvent::$column, value)?;
            }
        };
    }
    field!(title, title);
    field!(description, description);
    field!(start_at, start);
    field!(end_at, end);
    field!(all_day, all_day);
    field!(location, location);
    field!(color, color);
    field!(recurrence_rule, recurrence_rule);
    field!(recurrence_end, recurrence_end);
    if id.is_none() {
        changes = changes.set(CalendarEvent::created_by, creator)?;
    }
    let changes = changes.set(CalendarEvent::updated_at, Timestamp::now())?;
    if let Some(id) = id {
        WorkspaceScope::update(scope, id, changes).await?;
        scope
            .find::<CalendarEvent>(id)
            .await?
            .ok_or_else(|| laravel::abort(404))
    } else {
        WorkspaceScope::create(
            scope,
            Uuid::new_v4(),
            (),
            changes.set(CalendarEvent::created_at, Timestamp::now())?,
        )
        .await?
        .ok_or_else(|| laravel::Error::msg("Event insert did not return a row."))
    }
}

/// Place an attendee after the caller has checked that the participant is in the workspace.
pub(crate) async fn insert_attendee(
    scope: &WorkspaceScope,
    event: Uuid,
    user: &str,
) -> laravel::Result<CalendarAttendee> {
    let now = Timestamp::now();
    WorkspaceScope::create(
        scope,
        Uuid::new_v4(),
        event,
        ScopedChanges::default()
            .set(CalendarAttendee::user_id, user)?
            .set(CalendarAttendee::status, "pending")?
            .set(CalendarAttendee::created_at, now)?
            .set(CalendarAttendee::updated_at, now)?,
    )
    .await?
    .ok_or_else(|| laravel::abort(404))
}

/// Save an already validated RSVP status.
pub(crate) async fn respond(
    scope: &WorkspaceScope,
    id: Uuid,
    status: &str,
) -> laravel::Result<CalendarAttendee> {
    WorkspaceScope::update(
        scope,
        id,
        ScopedChanges::default()
            .set(CalendarAttendee::status, status)?
            .set(CalendarAttendee::updated_at, Timestamp::now())?,
    )
    .await?;
    scope
        .find::<CalendarAttendee>(id)
        .await?
        .ok_or_else(|| laravel::abort(404))
}

/// Remove only a scoped event or one of its scoped children.
pub(crate) async fn remove<M: ScopedModel>(
    scope: &WorkspaceScope,
    id: M::Key,
) -> laravel::Result<()> {
    if WorkspaceScope::delete::<M>(scope, id).await? == 0 {
        return Err(laravel::abort(404));
    }
    Ok(())
}

/// Create a token or rename a subscription that has already passed the owner check.
pub(crate) async fn save_feed(
    scope: &WorkspaceScope,
    owner: &str,
    id: Option<Uuid>,
    name: &str,
) -> laravel::Result<CalendarFeed> {
    let now = Timestamp::now();
    let changes = ScopedChanges::default()
        .set(CalendarFeed::name, name)?
        .set(CalendarFeed::updated_at, now)?;
    if let Some(id) = id {
        WorkspaceScope::update(scope, id, changes).await?;
        scope
            .find::<CalendarFeed>(id)
            .await?
            .ok_or_else(|| laravel::abort(404))
    } else {
        WorkspaceScope::create(
            scope,
            Uuid::new_v4(),
            (),
            changes
                .set(CalendarFeed::token, laravel_core::str::try_random(64)?)?
                .set(CalendarFeed::user_id, owner)?
                .set(CalendarFeed::created_at, now)?,
        )
        .await?
        .ok_or_else(|| laravel::Error::msg("Feed insert did not return a row."))
    }
}

/// Use the named tenant and participant from an exact, unlisted token lookup.
pub(crate) async fn redeem_feed(token: &str) -> laravel::Result<CalendarFeed> {
    let (workspace, id) = super::global_tables::calendar_feed_subject(token)
        .await?
        .ok_or_else(|| laravel::abort(404))?;
    WorkspaceScope::new(workspace)
        .find::<CalendarFeed>(id)
        .await?
        .filter(|feed| feed.token == token)
        .ok_or_else(|| laravel::abort(404))
}

/// Resolve the optional ICS email through current workspace participation.
pub(crate) async fn participant_email(
    scope: &WorkspaceScope,
    id: &str,
) -> laravel::Result<Option<String>> {
    super::global_tables::calendar_participant_email(scope, id).await
}

/// Load event candidates for either a plain record list or bounded expansion.
/// SQL cuts off future and expired series before the calendar crate expands them.
pub(crate) async fn events(
    scope: &WorkspaceScope,
    window: ::calendar::Window,
) -> laravel::Result<Vec<CalendarEvent>> {
    let mut query = scope
        .query::<CalendarEvent>()
        .order_by(CalendarEvent::id.asc());
    if let Some(end) = window.end {
        query = query.filter(CalendarEvent::start_at.le(end));
    }
    if let Some(start) = window.start {
        query = query.filter(
            CalendarEvent::start_at.ge(start)
                | (CalendarEvent::recurrence_rule.is_not_null()
                    & (CalendarEvent::recurrence_end.is_null()
                        | CalendarEvent::recurrence_end.ge(start))),
        );
    }
    query.get().await
}

/// Resolve a named E2E event so repeated fixture runs refresh its time window.
pub(crate) async fn seed_event_id(
    scope: &WorkspaceScope,
    title: &str,
) -> laravel::Result<Option<Uuid>> {
    Ok(scope
        .query::<CalendarEvent>()
        .filter(CalendarEvent::title.eq(title))
        .first()
        .await?
        .map(|row| row.id))
}
