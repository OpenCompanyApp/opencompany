//! The pure calendar logic of OpenCompany: recurrence expansion and the ICS codec.
//!
//! The crate is a behavioural port of the PHP calendar code
//! (`App\Domain\Calendar\Application\ManageCalendarEvents` and the public feed controller)
//! and depends on nothing but [jiff] for time. It owns no storage, workspace scoping or
//! authorization: a caller loads `calendar_events` rows into [`Event`] values, hands them to
//! [`list`] together with the application time zone, and writes the result with
//! [`ics::encode`] or reads a file with [`ics::import`]. The public feed is the same pipeline
//! with its own window and is assembled in [`feed`].
//!
//! # Time zones
//!
//! Every date-time in the public API is a wall clock (`jiff::civil::DateTime`) in the
//! application time zone, because that is how the rows are stored and how PHP reads them.
//! Rules are evaluated on wall-clock time; an instant is only needed to compare, to order
//! and to write UTC into an ICS file. Around daylight-saving transitions the port follows
//! PHP's own conversion rules: a wall clock inside a gap resolves to the instant after the
//! gap, a repeated wall clock written by an operation keeps the offset it was written with,
//! and the duration between a start and an end is an exact number of seconds.
//!
//! # Recurrence model
//!
//! A recurring event carries a cron expression in `recurrence_rule`, the only recurrence
//! model OpenCompany has; [`RecurrenceRule`] validates it exactly like
//! `Cron\CronExpression`, and [`list`] expands a series into at most 366 occurrences per
//! window, as PHP does. All-day events are events whose `all_day` flag is set; only their
//! date part is written to ICS.
//!
//! # Clocks
//!
//! Nothing in this crate reads a clock. The one place PHP does is the ICS export, which
//! stamps occurrences of a series with the time of the export; the caller passes that time
//! in [`ics::IcsOptions::now`], and the request time of a feed in [`feed::listing`].
//!
//! # Conformance
//!
//! The fixtures under `tests/conformance/calendar/` are recorded from the PHP code by
//! `tests/Feature/Conformance/CalendarConformanceTest.php` and replayed by this crate's
//! integration tests unchanged.

#![deny(missing_docs)]

mod cron;
mod error;
mod event;
mod expansion;
pub mod feed;
pub mod ics;
mod php_text;
mod php_time;

pub use error::CalendarError;
pub use event::{Attendee, Event};
pub use expansion::{
    InvalidRecurrenceRule, Listing, Occurrence, RecurrenceError, RecurrenceRule, SkipReason,
    SkippedSeries, Window, list,
};
