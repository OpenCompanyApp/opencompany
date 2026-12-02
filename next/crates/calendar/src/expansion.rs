//! Listing a calendar over a window, which is where recurring series are expanded.
//!
//! This is the port of `ManageCalendarEvents::list()`, which also serves `exportIcs()`, and
//! of the identical private expansion in `CalendarFeedController::feed()`. It reproduces the
//! PHP behaviour including its rough edges, because feeds built by the Rust backend must
//! match the ones PHP built from the same rows:
//!
//! * recurring events are only expanded when the window has both bounds; without them a
//!   listing contains single events only, filtered by whichever bound is present;
//! * a single event is selected by its *start* lying inside the window, so an event that
//!   started before the window is not listed even while it is still running;
//! * a series yields at most 366 occurrences per listing;
//! * the search advances one minute past each occurrence before looking for the next, so a
//!   rule that fires every minute (`* * * * *`) yields every other minute;
//! * a rule that is not a cron expression is skipped silently in PHP; here it is reported in
//!   [`Listing::skipped`] instead, with the series it belongs to.

use crate::cron::{Cron, RunDateError};
use crate::error::CalendarError;
use crate::event::Event;
use crate::php_time;
use jiff::civil::DateTime;
use jiff::tz::TimeZone;
use jiff::{Timestamp, ZonedDateTime};
use std::fmt;

/// The most occurrences one series yields for a window.
const OCCURRENCE_LIMIT: usize = 366;

/// A validated cron expression: the recurrence rule of an event.
///
/// OpenCompany has no other recurrence model. The expression is validated exactly as
/// `Cron\CronExpression` validates it, so every rule PHP accepts is accepted here and every
/// rule it rejects is rejected.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecurrenceRule {
    expression: String,
    cron: Cron,
}

impl RecurrenceRule {
    /// Parses and validates a rule, like `new CronExpression($expression)`.
    pub fn parse(expression: &str) -> Result<RecurrenceRule, InvalidRecurrenceRule> {
        Cron::parse(expression)
            .map(|cron| RecurrenceRule {
                expression: expression.to_string(),
                cron,
            })
            .map_err(|_| InvalidRecurrenceRule {
                expression: expression.to_string(),
            })
    }

    /// The rule exactly as it was written, including an `@alias` if one was used.
    pub fn expression(&self) -> &str {
        &self.expression
    }

    /// `getNextRunDate($after)`: the first minute that matches the rule strictly after the
    /// minute of `after`, on the wall clock of `after`'s zone.
    pub fn next_run(&self, after: &ZonedDateTime) -> Result<ZonedDateTime, RecurrenceError> {
        self.cron
            .next_run_date(after)
            .map_err(RecurrenceError::from)
    }
}

/// A rule that `Cron\CronExpression` rejects.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InvalidRecurrenceRule {
    /// The rejected expression.
    pub expression: String,
}

impl fmt::Display for InvalidRecurrenceRule {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "`{}` is not a valid cron expression", self.expression)
    }
}

impl std::error::Error for InvalidRecurrenceRule {}

/// Why a rule has no next run date.
#[derive(Debug)]
pub enum RecurrenceError {
    /// The search gave up: after 1000 candidates, for a `W` day in a month that has none,
    /// or on a value the library cannot step through. The text is the PHP exception's.
    NoRunDate(&'static str),
    /// A date left the range jiff can represent.
    OutOfRange(jiff::Error),
}

impl From<RunDateError> for RecurrenceError {
    fn from(error: RunDateError) -> Self {
        match error {
            RunDateError::Runtime(message) | RunDateError::Propagated(message) => {
                Self::NoRunDate(message)
            }
            RunDateError::Range(error) => Self::OutOfRange(error),
        }
    }
}

impl fmt::Display for RecurrenceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoRunDate(message) => write!(f, "no run date: {message}"),
            Self::OutOfRange(error) => write!(f, "date out of range: {error}"),
        }
    }
}

impl std::error::Error for RecurrenceError {}

/// The window a listing covers, inclusive on both ends, on wall clocks in the application
/// time zone. The bounds are the `start` and `end` query parameters of the events API.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Window {
    /// The first wall clock the window covers, when the request carried a start.
    pub start: Option<DateTime>,
    /// The last wall clock the window covers, when the request carried an end.
    pub end: Option<DateTime>,
}

impl Window {
    /// A window with both bounds.
    pub fn between(start: DateTime, end: DateTime) -> Self {
        Self {
            start: Some(start),
            end: Some(end),
        }
    }
}

/// One entry of a listing: a single event, or one occurrence of a recurring series.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Occurrence<'a> {
    /// The event the occurrence belongs to: the single event itself, or the series.
    pub event: &'a Event,
    /// When this occurrence starts: a wall clock in the application time zone, the way PHP
    /// reads the stored value back (a stored time inside a daylight-saving gap comes back
    /// after the gap).
    pub start_at: DateTime,
    /// When this occurrence ends, if the event has an end; read back the same way.
    pub end_at: Option<DateTime>,
    /// Whether this is an expanded occurrence of a recurring series (`is_recurrence_instance`).
    pub is_recurrence_instance: bool,
    /// The row's creation time, written as ICS `CREATED`. `None` for an occurrence of a
    /// series listed by [`list`]: PHP builds those with `replicate()`, which drops the row's
    /// timestamps, so the ICS export stamps them with the time of the export.
    pub created_at: Option<DateTime>,
    /// The row's update time, written as ICS `LAST-MODIFIED`; `None` like the creation time.
    pub updated_at: Option<DateTime>,
}

/// Why a recurring series was left out of a listing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SkipReason {
    /// The rule is not a cron expression; the series yielded nothing.
    InvalidRule,
    /// The search for the next run date failed after yielding some occurrences. The text is
    /// the PHP exception message.
    RunFailed(&'static str),
}

/// A recurring series a listing does not expand (any further).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkippedSeries<'a> {
    /// The series.
    pub event: &'a Event,
    /// Why it was skipped.
    pub reason: SkipReason,
    /// How many occurrences the series yielded before it was skipped.
    pub occurrences: usize,
}

/// The result of [`list`].
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Listing<'a> {
    /// The occurrences, in the order PHP lists them: by start instant, and on a tie a
    /// single event before a series occurrence.
    pub occurrences: Vec<Occurrence<'a>>,
    /// The recurring series that could not be expanded (any further). PHP drops these
    /// silently; they are reported so a caller can log them.
    pub skipped: Vec<SkippedSeries<'a>>,
}

/// Lists the events visible in `window`, expanding recurring series into occurrences.
///
/// `events` are the rows as the database returns them, in any order; `tz` is the application
/// time zone their wall clocks belong to. A [`Window`] with both bounds is a request that
/// carries both `start` and `end`; any other window lists single events only.
pub fn list<'a>(
    events: &'a [Event],
    window: Window,
    tz: &TimeZone,
) -> Result<Listing<'a>, CalendarError> {
    list_with(events, window, tz, SeriesStamps::Dropped)
}

/// How occurrences of a series carry the series' row timestamps. `ManageCalendarEvents`
/// builds them with `replicate()`, which drops those columns; the public feed clones the
/// series instead and keeps them.
#[derive(Clone, Copy)]
pub(crate) enum SeriesStamps {
    /// `replicate()`: the occurrence has no row timestamps.
    Dropped,
    /// `clone`: the occurrence carries the series' timestamps.
    Kept,
}

/// [`list`] with the PHP caller's way of building occurrences of a series made explicit.
pub(crate) fn list_with<'a>(
    events: &'a [Event],
    window: Window,
    tz: &TimeZone,
    stamps: SeriesStamps,
) -> Result<Listing<'a>, CalendarError> {
    let mut listing = Listing::default();

    // Single events: `whereNull('recurrence_rule')->orderBy('start_at')`, so in start order
    // with the database's order on ties, and inside the window by their stored start
    // (`start_at >= start` and `start_at <= end`, whichever bound is present).
    let mut singles: Vec<&Event> = events
        .iter()
        .filter(|event| event.recurrence_rule.is_none())
        .collect();
    singles.sort_by_key(|event| event.start_at);
    singles.retain(|event| {
        window.start.is_none_or(|start| event.start_at >= start)
            && window.end.is_none_or(|end| event.start_at <= end)
    });
    for event in singles {
        listing.occurrences.push(Occurrence {
            event,
            start_at: php_time::fresh(event.start_at, tz)?.datetime(),
            end_at: event
                .end_at
                .map(|end| php_time::fresh(end, tz))
                .transpose()?
                .map(|z| z.datetime()),
            is_recurrence_instance: false,
            created_at: Some(event.created_at),
            updated_at: Some(event.updated_at),
        });
    }

    // Without both bounds PHP never loads recurring events.
    let Some((window_start, window_end)) = window.start.zip(window.end) else {
        return Ok(listing);
    };

    // Recurring series: `start_at <= end` and either no recurrence end or one that has not
    // passed the window start. Expanded in the order the rows arrive.
    for event in events
        .iter()
        .filter(|event| event.recurrence_rule.is_some())
    {
        if event.start_at > window_end || event.recurrence_end.is_some_and(|end| end < window_start)
        {
            continue;
        }
        expand(event, window_start, window_end, tz, stamps, &mut listing)?;
    }

    // `sortBy('start_at')`: a stable sort by instant. The singles are already in start
    // order, so a single event comes before a series occurrence at the same instant.
    let mut keyed: Vec<(Timestamp, Occurrence<'a>)> = Vec::with_capacity(listing.occurrences.len());
    for occurrence in listing.occurrences.drain(..) {
        keyed.push((
            php_time::fresh(occurrence.start_at, tz)?.timestamp(),
            occurrence,
        ));
    }
    keyed.sort_by_key(|(instant, _)| *instant);
    listing.occurrences = keyed
        .into_iter()
        .map(|(_, occurrence)| occurrence)
        .collect();
    Ok(listing)
}

/// Expands one series into the listing, exactly as `expandRecurringEvents()` does.
fn expand<'a>(
    event: &'a Event,
    window_start: DateTime,
    window_end: DateTime,
    tz: &TimeZone,
    stamps: SeriesStamps,
    listing: &mut Listing<'a>,
) -> Result<(), CalendarError> {
    let rule = event.recurrence_rule.as_deref().unwrap_or_default();
    let Ok(cron) = Cron::parse(rule) else {
        listing.skipped.push(SkippedSeries {
            event,
            reason: SkipReason::InvalidRule,
            occurrences: 0,
        });
        return Ok(());
    };

    // `diffInSeconds` from the stored start to the stored end: an exact number of seconds,
    // kept as the duration of every occurrence. Rows have whole seconds.
    let duration = match event.end_at {
        Some(end) => Some(
            php_time::fresh(end, tz)?.timestamp().as_second()
                - php_time::fresh(event.start_at, tz)?.timestamp().as_second(),
        ),
        None => None,
    };

    let window_end_instant = php_time::fresh(window_end, tz)?;
    let effective_end = match event.recurrence_end {
        // `min($rangeEnd, $recurrenceEnd)` on instants.
        Some(end) => {
            let end = php_time::fresh(end, tz)?;
            if end.timestamp() < window_end_instant.timestamp() {
                end
            } else {
                window_end_instant
            }
        }
        None => window_end_instant,
    };
    // `max($rangeStart, $event->start_at)` on instants.
    let window_start_instant = php_time::fresh(window_start, tz)?;
    let start = php_time::fresh(event.start_at, tz)?;
    let effective_start = if start.timestamp() > window_start_instant.timestamp() {
        start
    } else {
        window_start_instant
    };

    // The cursor starts a minute early so that an occurrence exactly at the effective start
    // is found; every later search starts a minute after the previous occurrence.
    let mut cursor = php_time::plus_seconds(&effective_start, -60)?;
    for produced in 0..OCCURRENCE_LIMIT {
        let next = match cron.next_run_date(&cursor) {
            Ok(next) => next,
            Err(error) => {
                // PHP breaks out of its loop on any throwable and keeps what it found.
                listing.skipped.push(SkippedSeries {
                    event,
                    reason: match RecurrenceError::from(error) {
                        RecurrenceError::NoRunDate(message) => SkipReason::RunFailed(message),
                        RecurrenceError::OutOfRange(error) => {
                            return Err(CalendarError::OutOfRange(error));
                        }
                    },
                    occurrences: produced,
                });
                return Ok(());
            }
        };
        if next.timestamp() > effective_end.timestamp() {
            break;
        }
        let end_at = match duration {
            Some(seconds) => Some(php_time::plus_seconds(&next, seconds)?.datetime()),
            None => None,
        };
        listing.occurrences.push(Occurrence {
            event,
            start_at: next.datetime(),
            end_at,
            is_recurrence_instance: true,
            created_at: (matches!(stamps, SeriesStamps::Kept)).then_some(event.created_at),
            updated_at: (matches!(stamps, SeriesStamps::Kept)).then_some(event.updated_at),
        });
        cursor = php_time::plus_seconds(&next, 60)?;
    }
    Ok(())
}
