//! The event model the calendar logic works on.
//!
//! The types mirror what the PHP calendar code reads off an Eloquent `CalendarEvent` model
//! and pass to its ICS writer: plain data, no database, no clock. Every date-time is a
//! wall clock in the application time zone, which is how the `calendar_events` table stores
//! them (`timestamp without time zone`) and how PHP reads them back.

use jiff::civil::DateTime;

/// An attendee of an event, reduced to what the ICS writer needs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Attendee {
    /// Display name, written as `CN`. `None` writes `Unknown`, as PHP's
    /// `$attendee->user->name ?? 'Unknown'` does.
    pub name: Option<String>,
    /// Mail address, written after `mailto:`. `None` writes `noreply@opencompany`.
    pub email: Option<String>,
}

/// One calendar event exactly as stored.
///
/// `recurrence_rule` holds a cron expression (the only recurrence model OpenCompany has);
/// an event without one is a single event. `recurrence_end` is the last instant at which an
/// occurrence may *start*, inclusive. `end_at` is inclusive for all-day events, as stored.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Event {
    /// The event's identifier, written into the ICS `UID`.
    pub id: String,
    /// The ICS `SUMMARY`.
    pub title: String,
    /// The ICS `DESCRIPTION`. PHP tests it for truthiness: `None`, `""` and `"0"` are all
    /// left out of the file.
    pub description: Option<String>,
    /// The ICS `LOCATION`, tested for truthiness like [`Event::description`].
    pub location: Option<String>,
    /// When the event (or the series) starts.
    pub start_at: DateTime,
    /// When the event ends; `None` when it has no end.
    pub end_at: Option<DateTime>,
    /// Whether the event is an all-day event, written as `VALUE=DATE`.
    pub all_day: bool,
    /// The cron expression of a recurring event.
    pub recurrence_rule: Option<String>,
    /// The last instant an occurrence may start.
    pub recurrence_end: Option<DateTime>,
    /// Row creation time, written as ICS `CREATED` in UTC.
    pub created_at: DateTime,
    /// Row update time, written as ICS `LAST-MODIFIED` in UTC.
    pub updated_at: DateTime,
    /// The attendees, written in this order.
    pub attendees: Vec<Attendee>,
}
