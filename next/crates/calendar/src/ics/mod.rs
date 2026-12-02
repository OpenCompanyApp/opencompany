//! The ICS codec: the calendar export, the public feed and the import.
//!
//! Both writers produce the same VEVENT for an occurrence, so they share [`encode`]; the
//! public feed differs from the export only by its `X-WR-CALNAME` line. The format is the
//! one the PHP code emits, kept byte for byte, because feeds are cached by calendar clients
//! and compared in conformance fixtures:
//!
//! * lines end in CRLF and are **not** folded, however long they get;
//! * text escapes `\`, `;`, `,` and newlines in that order, and drops carriage returns;
//! * a timed `DTSTART`/`DTEND` is written in UTC; an all-day one as `VALUE=DATE`, with the
//!   exclusive end date (the stored end plus one day);
//! * an occurrence of a recurring series gets its wall-clock start in its `UID`;
//! * there is no `RRULE` and no `DTSTAMP`: the PHP code expands every series into one
//!   VEVENT per occurrence and stamps the event with `CREATED`/`LAST-MODIFIED` from the row.
//!   An occurrence built with `replicate()` has no row timestamps, so PHP stamps it with the
//!   time of the export; the caller passes that time in [`IcsOptions::now`], which keeps the
//!   output deterministic.

mod import;

use crate::error::CalendarError;
use crate::expansion::{Listing, Occurrence};
use crate::php_time;
use jiff::civil::{Date, DateTime};
use jiff::tz::{Offset, TimeZone};
use jiff::{Span, Timestamp};

pub use import::{ImportedEvent, import};

/// The lines every OpenCompany calendar starts with, in order.
const HEADER: [&str; 5] = [
    "BEGIN:VCALENDAR",
    "VERSION:2.0",
    "PRODID:-//OpenCompany//Calendar//EN",
    "CALSCALE:GREGORIAN",
    "METHOD:PUBLISH",
];

/// Which calendar to write.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Calendar<'a> {
    /// `ManageCalendarEvents::exportIcs()`: no calendar name.
    Export,
    /// `CalendarFeedController::feed()`: adds an `X-WR-CALNAME` line, written as
    /// `OpenCompany` when the feed has no name.
    Feed {
        /// The feed's name, if it has one.
        name: Option<&'a str>,
    },
}

/// What the writer needs to know beyond the listing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IcsOptions<'a> {
    /// Which calendar to write.
    pub calendar: Calendar<'a>,
    /// The time of the export, a wall clock in the application time zone. It is written as
    /// `CREATED`/`LAST-MODIFIED` of an occurrence that carries no row timestamps.
    pub now: DateTime,
}

/// Writes a listing as an iCalendar file.
///
/// With [`Calendar::Export`] this is `ManageCalendarEvents::exportIcs()`, with
/// [`Calendar::Feed`] it is `CalendarFeedController::feed()`. The occurrences are written in
/// the order the listing has them.
pub fn encode(
    listing: &Listing<'_>,
    tz: &TimeZone,
    options: &IcsOptions<'_>,
) -> Result<String, CalendarError> {
    let mut out = String::new();
    for line in HEADER {
        out.push_str(line);
        out.push_str("\r\n");
    }
    if let Calendar::Feed { name } = options.calendar {
        out.push_str("X-WR-CALNAME:");
        // `$feed->name ?? 'OpenCompany'`: only a missing name falls back; an empty one stays.
        out.push_str(&escape(name.unwrap_or("OpenCompany")));
        out.push_str("\r\n");
    }
    for occurrence in &listing.occurrences {
        encode_vevent(&mut out, occurrence, tz, options.now)?;
    }
    out.push_str("END:VCALENDAR\r\n");
    Ok(out)
}

/// Writes one occurrence as a VEVENT, the port of `eventToIcsLines()`.
fn encode_vevent(
    out: &mut String,
    occurrence: &Occurrence<'_>,
    tz: &TimeZone,
    now: DateTime,
) -> Result<(), CalendarError> {
    let event = occurrence.event;
    out.push_str("BEGIN:VEVENT\r\nUID:");
    out.push_str(&event.id);
    // Only an occurrence of a series carries its start in the UID.
    if event.recurrence_rule.is_some() {
        out.push('-');
        out.push_str(&php_local_stamp(occurrence.start_at));
    }
    out.push_str("@opencompany\r\n");

    if event.all_day {
        out.push_str("DTSTART;VALUE=DATE:");
        out.push_str(&php_date(occurrence.start_at.date()));
        out.push_str("\r\n");
        if let Some(end) = occurrence.end_at {
            // ICS all-day DTEND is exclusive; OpenCompany stores the inclusive date.
            let next_day = end
                .checked_add(Span::new().days(1))
                .map_err(CalendarError::OutOfRange)?;
            out.push_str("DTEND;VALUE=DATE:");
            out.push_str(&php_date(next_day.date()));
            out.push_str("\r\n");
        }
    } else {
        out.push_str("DTSTART:");
        out.push_str(&php_utc_stamp(occurrence.start_at, tz)?);
        out.push_str("\r\n");
        if let Some(end) = occurrence.end_at {
            out.push_str("DTEND:");
            out.push_str(&php_utc_stamp(end, tz)?);
            out.push_str("\r\n");
        }
    }

    out.push_str("SUMMARY:");
    out.push_str(&escape(&event.title));
    out.push_str("\r\n");
    // PHP's `if ($event->description)`: `None`, "" and "0" all leave the line out.
    for (line, text) in [
        ("DESCRIPTION", &event.description),
        ("LOCATION", &event.location),
    ] {
        if let Some(text) = text
            .as_ref()
            .filter(|text| !text.is_empty() && text.as_str() != "0")
        {
            out.push_str(line);
            out.push(':');
            out.push_str(&escape(text));
            out.push_str("\r\n");
        }
    }

    for attendee in &event.attendees {
        out.push_str("ATTENDEE;CN=");
        out.push_str(&escape(attendee.name.as_deref().unwrap_or("Unknown")));
        out.push_str(":mailto:");
        out.push_str(attendee.email.as_deref().unwrap_or("noreply@opencompany"));
        out.push_str("\r\n");
    }

    out.push_str("CREATED:");
    out.push_str(&php_utc_stamp(occurrence.created_at.unwrap_or(now), tz)?);
    out.push_str("\r\nLAST-MODIFIED:");
    out.push_str(&php_utc_stamp(occurrence.updated_at.unwrap_or(now), tz)?);
    out.push_str("\r\nEND:VEVENT\r\n");
    Ok(())
}

/// The port of `escapeIcsText()`: PHP applies these replacements one after another, so a
/// backslash introduced by a later replacement is never escaped again.
fn escape(text: &str) -> String {
    text.replace('\\', "\\\\")
        .replace(';', "\\;")
        .replace(',', "\\,")
        .replace('\n', "\\n")
        .replace('\r', "")
}

/// The port of `unescapeIcsText()`, also one replacement after another. The order is PHP's,
/// so `\\n` (an escaped backslash followed by `n`) comes out as a backslash and a newline.
fn unescape(text: &str) -> String {
    text.replace("\\n", "\n")
        .replace("\\,", ",")
        .replace("\\;", ";")
        .replace("\\\\", "\\")
}

/// `format('Ymd')` on a civil date.
fn php_date(date: Date) -> String {
    format!(
        "{}{:02}{:02}",
        php_year(date.year()),
        date.month(),
        date.day()
    )
}

/// `format('Ymd\THis')` on a wall clock.
fn php_local_stamp(wall: DateTime) -> String {
    format!(
        "{}{:02}{:02}T{:02}{:02}{:02}",
        php_year(wall.year()),
        wall.month(),
        wall.day(),
        wall.hour(),
        wall.minute(),
        wall.second()
    )
}

/// `->utc()->format('Ymd\THis\Z')` on a wall clock in the application time zone.
fn php_utc_stamp(wall: DateTime, tz: &TimeZone) -> Result<String, CalendarError> {
    let instant: Timestamp = php_time::fresh(wall, tz)?.timestamp();
    Ok(format!(
        "{}Z",
        php_local_stamp(Offset::UTC.to_datetime(instant))
    ))
}

/// `format('Y')`: at least four digits, the sign in front of the padding.
fn php_year(year: i16) -> String {
    if year < 0 {
        format!("-{:04}", -i32::from(year))
    } else {
        format!("{year:04}")
    }
}
