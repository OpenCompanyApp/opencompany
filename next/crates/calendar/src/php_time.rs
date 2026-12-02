//! PHP `DateTime` semantics the calendar code depends on, rebuilt on jiff.
//!
//! OpenCompany's PHP calendar code evaluates recurrence rules and formats events with PHP
//! `DateTime`/Carbon objects in the application time zone. The database stores naive
//! wall-clock values, so every rule is evaluated on wall-clock time and converted to an
//! instant only for comparisons and for the UTC form written to an ICS file.
//!
//! PHP (timelib 2022.17, as bundled with PHP 8.4) converts a wall clock to an instant in
//! `do_adjust_timezone()`, and the result depends on whether the conversion starts from a
//! bare string or from an object that already sits at an instant:
//!
//! * **Fresh parse** (`new DateTime($wall, $tz)`, `Carbon::parse`): read the wall clock as
//!   if it were UTC, take the offset in effect at that reading, and use the offset in effect
//!   one correction earlier unless the two differ across a transition boundary. A gap
//!   resolves to the instant after it; a repeated time resolves to the occurrence that keeps
//!   the as-UTC reading's offset, which is the later one for zones at or east of UTC such as
//!   Europe/Amsterdam and the earlier one for zones west of UTC such as America/New_York.
//! * **Relative modification** (`modify()`, `setTime()`, calendar-unit `DateInterval`s): the
//!   same conversion, then a second correction when the object's own type is flagged as
//!   daylight-saving time and the as-UTC reading is not (or the mirror image for zones west
//!   of UTC). A repeated time therefore keeps the object's current offset.
//! * **Real time** (`new DateInterval('PT…')`, Carbon `addSeconds()`/`addMinute()`, and the
//!   cron library's `timezoneSafeModify`): the instant moves by the exact duration and the
//!   wall clock is whatever the zone says afterwards.
//!
//! The daylight-saving flag is read from jiff's bundled time zone database (IANA 2026f);
//! PHP reads the host's system copy. The two agreed on every zone of the differential corpus
//! the port was validated against, 36 zones including the negative-DST ones (Europe/Dublin,
//! Africa/Casablanca), and drift apart only when IANA changes a zone's rules between releases.
//!
//! Every value produced here is canonical: its offset is the one in effect at its instant,
//! which is the state PHP leaves an object in after any of the operations above. Jiff range
//! errors (years outside `-9999..=9999`) surface as `Err`; nothing panics.

use jiff::civil::{Date, DateTime, Weekday};
use jiff::tz::{Dst, TimeZone, TimeZoneTransition};
use jiff::{SignedDuration, Span, Timestamp, ToSpan, ZonedDateTime};

/// A wall clock pinned to an instant in a named zone, in the canonical state PHP shows
/// after any operation.
pub(crate) type Zdt = ZonedDateTime;

/// Result of the conversions in this module; the error is jiff's range error, reachable
/// only through dates at the edge of the supported year range.
pub(crate) type Result<T, E = jiff::Error> = std::result::Result<T, E>;

/// The look-around `do_adjust_timezone()` uses to catch a transition it would otherwise miss.
const LOOK_AROUND: i64 = 7200;

/// PHP `new DateTime($wall, $tz)`: converts a wall clock in `tz` to an instant.
pub(crate) fn fresh(wall: DateTime, tz: &TimeZone) -> Result<Zdt> {
    Ok(ZonedDateTime::new(
        adjust_timezone(wall, None, tz)?,
        tz.clone(),
    ))
}

/// PHP `modify()`, `setTime()` and calendar-unit `DateInterval`s: moves the wall clock of
/// `current` to `wall` the way an object already sitting at `current` would.
pub(crate) fn resolve(wall: DateTime, current: &Zdt) -> Result<Zdt> {
    let tz = current.time_zone();
    Ok(ZonedDateTime::new(
        adjust_timezone(wall, Some(current), tz)?,
        tz.clone(),
    ))
}

/// timelib's `do_adjust_timezone()` for a named zone: the instant of a wall clock that is
/// currently stored as if it were UTC (`wall`), optionally starting from an object whose
/// type is the one in effect at `base`. This is the single place a wall clock becomes an
/// instant; see the module docs for what it does.
fn adjust_timezone(wall: DateTime, base: Option<&Zdt>, tz: &TimeZone) -> Result<Timestamp> {
    let reading = read_as_utc(wall)?;
    let current = zone_period(tz, reading);
    let after = zone_period(tz, shift(reading, -current.offset)?);
    let mut actual = after;
    // "Make sure we're not missing a DST change because we don't know the actual offset yet."
    // Only an object that already sits in the zone knows its own daylight-saving flag.
    if current.offset == after.offset
        && let Some(base) = base
    {
        let base_is_dst = zone_period(tz, base.timestamp()).is_dst;
        if current.offset >= 0 && base_is_dst && !current.is_dst {
            // Zone at or east of UTC: the local time read as UTC leaves DST before the
            // actual local time, so look two hours further back.
            let earlier = zone_period(tz, shift(reading, -current.offset - LOOK_AROUND)?);
            let earlier_instant = shift(reading, -earlier.offset)?;
            let before_period_start = after.start.is_some_and(|start| earlier_instant < start);
            if earlier.offset != after.offset && before_period_start {
                actual = earlier;
            }
        } else if current.offset <= 0 && current.is_dst && !base_is_dst {
            // Zone west of UTC: the local time read as UTC leaves DST after the actual
            // local time, so look two hours further ahead.
            let later = zone_period(tz, shift(reading, -current.offset + LOOK_AROUND)?);
            let later_instant = shift(reading, -later.offset)?;
            let inside_later_period = later.start.is_none_or(|start| later_instant >= start);
            if later.offset != after.offset && inside_later_period {
                actual = later;
            }
        }
    }
    // The corrected instant falls on the far side of the transition that the reading's
    // offset is still valid for: the reading itself is inside the transition.
    let corrected = shift(reading, -actual.offset)?;
    let in_transition = match actual.start {
        Some(start) => {
            let boundary = shift(start, current.offset - actual.offset)?;
            boundary <= corrected && corrected < start
        }
        None => false,
    };
    let offset = if current.offset != actual.offset && !in_transition {
        actual.offset
    } else {
        current.offset
    };
    shift(reading, -offset)
}

/// `modify("+N days")` and `add(new DateInterval('PnD'))`: the calendar moves while the
/// time of day stays on the wall clock.
pub(crate) fn plus_days_clock(current: &Zdt, days: i64) -> Result<Zdt> {
    let wall = current.datetime().checked_add(Span::new().days(days))?;
    resolve(wall, current)
}

/// `addYear()`/`subYear()`: the calendar moves a whole number of years while the time of
/// day stays on the wall clock. A day the target year lacks (February 29th) rolls over into
/// March, as PHP's normalisation does; jiff's own year arithmetic clamps instead.
pub(crate) fn plus_years_clock(current: &Zdt, years: i64) -> Result<Zdt> {
    let dt = current.datetime();
    let year =
        i32::from(dt.year()) + i32::try_from(years).map_err(|_| out_of_range("year offset"))?;
    let year = i16::try_from(year).map_err(|_| out_of_range("year"))?;
    let first_of_month = Date::new(year, dt.month(), 1)?;
    let wall = first_of_month
        .checked_add(Span::new().days(i64::from(dt.day()) - 1))?
        .at(dt.hour(), dt.minute(), dt.second(), dt.subsec_nanosecond());
    resolve(wall, current)
}

/// Jiff's error for a value outside the range it can represent.
fn out_of_range(what: &str) -> jiff::Error {
    jiff::Error::from_args(format_args!("{what} is out of range"))
}

/// `modify('first day of next month')`: the first day of the following month at the same
/// wall-clock time.
pub(crate) fn first_day_of_next_month(current: &Zdt) -> Result<Zdt> {
    let dt = current.datetime();
    // Day 1 of this month plus one month is day 1 of the next one, whatever today's day is.
    let first_of_month = Date::new(dt.year(), dt.month(), 1)?;
    let wall = first_of_month.checked_add(Span::new().months(1))?.at(
        dt.hour(),
        dt.minute(),
        dt.second(),
        dt.subsec_nanosecond(),
    );
    resolve(wall, current)
}

/// `setTime($hour, $minute)`: sets the wall-clock hour and minute and zeroes the seconds.
pub(crate) fn set_time(current: &Zdt, hour: i8, minute: i8) -> Result<Zdt> {
    let dt = current.datetime();
    let wall = DateTime::new(dt.year(), dt.month(), dt.day(), hour, minute, 0, 0)?;
    resolve(wall, current)
}

/// Real time: `new DateInterval('PT…')`, Carbon `addSeconds()`/`addMinute()`, and the cron
/// library's `timezoneSafeModify`, which modifies in UTC and converts back.
pub(crate) fn plus_seconds(current: &Zdt, seconds: i64) -> Result<Zdt> {
    current.checked_add(SignedDuration::from_secs(seconds))
}

/// Drops the seconds of the minute, as `DateTime::createFromFormat('!Y-m-d H:iO', …)` does
/// at the start of the cron library's search. Offsets are whole minutes, so the seconds of
/// the wall clock are the seconds of the instant.
pub(crate) fn start_of_minute(current: &Zdt) -> Result<Zdt> {
    let second = current.timestamp().as_second();
    let ts = Timestamp::from_second(second - second.rem_euclid(60))?;
    Ok(ZonedDateTime::new(ts, current.time_zone().clone()))
}

/// `format('I')`: whether the type in effect at `date`'s instant is flagged as daylight-saving
/// time. See the module docs for where the flag comes from.
pub(crate) fn is_dst(date: &Zdt) -> bool {
    date.time_zone().to_offset_info(date.timestamp()).dst() == Dst::Yes
}

/// `format('w')`: the day of the week as PHP numbers it, Sunday = 0 through Saturday = 6.
pub(crate) fn weekday_php(date: &Zdt) -> i64 {
    match date.weekday() {
        Weekday::Sunday => 0,
        Weekday::Monday => 1,
        Weekday::Tuesday => 2,
        Weekday::Wednesday => 3,
        Weekday::Thursday => 4,
        Weekday::Friday => 5,
        Weekday::Saturday => 6,
    }
}

/// `format('N')`: the ISO 8601 day of the week, Monday = 1 through Sunday = 7.
pub(crate) fn weekday_iso(date: &Zdt) -> i64 {
    match date.weekday() {
        Weekday::Monday => 1,
        Weekday::Tuesday => 2,
        Weekday::Wednesday => 3,
        Weekday::Thursday => 4,
        Weekday::Friday => 5,
        Weekday::Saturday => 6,
        Weekday::Sunday => 7,
    }
}

/// The latest offset transition of `tz` at or before `ts`, or `None` when the zone has had
/// none.
pub(crate) fn last_transition_at_or_before(
    tz: &TimeZone,
    ts: Timestamp,
) -> Option<TimeZoneTransition<'_>> {
    // `preceding` yields transitions strictly before its argument, so one second of slack
    // includes a transition that starts exactly at `ts`.
    let after = ts.checked_add(1.second()).ok()?;
    tz.preceding(after).next()
}

/// What `timelib_fetch_timezone_offset()` reports for an instant: the offset in effect,
/// whether its type is flagged as daylight-saving time, and the instant the offset period
/// started (`None` before a zone's first transition, timelib's `INT64_MIN`).
#[derive(Clone, Copy)]
struct ZonePeriod {
    offset: i64,
    is_dst: bool,
    start: Option<Timestamp>,
}

fn zone_period(tz: &TimeZone, ts: Timestamp) -> ZonePeriod {
    let info = tz.to_offset_info(ts);
    ZonePeriod {
        offset: i64::from(info.offset().seconds()),
        is_dst: info.dst() == Dst::Yes,
        start: last_transition_at_or_before(tz, ts).map(|transition| transition.timestamp()),
    }
}

/// Reads a wall clock as if it were UTC: PHP stores a wall clock in `sse` in this form
/// before `do_adjust_timezone()` turns it into a real instant.
fn read_as_utc(wall: DateTime) -> Result<Timestamp> {
    TimeZone::UTC.to_ambiguous_timestamp(wall).unambiguous()
}

fn shift(ts: Timestamp, seconds: i64) -> Result<Timestamp> {
    ts.checked_add(SignedDuration::from_secs(seconds))
}
