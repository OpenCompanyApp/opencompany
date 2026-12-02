//! Field validation and matching for the cron port ([`super`]).
//!
//! Every function here mirrors one method of `Cron\CronExpression`'s field classes
//! (`AbstractField`, `MinutesField`, `HoursField`, `DayOfMonthField`, `MonthField`,
//! `DayOfWeekField`) and keeps its quirks, because a stored rule must match the same minutes
//! after the port:
//!
//! * values stay PHP strings until the moment they are cast, so `1e1`, `+5` and `007` are
//!   accepted wherever an integer is, and cast with PHP's rules;
//! * a step larger than the field's range wraps onto `step % count` (`*/70` on minutes means
//!   minute 10);
//! * `5-0` on the day of week never matches, `0-2` is Sunday to Tuesday and `0-7` is every
//!   day, because the value picks ISO or PHP weekday numbering by whether it contains a `7`;
//! * `W` means the weekday nearest to a day of the month, and the search fails in a month
//!   that has no such day (February for `30W`).
//!
//! The hour search carries the library's own daylight-saving heuristics: a match is
//! accepted one hour off around a transition, and the jump to the next allowed hour corrects
//! itself when the move crossed a transition. Both read the zone's daylight-saving flag,
//! which jiff reports from its bundled database (see [`crate::php_time`] for how that
//! relates to the flag PHP reads).

use super::{DAY, HOUR, MINUTE, MONTH, RunDateError, WEEKDAY};
use crate::php_text;
use crate::php_time::{self, Zdt};
use jiff::civil::{Date, DateTime, Weekday};
use jiff::{Span, Timestamp};
use std::borrow::Cow;
use std::cmp::Ordering;

/// One of the five cron fields.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    /// Minute of the hour, 0-59.
    Minute,
    /// Hour of the day, 0-23.
    Hour,
    /// Day of the month, 1-31, plus `L` (last day) and `nW` (nearest weekday).
    DayOfMonth,
    /// Month of the year, 1-12 or `JAN`-`DEC`.
    Month,
    /// Day of the week, 0-7 (0 and 7 are Sunday) or `MON`-`SUN`, plus `nL` and `n#m`.
    DayOfWeek,
}

impl Kind {
    /// The fields in the order `CronExpression` checks them, without the year field it no
    /// longer has a type for: month, day of month, day of week, hour, minute.
    pub(crate) const CHECK_ORDER: [Kind; 5] = [
        Kind::Month,
        Kind::DayOfMonth,
        Kind::DayOfWeek,
        Kind::Hour,
        Kind::Minute,
    ];

    /// The field at a `CronExpression` position, or `None` for a sixth field.
    pub(crate) fn at(position: usize) -> Option<Kind> {
        match position {
            MINUTE => Some(Kind::Minute),
            HOUR => Some(Kind::Hour),
            DAY => Some(Kind::DayOfMonth),
            MONTH => Some(Kind::Month),
            WEEKDAY => Some(Kind::DayOfWeek),
            _ => None,
        }
    }

    /// The `CronExpression` position of the field.
    pub(crate) fn position(self) -> usize {
        match self {
            Kind::Minute => MINUTE,
            Kind::Hour => HOUR,
            Kind::DayOfMonth => DAY,
            Kind::Month => MONTH,
            Kind::DayOfWeek => WEEKDAY,
        }
    }

    /// `rangeStart` and `rangeEnd` of the field.
    fn range(self) -> (i64, i64) {
        match self {
            Kind::Minute => (0, 59),
            Kind::Hour => (0, 23),
            Kind::DayOfMonth => (1, 31),
            Kind::Month => (1, 12),
            Kind::DayOfWeek => (0, 7),
        }
    }

    /// The month or weekday names of a field with their decimal keys.
    fn literals(self) -> &'static [(&'static str, &'static str)] {
        match self {
            Kind::Month => &[
                ("JAN", "1"),
                ("FEB", "2"),
                ("MAR", "3"),
                ("APR", "4"),
                ("MAY", "5"),
                ("JUN", "6"),
                ("JUL", "7"),
                ("AUG", "8"),
                ("SEP", "9"),
                ("OCT", "10"),
                ("NOV", "11"),
                ("DEC", "12"),
            ],
            Kind::DayOfWeek => &[
                ("MON", "1"),
                ("TUE", "2"),
                ("WED", "3"),
                ("THU", "4"),
                ("FRI", "5"),
                ("SAT", "6"),
                ("SUN", "7"),
            ],
            _ => &[],
        }
    }
}

/// `validate()`: whether the field accepts `value`, including the `L`, `W` and `#` forms of
/// the day fields.
pub(crate) fn validate(kind: Kind, value: &str) -> bool {
    let basic = validate_basic(kind, value);
    match kind {
        // `AbstractField::validate()`, which also covers minutes and hours.
        Kind::Minute | Kind::Hour | Kind::Month => basic,
        Kind::DayOfMonth => {
            if value.contains(',') && (value.contains('W') || value.contains('L')) {
                return false;
            }
            if basic {
                return true;
            }
            if value == "?" || value == "L" {
                return true;
            }
            value
                .strip_suffix('W')
                .is_some_and(|prefix| validate(kind, prefix))
        }
        Kind::DayOfWeek => {
            if basic {
                return true;
            }
            if value == "?" {
                return true;
            }
            if let Some((weekday, rest)) = value.split_once('#') {
                // `explode('#')` reads the text up to the second `#` as the ordinal.
                let nth = rest.split('#').next().unwrap_or_default();
                let weekday = convert_literals(kind, weekday);
                if validate_basic(kind, &weekday)
                    && php_text::is_numeric(nth)
                    && matches!(php_text::int_of_numeric(nth), Some(1..=5))
                {
                    return true;
                }
            }
            value
                .strip_suffix('L')
                .is_some_and(|prefix| validate(kind, prefix))
        }
    }
}

/// `isSatisfiedBy()`: whether the wall clock of `date` matches `value`.
pub(crate) fn is_satisfied_by(kind: Kind, date: &Zdt, value: &str) -> Result<bool, RunDateError> {
    let dt = date.datetime();
    match kind {
        Kind::Minute => {
            if value == "?" {
                return Ok(true);
            }
            is_satisfied(kind, i64::from(dt.minute()), value)
        }
        Kind::Hour => is_satisfied_hour(date, value),
        Kind::Month => {
            if value == "?" {
                return Ok(true);
            }
            let value = convert_literals(kind, value);
            is_satisfied(kind, i64::from(dt.month()), &value)
        }
        Kind::DayOfMonth => {
            if value == "?" {
                return Ok(true);
            }
            let day = i64::from(dt.day());
            // `format('d') === format('t')`: today is the last day of the month.
            if value == "L" {
                return Ok(day == i64::from(dt.days_in_month()));
            }
            // `strpos` returns position 0 for a leading `W`, which PHP reads as "not found";
            // such a value never validates, so every hit here is at position 1 or later.
            if let Some(position) = value.find('W').filter(|position| *position > 0) {
                let target_day = php_text::int_cast_leading(&value[..position]);
                return match nearest_weekday(dt, target_day)? {
                    Some(nearest) => Ok(day == nearest),
                    None => Err(RunDateError::Runtime("Unable to return nearest weekday")),
                };
            }
            is_satisfied(kind, day, value)
        }
        Kind::DayOfWeek => {
            if value == "?" {
                return Ok(true);
            }
            let value = convert_literals(kind, value);
            // `5L`: the last Friday of the month, which is any Friday in its last seven days.
            if let Some(position) = value.find('L').filter(|position| *position > 0) {
                let weekday =
                    php_text::int_cast_leading(&convert_literals(kind, &value[..position])) % 7;
                let remaining = i64::from(dt.days_in_month() - dt.day());
                return Ok(weekday == php_time::weekday_php(date) && remaining < 7);
            }
            // `FRI#3`: the third Friday. `explode('#')` reads the text up to the second `#`.
            if let Some(position) = value.find('#').filter(|position| *position > 0) {
                return is_nth_weekday(date, &value[..position], &value[position + 1..]);
            }
            // A range that starts at 7 or ends at 0 is rewritten so that it cannot span the
            // Sunday boundary, which is how `5-0` came to match nothing.
            let value = match value.split_once('-') {
                Some(("7", end)) => Cow::Owned(format!("0-{end}")),
                Some((start, "0")) => Cow::Owned(format!("{start}-7")),
                _ => value,
            };
            // The value picks the weekday numbering by whether it contains the digit 7.
            let field_value = if value.contains('7') {
                php_time::weekday_iso(date)
            } else {
                php_time::weekday_php(date)
            };
            is_satisfied(kind, field_value, &value)
        }
    }
}

/// `increment()` (forward): moves `date` to the next candidate for the field.
pub(crate) fn increment(
    kind: Kind,
    date: &mut Zdt,
    parts: Option<&str>,
) -> Result<(), RunDateError> {
    match kind {
        Kind::Minute => increment_minutes(date, parts),
        Kind::Hour => increment_hours(date, parts),
        // `add(new DateInterval('P1D'))` then `setTime(0, 0)`.
        Kind::DayOfMonth | Kind::DayOfWeek => {
            *date = php_time::plus_days_clock(date, 1)?;
            *date = php_time::set_time(date, 0, 0)?;
            Ok(())
        }
        // `modify('first day of next month')` then `setTime(0, 0)`.
        Kind::Month => {
            *date = php_time::first_day_of_next_month(date)?;
            *date = php_time::set_time(date, 0, 0)?;
            Ok(())
        }
    }
}

/// `AbstractField::validate()`: `*`, lists, `range/step`, `a-b` and single numbers. Its
/// recursive calls go through the field's own [`validate`] (`$this->validate()` in PHP), so
/// a list item or a range bound may be one of the day forms the field adds (`L-3` on the day
/// of month validates because `L` does).
fn validate_basic(kind: Kind, value: &str) -> bool {
    let value = convert_literals(kind, value);
    let value = value.as_ref();
    if value == "*" {
        return true;
    }
    if value.contains(',') {
        return value.split(',').all(|item| validate(kind, item));
    }
    if let Some((range, step)) = explode2(value, '/') {
        // A numeric range (`5/2`) is not allowed; only `*/step` and `a-b/step` are.
        if php_text::is_numeric(range) {
            return false;
        }
        return validate(kind, range) && php_text::validate_int(step).is_some_and(|step| step != 0);
    }
    if value.contains('-') {
        if value.matches('-').count() > 1 {
            return false;
        }
        let Some((start, end)) = explode2(value, '-') else {
            return false;
        };
        let start = convert_literals(kind, start);
        let end = convert_literals(kind, end);
        if start == "*" || end == "*" {
            return false;
        }
        return validate(kind, &start) && validate(kind, &end);
    }
    if !php_text::is_numeric(value) || value.contains('.') {
        return false;
    }
    let (low, high) = kind.range();
    php_text::int_of_numeric(value).is_some_and(|number| (low..=high).contains(&number))
}

/// `AbstractField::isSatisfied()`.
fn is_satisfied(kind: Kind, date_value: i64, value: &str) -> Result<bool, RunDateError> {
    if value.contains('/') {
        return is_in_increments_of_ranges(kind, date_value, value);
    }
    if value.contains('-') {
        return Ok(is_in_range(kind, date_value, value));
    }
    Ok(value == "*" || date_value == php_text::int_cast_leading(value))
}

/// `AbstractField::isInRange()`.
fn is_in_range(kind: Kind, date_value: i64, value: &str) -> bool {
    let Some((start, end)) = explode2(value, '-') else {
        return false;
    };
    let start = convert_literals(kind, start.trim_matches(PHP_TRIM));
    let end = convert_literals(kind, end.trim_matches(PHP_TRIM));
    php_text::compare_with_int(&start, date_value) != Ordering::Greater
        && php_text::compare_with_int(&end, date_value) != Ordering::Less
}

/// `AbstractField::isInIncrementsOfRanges()` for `*/step` and `a-b/step`.
fn is_in_increments_of_ranges(
    kind: Kind,
    date_value: i64,
    value: &str,
) -> Result<bool, RunDateError> {
    let Some((range, step)) = explode2(value, '/') else {
        return Ok(false);
    };
    // No step or a step of zero isn't cool. A missing step arrives as PHP's integer 0.
    if step.is_empty() || step == "0" {
        return Ok(false);
    }
    let (low, high) = kind.range();
    let range = if range == "*" {
        Cow::Owned(format!("{low}-{high}"))
    } else {
        Cow::Borrowed(range)
    };
    let (start, end) = explode2(&range, '-').unwrap_or((range.as_ref(), ""));
    let start = php_text::int_cast_leading(start);
    // `$rangeChunks[1] ?? $rangeStart`: a single value is both ends of the range.
    let end = if end.is_empty() {
        start
    } else {
        php_text::int_cast_leading(end)
    };
    if start < low || start > high || start > end {
        return Err(RunDateError::Propagated("Invalid range start requested"));
    }
    if end < low || end > high || end < start {
        return Err(RunDateError::Propagated("Invalid range end requested"));
    }
    // Steps larger than the range need to wrap around and are handled slightly differently
    // than smaller steps: `*/70` on minutes is minute 10.
    if php_text::compare_with_int(step, high) == Ordering::Greater {
        return Ok(date_value == low + php_text::int_cast_leading(step).rem_euclid(high - low + 1));
    }
    if php_text::compare_with_int(step, end - start) == Ordering::Greater {
        return Ok(date_value == start);
    }
    let step = php_text::int_cast_leading(step);
    // `range()` throws a ValueError for a step that is not positive.
    if step <= 0 {
        return Err(RunDateError::Propagated(
            "range(): step must be greater than 0",
        ));
    }
    Ok((start..=end).contains(&date_value) && (date_value - start) % step == 0)
}

/// `AbstractField::getRangeForExpression()`: the values a field part stands for, in the
/// library's order (a list's ranges in list order, each range ascending). Values are cast
/// with `(int)`, so a non-numeric part such as `15W` yields its leading number.
fn get_range_for_expression(
    kind: Kind,
    expression: &str,
    max: i64,
) -> Result<Vec<i64>, RunDateError> {
    let expression = convert_literals(kind, expression);
    let expression = expression.as_ref();
    if expression.contains(',') {
        let (_, high) = kind.range();
        let mut values = Vec::new();
        for range in expression.split(',') {
            values.extend(get_range_for_expression(kind, range, high)?);
        }
        return Ok(values);
    }
    if !expression.contains('-') && !expression.contains('/') {
        return Ok(vec![php_text::int_cast_leading(expression)]);
    }
    let (low, high) = kind.range();
    let (offset, to, step_size): (Cow<'_, str>, Cow<'_, str>, Cow<'_, str>) =
        if !expression.contains('/') {
            let (start, end) = explode2(expression, '-').unwrap_or_default();
            (
                convert_literals(kind, start),
                convert_literals(kind, end),
                Cow::Borrowed("1"),
            )
        } else {
            let (range, step) = explode2(expression, '/').unwrap_or_default();
            let (start, end) = explode2(range, '-').unwrap_or((range, ""));
            (
                Cow::Borrowed(start.trim_matches(PHP_TRIM)),
                // `$to = $range[1] ?? $max`: a single value steps up to the field's end.
                if end.is_empty() {
                    Cow::Owned(max.to_string())
                } else {
                    Cow::Borrowed(end.trim_matches(PHP_TRIM))
                },
                Cow::Borrowed(step),
            )
        };
    let offset = if offset == "*" {
        Cow::Owned(low.to_string())
    } else {
        offset
    };
    let mut values = Vec::new();
    if php_text::compare_with_int(&step_size, high) != Ordering::Less {
        values.push(low + php_text::int_cast_leading(&step_size).rem_euclid(high - low + 1));
    } else {
        let step = php_text::int_cast_leading(&step_size);
        // PHP loops forever on a step that is not positive; the case is unreachable for a
        // validated expression because matching throws first.
        if step <= 0 {
            return Err(RunDateError::Propagated(
                "range(): step must be greater than 0",
            ));
        }
        let mut current = php_text::int_cast_leading(&offset);
        while php_text::compare(&current.to_string(), &to) != Ordering::Greater {
            values.push(current);
            current += step;
        }
        values.sort_unstable();
    }
    Ok(values)
}

/// `MinutesField::increment()`: the next allowed minute, or the first allowed minute of the
/// next hour.
fn increment_minutes(date: &mut Zdt, parts: Option<&str>) -> Result<(), RunDateError> {
    let Some(parts) = parts else {
        *date = php_time::plus_seconds(date, 60)?;
        return Ok(());
    };
    let mut parts: Vec<&str> = if parts.contains(',') {
        parts.split(',').collect()
    } else {
        vec![parts]
    };
    parts.sort_by(|a, b| php_text::compare(a, b));
    let mut minutes = Vec::new();
    for part in parts {
        minutes.extend(get_range_for_expression(Kind::Minute, part, 59)?);
    }
    let current_minute = i64::from(date.datetime().minute());
    let mut position = 0;
    if minutes.len() > 1 {
        for index in 0..minutes.len() - 1 {
            if current_minute >= minutes[index] && current_minute < minutes[index + 1] {
                position = index + 1;
                break;
            }
        }
    }
    // An empty list (as from `50-10`) indexes nothing; PHP warns and Laravel throws.
    let Some(&target) = minutes.get(position) else {
        return Err(RunDateError::Propagated("Undefined array key"));
    };
    let mut original_minute = current_minute;
    if original_minute >= target {
        let distance = 60 - original_minute;
        *date = php_time::plus_seconds(date, 60 * distance)?;
        original_minute = i64::from(date.datetime().minute());
        // Offset changes shorter than an hour can skip past the target, so stop at the first
        // minute of the next hour instead of going back in time.
        if original_minute > target {
            return Ok(());
        }
    }
    let distance = target - original_minute;
    *date = php_time::plus_seconds(date, 60 * distance)?;
    Ok(())
}

/// `HoursField::increment()`: the next allowed hour at minute 0, or the first allowed hour of
/// the next day.
fn increment_hours(date: &mut Zdt, parts: Option<&str>) -> Result<(), RunDateError> {
    let original_timestamp = date.timestamp();
    if parts.is_none_or(|parts| parts == "*") {
        // Change timezone to UTC temporarily, so the move is exactly one hour even when
        // daylight saving changes between the hours.
        *date = php_time::plus_seconds(date, 3600)?;
        return set_time_hour(date, original_timestamp);
    }
    let parts = parts.unwrap_or_default();
    let parts: Vec<&str> = if parts.contains(',') {
        parts.split(',').collect()
    } else {
        vec![parts]
    };
    let mut hours = Vec::new();
    for part in parts {
        hours.extend(get_range_for_expression(Kind::Hour, part, 23)?);
    }
    let current_hour = i64::from(date.datetime().hour());
    let mut position = 0;
    if hours.len() > 1 {
        for index in 0..hours.len() - 1 {
            if current_hour >= hours[index] && current_hour < hours[index + 1] {
                position = index + 1;
                break;
            }
        }
    }
    let Some(&target) = hours.get(position) else {
        return Err(RunDateError::Propagated("Undefined array key"));
    };
    let mut original_hour = current_hour;
    let original_dst = php_time::is_dst(date);
    let previous_offset = i64::from(date.offset().seconds());
    let original_day = i64::from(date.datetime().day());

    if original_hour >= target {
        let distance = 24 - original_hour;
        *date = php_time::plus_seconds(date, 3600 * distance)?;
        // The jump did not land on the first allowed hour of the next day: a transition in
        // between moved the wall clock, so add the difference back.
        let actual_day = i64::from(date.datetime().day());
        let actual_hour = i64::from(date.datetime().hour());
        if actual_day != original_day + 1 && actual_hour != 0 {
            let offset_change = previous_offset - i64::from(date.offset().seconds());
            *date = php_time::plus_seconds(date, offset_change)?;
        }
        original_hour = i64::from(date.datetime().hour());
    }
    let distance = target - original_hour;
    *date = php_time::plus_seconds(date, 3600 * distance)?;

    // The move crossed into daylight-saving time: the wall clock is one hour ahead of the
    // hour asked for, so step back. The flag is the one PHP's `format('I')` reads.
    if !original_dst && php_time::is_dst(date) {
        *date = php_time::plus_seconds(date, -3600)?;
    }
    set_time_hour(date, original_timestamp)
}

/// `AbstractField::setTimeHour()` (forward): minute 0 of the current wall-clock hour, pushed
/// one hour forward when `setTime` moved the instant back to or before where it started.
fn set_time_hour(date: &mut Zdt, original_timestamp: Timestamp) -> Result<(), RunDateError> {
    let hour = date.datetime().hour();
    *date = php_time::set_time(date, hour, 0)?;
    if date.timestamp() <= original_timestamp {
        *date = php_time::plus_seconds(date, 3600)?;
    }
    Ok(())
}

/// `HoursField::isSatisfiedBy()`: the plain test, then the library's allowance for the hour
/// a spring transition skips or an autumn transition repeats.
fn is_satisfied_hour(date: &Zdt, value: &str) -> Result<bool, RunDateError> {
    let mut check_value = i64::from(date.datetime().hour());
    if is_satisfied(Kind::Hour, check_value, value)? {
        return Ok(true);
    }
    // Are we on the edge of a transition: did one start within the last hour?
    let now = date.timestamp();
    let edge = php_time::last_transition_at_or_before(date.time_zone(), now)
        .is_some_and(|last| last.timestamp().as_second() > now.as_second() - 3600);
    if !edge {
        return Ok(false);
    }
    let last_offset = php_time::plus_seconds(date, -3600)?.offset().seconds();
    let next_offset = php_time::plus_seconds(date, 3600)?.offset().seconds();
    let offset_change = next_offset - last_offset;
    if offset_change >= 3600 {
        // An hour was skipped: the hour before this one also counts.
        check_value -= 1;
        return is_satisfied(Kind::Hour, check_value, value);
    }
    if offset_change <= -3600 {
        // An hour is being repeated (forward search only): the hour after this one counts.
        check_value += 1;
        return is_satisfied(Kind::Hour, check_value, value);
    }
    Ok(false)
}

/// The `n#m` day-of-week rule: `FRI#3` is the third Friday of the month.
fn is_nth_weekday(date: &Zdt, weekday_text: &str, rest: &str) -> Result<bool, RunDateError> {
    // `explode('#')` reads the text up to the second `#` as the ordinal.
    let nth_text = rest.split('#').next().unwrap_or_default();
    // These failures cannot occur for a validated expression; PHP throws
    // `InvalidArgumentException` for them, which propagates like a `ValueError`.
    let Some(nth) = php_text::int_of_numeric(nth_text) else {
        return Err(RunDateError::Propagated("Hashed weekdays must be numeric"));
    };
    // 0 and 7 are both Sunday; 7 matches the ISO numbering used below.
    let weekday = if weekday_text == "0" {
        7
    } else {
        php_text::int_cast_leading(&convert_literals(Kind::DayOfWeek, weekday_text))
    };
    if !(0..=7).contains(&weekday) {
        return Err(RunDateError::Propagated("Weekday must be between 0 and 7"));
    }
    if !(1..=5).contains(&nth) {
        return Err(RunDateError::Propagated(
            "Weekday ordinal must be between 1 and 5",
        ));
    }
    // The current weekday must match the targeted weekday to proceed.
    if php_time::weekday_iso(date) != weekday {
        return Ok(false);
    }
    // Walk the month from its first day, counting the targeted weekday, until the nth one.
    let dt = date.datetime();
    let first = Date::new(dt.year(), dt.month(), 1)?;
    let mut day_count = 0;
    let mut current_day = 1;
    while current_day <= i64::from(dt.days_in_month()) {
        if weekday_number(first.checked_add(Span::new().days(current_day - 1))?) == weekday {
            day_count += 1;
            if day_count >= nth {
                break;
            }
        }
        current_day += 1;
    }
    Ok(i64::from(dt.day()) == current_day)
}

/// `DayOfMonthField::getNearestWeekday()`: the day of the month nearest to `target_day` that
/// falls on a weekday, without leaving the month. `Ok(None)` when the month has none, which
/// happens when the target day itself does not exist in it.
fn nearest_weekday(month: DateTime, target_day: i64) -> Result<Option<i64>, RunDateError> {
    // `DateTime::createFromFormat('Y-m-d', …)` rolls a day past the end of the month into the
    // next one; a three-digit day fails to parse.
    let Some(target) = php_date(month.year(), month.month(), target_day)? else {
        return Ok(None);
    };
    if weekday_number(target) < 6 {
        return Ok(Some(i64::from(target.day())));
    }
    let last_day_of_month = i64::from(target.days_in_month());
    for delta in [-1, 1, -2, 2] {
        let adjusted = target_day + delta;
        if adjusted > 0 && adjusted <= last_day_of_month {
            let Some(candidate) = php_date(month.year(), month.month(), adjusted)? else {
                continue;
            };
            if weekday_number(candidate) < 6 && candidate.month() == month.month() {
                return Ok(Some(i64::from(candidate.day())));
            }
        }
    }
    Ok(None)
}

/// A civil date for `year-month-day` with PHP's rollover for a day outside the month
/// (day 0 is the last day before it, day 32 the first day of the next one). `None` where
/// `createFromFormat('Y-m-d')` returns false.
fn php_date(year: i16, month: i8, day: i64) -> Result<Option<Date>, RunDateError> {
    if !(0..=99).contains(&day) {
        return Ok(None);
    }
    // The caller passes a month of 1-12, so an error here is jiff's year limit.
    let first = Date::new(year, month, 1)?;
    Ok(Some(first.checked_add(Span::new().days(day - 1))?))
}

/// `format('N')` for a civil date.
fn weekday_number(date: Date) -> i64 {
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

/// `convertLiterals()`: the decimal key of a month or weekday name, otherwise the value.
fn convert_literals<'a>(kind: Kind, value: &'a str) -> Cow<'a, str> {
    let upper = value.to_ascii_uppercase();
    kind.literals()
        .iter()
        .find(|(name, _)| *name == upper)
        .map_or(Cow::Borrowed(value), |(_, key)| Cow::Borrowed(*key))
}

/// `explode($separator, $value, 2)`: the text before the first separator, and the rest of
/// the value unchanged (further separators included), or an empty string without one.
fn explode2(value: &str, separator: char) -> Option<(&str, &str)> {
    value.find(separator).map(|position| {
        (
            &value[..position],
            &value[position + separator.len_utf8()..],
        )
    })
}

/// The characters PHP's `trim()` removes.
const PHP_TRIM: [char; 6] = [' ', '\t', '\n', '\r', '\0', '\x0b'];
