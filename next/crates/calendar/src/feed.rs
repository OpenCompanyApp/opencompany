//! The public feed: the port of `CalendarFeedController::feed()`.
//!
//! The controller lists a user's events over a window it derives from the request time, 30
//! days back to a year ahead, expands recurring series into occurrences like
//! [`list`](crate::list) does, and writes them with the calendar's name. One detail differs
//! from the events API: the controller builds occurrences with `clone` instead of
//! `replicate()`, so they keep the series' row timestamps and the feed stamps them with
//! those rather than with the time of the request.
//!
//! The controller never reads a clock here: the caller passes the request time, which keeps
//! a feed reproducible and testable.

use crate::error::CalendarError;
use crate::event::Event;
use crate::expansion::{Listing, SeriesStamps, Window, list_with};
use crate::php_time;
use jiff::civil::DateTime;
use jiff::tz::TimeZone;

/// The window a feed covers, as the controller derives it from the request time: 30 days
/// back to a year ahead, on the wall clock. Both moves are calendar arithmetic, so the
/// window keeps its time of day across daylight-saving transitions.
pub fn window(now: DateTime, tz: &TimeZone) -> Result<Window, CalendarError> {
    let now = php_time::fresh(now, tz)?;
    let start = php_time::plus_days_clock(&now, -30)?.datetime();
    let end = php_time::plus_years_clock(&now, 1)?.datetime();
    Ok(Window::between(start, end))
}

/// The events a feed shows, in feed order: the window of [`window`] applied like the events
/// API does, with occurrences keeping their series' timestamps.
pub fn listing<'a>(
    events: &'a [Event],
    now: DateTime,
    tz: &TimeZone,
) -> Result<Listing<'a>, CalendarError> {
    let window = window(now, tz)?;
    list_with(events, window, tz, SeriesStamps::Kept)
}
