//! The ICS import: the port of `ManageCalendarEvents::importIcsContent()`.
//!
//! PHP reads a deliberately small subset of RFC 5545, and this is that subset, with its
//! quirks, because an imported file must produce the same events as before:
//!
//! * folded lines are joined (a CRLF or LF followed by one space or tab is removed);
//! * only the text between a `BEGIN:VEVENT` and an `END:VEVENT` line is read, each line is
//!   trimmed, and a property without a colon is ignored;
//! * a later property with the same name replaces an earlier one; names are compared without
//!   case; only `SUMMARY`, `DTSTART`, `DTEND`, `DESCRIPTION` and `LOCATION` are used;
//! * an event without a title, or without a usable `DTSTART`, is skipped silently;
//! * a `DTSTART` whose parameters contain `VALUE=DATE` makes the event all-day, which
//!   `VALUE=DATE-TIME` also satisfies; an all-day `DTEND` is exclusive and one day is taken
//!   off it, as OpenCompany stores the inclusive date;
//! * a date-time is accepted with or without `Z` and read as UTC; an impossible one rolls
//!   over the calendar as PHP's `createFromFormat()` does (February 30th becomes March 2nd),
//!   while an impossible bare date is refused, as the database refused it.
//!
//! Timed values are converted from UTC to the application time zone. PHP stored the UTC text
//! as-is, which comes to the same thing in the only time zone it configures (UTC).

use super::unescape;
use crate::error::CalendarError;
use jiff::civil::{Date, DateTime};
use jiff::tz::{Offset, TimeZone};
use jiff::{SignedDuration, Span, Timestamp, ZonedDateTime};

/// An event read from an ICS file, ready to be stored.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportedEvent {
    /// `SUMMARY`, unescaped.
    pub title: String,
    /// `DESCRIPTION`, unescaped; an empty string when absent, as PHP stores it.
    pub description: String,
    /// `LOCATION`, unescaped; an empty string when absent.
    pub location: String,
    /// When the event starts: midnight of its date for an all-day event, else the UTC
    /// `DTSTART` converted to the application time zone.
    pub start_at: DateTime,
    /// The inclusive end: midnight of the last day for an all-day event, else the converted
    /// `DTEND`; `None` when the file has none.
    pub end_at: Option<DateTime>,
    /// Whether the event was read as an all-day event.
    pub all_day: bool,
}

/// Reads the VEVENTs of an ICS file as events.
pub fn import(content: &str, tz: &TimeZone) -> Result<Vec<ImportedEvent>, CalendarError> {
    let mut events = Vec::new();
    for properties in parse_vevents(content) {
        let title = unescape(properties.value("SUMMARY").unwrap_or_default());
        if title.is_empty() {
            continue;
        }
        // `str_contains($startParams, 'VALUE=DATE')`.
        let all_day = properties
            .params("DTSTART")
            .unwrap_or_default()
            .contains("VALUE=DATE");
        let Some(start) = parse_ics_date(properties.value("DTSTART"), all_day, "DTSTART")? else {
            continue;
        };
        // `$endRaw ? … : null`: PHP treats an empty and a zero value as absent.
        let mut end = match properties.value("DTEND").filter(|value| php_truthy(value)) {
            Some(value) => parse_ics_date(Some(value), all_day, "DTEND")?,
            None => None,
        };
        if all_day {
            // ICS all-day DTEND is exclusive; OpenCompany stores the inclusive date.
            end = end.map(IcsDate::previous_day).transpose()?;
        }
        events.push(ImportedEvent {
            title,
            description: unescape(properties.value("DESCRIPTION").unwrap_or_default()),
            location: unescape(properties.value("LOCATION").unwrap_or_default()),
            start_at: start.wall_clock(tz)?,
            end_at: match end {
                Some(end) => Some(end.wall_clock(tz)?),
                None => None,
            },
            all_day,
        });
    }
    Ok(events)
}

/// A date or date-time read from an ICS property value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum IcsDate {
    /// `YYYYMMDD`, a `VALUE=DATE`.
    Day(Date),
    /// `YYYYMMDDTHHMMSS` with an optional `Z`, read as UTC.
    Utc(Timestamp),
}

impl IcsDate {
    /// The day before this date, as `Carbon::parse(…)->subDay()->toDateString()` reduces the
    /// all-day end. A date-time loses a day where it was read, in UTC.
    fn previous_day(self) -> Result<Self, CalendarError> {
        match self {
            Self::Day(date) => date
                .checked_add(Span::new().days(-1))
                .map(Self::Day)
                .map_err(CalendarError::OutOfRange),
            Self::Utc(instant) => instant
                .checked_sub(SignedDuration::from_secs(86_400))
                .map(|earlier| Self::Day(Offset::UTC.to_datetime(earlier).date()))
                .map_err(CalendarError::OutOfRange),
        }
    }

    /// The value as a wall clock in `tz`: a date is midnight of that day; an instant is
    /// converted.
    fn wall_clock(self, tz: &TimeZone) -> Result<DateTime, CalendarError> {
        match self {
            Self::Day(date) => Ok(date.at(0, 0, 0, 0)),
            Self::Utc(instant) => Ok(ZonedDateTime::new(instant, tz.clone()).datetime()),
        }
    }
}

/// The port of `parseIcsDate()`: `Ok(None)` when the value is not a date this reader knows.
fn parse_ics_date(
    value: Option<&str>,
    date_only: bool,
    property: &str,
) -> Result<Option<IcsDate>, CalendarError> {
    // `if (! $value) return null;`
    let Some(value) = value.filter(|value| php_truthy(value)) else {
        return Ok(None);
    };
    if date_only && let Some(date) = digits(value, &[4, 2, 2]) {
        // PHP hands the text on as `Y-m-d` and the database rejects a date that does not
        // exist; refuse it here.
        let date = Date::new(
            i16::try_from(date[0]).map_err(|_| invalid_date(property, value))?,
            i8::try_from(date[1]).map_err(|_| invalid_date(property, value))?,
            i8::try_from(date[2]).map_err(|_| invalid_date(property, value))?,
        )
        .map_err(|_| invalid_date(property, value))?;
        return Ok(Some(IcsDate::Day(date)));
    }
    let body = value.strip_suffix('Z').unwrap_or(value);
    if body.len() == 15
        && body.as_bytes()[8] == b'T'
        && let (Some(date), Some(time)) = (
            digits(&body[..8], &[4, 2, 2]),
            digits(&body[9..], &[2, 2, 2]),
        )
    {
        return rollover(&date, &time, property, value).map(|instant| Some(IcsDate::Utc(instant)));
    }
    Ok(None)
}

/// Lays a (year, month, day) date and an (hour, minute, second) time on the calendar the way
/// PHP's `createFromFormat('Y-m-d H:i:s', …, 'UTC')` does: an out-of-range month rolls into
/// the neighbouring year, day 0 is the last day before the month, and any overflow in the
/// date or the time carries forward.
fn rollover(
    date: &[i64],
    time: &[i64],
    property: &str,
    value: &str,
) -> Result<Timestamp, CalendarError> {
    let (year, month, day) = (date[0], date[1], date[2]);
    let (year, month) = if month == 0 {
        (year - 1, 12)
    } else {
        (year + (month - 1) / 12, (month - 1) % 12 + 1)
    };
    let first = Date::new(
        i16::try_from(year).map_err(|_| invalid_date(property, value))?,
        i8::try_from(month).map_err(|_| invalid_date(property, value))?,
        1,
    )
    .map_err(CalendarError::OutOfRange)?;
    let first_midnight = TimeZone::UTC
        .to_ambiguous_timestamp(first.at(0, 0, 0, 0))
        .unambiguous()
        .map_err(CalendarError::OutOfRange)?
        .as_second();
    let seconds = first_midnight + (day - 1) * 86_400 + time[0] * 3_600 + time[1] * 60 + time[2];
    Timestamp::from_second(seconds).map_err(CalendarError::OutOfRange)
}

/// Splits `value` into runs of ASCII digits of the given lengths and parses them.
fn digits(value: &str, lengths: &[usize]) -> Option<Vec<i64>> {
    if !value.bytes().all(|byte| byte.is_ascii_digit())
        || value.len() != lengths.iter().sum::<usize>()
    {
        return None;
    }
    let mut rest = value;
    let mut parts = Vec::with_capacity(lengths.len());
    for &length in lengths {
        let (head, tail) = rest.split_at(length);
        parts.push(head.parse().ok()?);
        rest = tail;
    }
    Some(parts)
}

/// PHP's truthiness for a string: `""` and `"0"` are false.
fn php_truthy(value: &str) -> bool {
    !value.is_empty() && value != "0"
}

fn invalid_date(property: &str, value: &str) -> CalendarError {
    CalendarError::InvalidIcsDate {
        property: property.to_string(),
        value: value.to_string(),
    }
}

/// The properties of one VEVENT, keyed by upper-cased property name.
struct Properties {
    entries: Vec<(String, String, String)>,
}

impl Properties {
    /// The value of the last property with this upper-cased name.
    fn value(&self, name: &str) -> Option<&str> {
        self.entries
            .iter()
            .rev()
            .find(|(key, _, _)| key == name)
            .map(|(_, value, _)| value.as_str())
    }

    /// The upper-cased text before the colon of the last property with this name.
    fn params(&self, name: &str) -> Option<&str> {
        self.entries
            .iter()
            .rev()
            .find(|(key, _, _)| key == name)
            .map(|(_, _, params)| params.as_str())
    }

    /// `$currentEvent[$propertyName] = […]`: a later property replaces an earlier one.
    fn insert(&mut self, name: String, value: String, params: String) {
        self.entries.retain(|(key, _, _)| *key != name);
        self.entries.push((name, value, params));
    }
}

/// The port of `parseIcsEvents()`: the VEVENT blocks of `content`, each as its properties.
fn parse_vevents(content: &str) -> Vec<Properties> {
    let lines = unfold(content).replace("\r\n", "\n");
    let mut events = Vec::new();
    let mut current: Option<Properties> = None;
    for raw in lines.split('\n') {
        let line = php_trim(raw);
        if line == "BEGIN:VEVENT" {
            // A second BEGIN while one is open starts over.
            current = Some(Properties {
                entries: Vec::new(),
            });
            continue;
        }
        if line == "END:VEVENT" {
            if let Some(event) = current.take() {
                events.push(event);
            }
            continue;
        }
        let Some(event) = current.as_mut() else {
            continue;
        };
        let Some(colon) = line.find(':') else {
            continue;
        };
        let property = &line[..colon];
        let name = property.split(';').next().unwrap_or_default();
        event.insert(
            name.to_ascii_uppercase(),
            line[colon + 1..].to_string(),
            property.to_ascii_uppercase(),
        );
    }
    events
}

/// `preg_replace('/\r?\n[ \t]/', '', $content)`: a CRLF or LF followed by one space or tab
/// disappears, both the line break and the whitespace.
fn unfold(content: &str) -> String {
    let bytes = content.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let (newline_len, next) = match bytes[i] {
            b'\r' if bytes.get(i + 1) == Some(&b'\n') => (2, i + 2),
            b'\n' => (1, i + 1),
            _ => (0, i),
        };
        if newline_len > 0 && matches!(bytes.get(next), Some(b' ' | b'\t')) {
            i = next + 1;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    // Only ASCII bytes were removed, so the input's UTF-8 validity is preserved.
    String::from_utf8(out)
        .unwrap_or_else(|error| String::from_utf8_lossy(error.as_bytes()).into_owned())
}

/// PHP's `trim()`: removes spaces, tabs, line breaks, NULs and vertical tabs from both ends.
fn php_trim(line: &str) -> &str {
    line.trim_matches([' ', '\t', '\n', '\r', '\0', '\x0b'])
}
