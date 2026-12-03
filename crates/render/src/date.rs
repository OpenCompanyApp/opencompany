//! Calendar values.
//!
//! The crate never reads a clock. Every date in a request and in an output
//! comes from the caller, which is what makes rendering reproducible: the same
//! request yields the same bytes on self-hosted installs and in Cloud.

use std::fmt;

use serde::{Deserialize, Deserializer, Serialize, Serializer, de};

/// A calendar day, serialised as `YYYY-MM-DD`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Date {
    /// Year, 1 to 9999.
    pub year: i32,
    /// Month, 1 to 12.
    pub month: u8,
    /// Day, 1 to the length of the month.
    pub day: u8,
}

/// A day and a wall-clock time, serialised as `YYYY-MM-DDTHH:MM:SS`.
///
/// There is no time zone: spreadsheet and document formats store naive
/// timestamps, and a PDF creation date is written as UTC. Convert to the zone
/// the document should show before building the request.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct DateTime {
    /// The day.
    pub date: Date,
    /// Hour, 0 to 23.
    pub hour: u8,
    /// Minute, 0 to 59.
    pub minute: u8,
    /// Second, 0 to 59.
    pub second: u8,
}

/// A value that is not a valid calendar day or timestamp.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{value:?} is not a valid {kind}")]
pub struct InvalidDate {
    /// The rejected text.
    pub value: String,
    /// What was expected, for example `date (YYYY-MM-DD)`.
    pub kind: &'static str,
}

impl Date {
    /// Build a date, checking that the day exists.
    pub fn new(year: i32, month: u8, day: u8) -> Result<Self, InvalidDate> {
        let valid = (1..=9999).contains(&year)
            && (1..=12).contains(&month)
            && day >= 1
            && u16::from(day) <= days_in_month(year, month);
        if !valid {
            return Err(InvalidDate {
                value: format!("{year:04}-{month:02}-{day:02}"),
                kind: "calendar date",
            });
        }
        Ok(Self { year, month, day })
    }

    /// Parse `YYYY-MM-DD`.
    pub fn parse(text: &str) -> Result<Self, InvalidDate> {
        let invalid = || InvalidDate {
            value: text.to_owned(),
            kind: "date (YYYY-MM-DD)",
        };
        let bytes = text.as_bytes();
        if bytes.len() != 10 || bytes[4] != b'-' || bytes[7] != b'-' {
            return Err(invalid());
        }
        let (year, month, day) = (
            number::<i32>(&bytes[0..4]),
            number::<u8>(&bytes[5..7]),
            number::<u8>(&bytes[8..10]),
        );
        match (year, month, day) {
            (Some(year), Some(month), Some(day)) => {
                Self::new(year, month, day).map_err(|_| invalid())
            }
            _ => Err(invalid()),
        }
    }

    /// Check the fields again.
    ///
    /// The fields are public so that callers can build the value directly;
    /// this is how a renderer makes sure such a value is a real day.
    pub fn validate(self) -> Result<Self, InvalidDate> {
        Self::new(self.year, self.month, self.day)
    }

    /// The day shifted by whole days, staying inside the representable range.
    pub fn plus_days(self, days: i64) -> Option<Self> {
        Self::from_day_number(self.to_day_number().checked_add(days)?)
    }

    /// Days since 1970-01-01 in the proleptic Gregorian calendar.
    ///
    /// Negative for earlier days. The arithmetic is Howard Hinnant's
    /// `days_from_civil`, which needs no tables and no loops.
    pub fn to_day_number(self) -> i64 {
        let year = i64::from(self.year) - i64::from(self.month <= 2);
        let era = year.div_euclid(400);
        let year_of_era = year - era * 400;
        let month = i64::from(self.month) + if self.month > 2 { -3 } else { 9 };
        let day_of_year = (153 * month + 2) / 5 + i64::from(self.day) - 1;
        let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
        era * 146097 + day_of_era - 719468
    }

    /// The day with the given number of days since 1970-01-01.
    ///
    /// `None` when the day falls outside the years 1 to 9999.
    pub fn from_day_number(days: i64) -> Option<Self> {
        let days = days.checked_add(719468)?;
        let era = days.div_euclid(146097);
        let day_of_era = days - era * 146097;
        let year_of_era =
            (day_of_era - day_of_era / 1460 + day_of_era / 36524 - day_of_era / 146096) / 365;
        let year = year_of_era + era * 400;
        let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
        let month_index = (5 * day_of_year + 2) / 153;
        let day = day_of_year - (153 * month_index + 2) / 5 + 1;
        let month = if month_index < 10 {
            month_index + 3
        } else {
            month_index - 9
        };
        let year = i32::try_from(year + i64::from(month <= 2)).ok()?;
        let (Ok(month), Ok(day)) = (u8::try_from(month), u8::try_from(day)) else {
            return None;
        };
        Self::new(year, month, day).ok()
    }
}

impl DateTime {
    /// Build a timestamp, checking that the day exists and the time is within a day.
    pub fn new(date: Date, hour: u8, minute: u8, second: u8) -> Result<Self, InvalidDate> {
        if hour > 23 || minute > 59 || second > 59 {
            return Err(InvalidDate {
                value: format!("{date}T{hour:02}:{minute:02}:{second:02}"),
                kind: "date-time",
            });
        }
        Ok(Self {
            date,
            hour,
            minute,
            second,
        })
    }

    /// Check the fields again, including the day.
    pub fn validate(self) -> Result<Self, InvalidDate> {
        self.date.validate()?;
        Self::new(self.date, self.hour, self.minute, self.second)
    }

    /// `1980-01-01T00:00:00Z`: the timestamp a format that must carry one
    /// gets when the request names none. It is the earliest date a zip
    /// container can express, so it never passes for a real creation time.
    pub const PLACEHOLDER: Self = Self {
        date: Date {
            year: 1980,
            month: 1,
            day: 1,
        },
        hour: 0,
        minute: 0,
        second: 0,
    };

    /// The start of a day.
    pub const fn midnight(date: Date) -> Self {
        Self {
            date,
            hour: 0,
            minute: 0,
            second: 0,
        }
    }

    /// Parse an ISO 8601 timestamp.
    ///
    /// Accepted: `YYYY-MM-DDTHH:MM:SS` with `T` or a space as the separator,
    /// optional fractional seconds and an optional `Z` or `±HH:MM` offset.
    /// Fractional seconds are dropped and the offset is not applied; the
    /// wall-clock time is kept as written.
    pub fn parse(text: &str) -> Result<Self, InvalidDate> {
        let invalid = || InvalidDate {
            value: text.to_owned(),
            kind: "date-time (YYYY-MM-DDTHH:MM:SS)",
        };
        let bytes = text.as_bytes();
        let head = bytes
            .get(..19)
            .filter(|head| head[10] == b'T' || head[10] == b' ')
            .ok_or_else(invalid)?;
        let date = Date::parse(std::str::from_utf8(&head[..10]).map_err(|_| invalid())?)
            .map_err(|_| invalid())?;
        let parts = (
            number::<u8>(&head[11..13]),
            number::<u8>(&head[14..16]),
            number::<u8>(&head[17..19]),
        );
        let (hour, minute, second) = match parts {
            (Some(hour), Some(minute), Some(second)) => (hour, minute, second),
            _ => return Err(invalid()),
        };
        let rest = std::str::from_utf8(&bytes[19..]).map_err(|_| invalid())?;
        if !trailing_is_valid(rest) {
            return Err(invalid());
        }
        Self::new(date, hour, minute, second).map_err(|_| invalid())
    }
}

impl fmt::Display for Date {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:04}-{:02}-{:02}", self.year, self.month, self.day)
    }
}

impl fmt::Display for DateTime {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{}T{:02}:{:02}:{:02}Z",
            self.date, self.hour, self.minute, self.second
        )
    }
}

impl Serialize for Date {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.to_string())
    }
}

impl Serialize for DateTime {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.to_string())
    }
}

impl<'de> Deserialize<'de> for Date {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer.deserialize_str(DateVisitor)
    }
}

impl<'de> Deserialize<'de> for DateTime {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer.deserialize_str(DateTimeVisitor)
    }
}

struct DateVisitor;

impl de::Visitor<'_> for DateVisitor {
    type Value = Date;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("a date as YYYY-MM-DD")
    }

    fn visit_str<E: de::Error>(self, value: &str) -> Result<Self::Value, E> {
        Date::parse(value).map_err(E::custom)
    }
}

struct DateTimeVisitor;

impl de::Visitor<'_> for DateTimeVisitor {
    type Value = DateTime;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("a timestamp as YYYY-MM-DDTHH:MM:SS")
    }

    fn visit_str<E: de::Error>(self, value: &str) -> Result<Self::Value, E> {
        DateTime::parse(value).map_err(E::custom)
    }
}

/// Number of days in a month of a proleptic Gregorian year.
pub(crate) fn days_in_month(year: i32, month: u8) -> u16 {
    const LENGTHS: [u16; 12] = [31, 28, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31];
    match (month, is_leap_year(year)) {
        (2, true) => 29,
        (1..=12, _) => LENGTHS[usize::from(month - 1)],
        _ => 0,
    }
}

fn is_leap_year(year: i32) -> bool {
    year % 4 == 0 && (year % 100 != 0 || year % 400 == 0)
}

/// Parse an unsigned decimal number from ASCII digits, used for the numeric
/// fields of an ISO 8601 date.
fn number<T: std::str::FromStr>(bytes: &[u8]) -> Option<T> {
    let value = std::str::from_utf8(bytes).ok()?;
    if value.bytes().all(|byte| byte.is_ascii_digit()) {
        value.parse().ok()
    } else {
        None
    }
}

/// Whether the text after the seconds of an ISO 8601 timestamp is a suffix this
/// crate accepts: nothing, a fraction, a `Z`, or a numeric offset.
fn trailing_is_valid(rest: &str) -> bool {
    let Some(rest) = rest.strip_prefix('.') else {
        return offset_is_valid(rest);
    };
    let end = rest
        .bytes()
        .position(|byte| !byte.is_ascii_digit())
        .unwrap_or(rest.len());
    end > 0 && offset_is_valid(&rest[end..])
}

fn offset_is_valid(offset: &str) -> bool {
    if offset.is_empty() || offset == "Z" || offset == "z" {
        return true;
    }
    let Some(rest) = offset.strip_prefix(['+', '-']) else {
        return false;
    };
    // `HH:MM`, `HHMM` or `HH`.
    let parts = match rest.len() {
        5 if rest.as_bytes()[2] == b':' => [&rest[..2], &rest[3..]],
        4 => [&rest[..2], &rest[2..]],
        2 => [&rest[..2], "00"],
        _ => return false,
    };
    // Hours run to 23 and minutes to 59, however they are spelled.
    let within = |part: &str, max: u32| part.parse::<u32>().is_ok_and(|value| value <= max);
    within(parts[0], 23) && within(parts[1], 59)
}

impl std::str::FromStr for Date {
    type Err = InvalidDate;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        Self::parse(text)
    }
}

impl std::str::FromStr for DateTime {
    type Err = InvalidDate;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        Self::parse(text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Dates must be real calendar days: the leap rule is what agents get wrong
    // most often, and an invalid day would otherwise surface deep inside a writer.
    #[test]
    fn validates_leap_years() {
        assert_eq!(
            Date::parse("2024-02-29").unwrap(),
            Date::new(2024, 2, 29).unwrap()
        );
        assert_eq!(Date::parse("2000-02-29").unwrap().day, 29);
        assert!(Date::parse("1900-02-29").is_err());
        assert!(Date::parse("2100-02-29").is_err());
        assert!(Date::parse("2023-02-29").is_err());
        assert!(Date::parse("2023-04-31").is_err());
        assert!(Date::parse("2023-13-01").is_err());
        assert!(Date::parse("0000-01-01").is_err());
    }

    #[test]
    fn rejects_malformed_dates() {
        for text in [
            "2023-1-01",
            "20230101",
            "2023/01/01",
            " 2023-01-01",
            "2023-01-01T00:00:00",
            "abcd-01-01",
        ] {
            assert!(Date::parse(text).is_err(), "{text}");
        }
    }

    // SQL results and APIs spell timestamps in several ways; all of the
    // following carry the same wall-clock time and must produce the same value.
    #[test]
    fn accepts_common_timestamp_spellings() {
        let expected = DateTime::new(Date::new(2026, 12, 2).unwrap(), 10, 20, 30).unwrap();
        for text in [
            "2026-12-02T10:20:30",
            "2026-12-02 10:20:30",
            "2026-12-02T10:20:30Z",
            "2026-12-02T10:20:30.123456",
            "2026-12-02T10:20:30.5+02:00",
            "2026-12-02T10:20:30-0700",
            "2026-12-02T10:20:30+05",
        ] {
            assert_eq!(DateTime::parse(text).unwrap(), expected, "{text}");
        }
    }

    #[test]
    fn rejects_impossible_times_and_suffixes() {
        for text in [
            "2026-12-02T24:00:00",
            "2026-12-02T10:60:00",
            "2026-12-02T10:20:60",
            "2026-02-30T10:20:30",
            "2026-12-02T10:20",
            "2026-12-02T10:20:30UTC",
            "2026-12-02T10:20:30.",
            "2026-12-02T10:20:30+25:00",
        ] {
            assert!(DateTime::parse(text).is_err(), "{text}");
        }
    }

    #[test]
    fn serialises_as_iso_8601() {
        let date = Date::new(2026, 12, 2).unwrap();
        assert_eq!(date.to_string(), "2026-12-02");
        assert_eq!(serde_json::to_string(&date).unwrap(), "\"2026-12-02\"");
        let time = DateTime::new(Date::new(2026, 1, 5).unwrap(), 9, 7, 6).unwrap();
        assert_eq!(time.to_string(), "2026-01-05T09:07:06Z");
        assert_eq!(
            serde_json::from_str::<DateTime>("\"2026-01-05 09:07:06\"").unwrap(),
            time
        );
        assert!(serde_json::from_str::<Date>("\"2026-01-05T00:00:00\"").is_err());
    }

    // Day numbers are checked against the proleptic Gregorian values Python's
    // `datetime.date` computes, including the days around the epoch.
    #[test]
    fn converts_to_and_from_day_numbers() {
        for (text, number) in [
            ("1970-01-01", 0),
            ("1969-12-31", -1),
            ("2000-03-01", 11017),
            ("2024-02-29", 19782),
            ("2026-12-02", 20789),
            ("0001-01-01", -719162),
            ("9999-12-31", 2932896),
        ] {
            let date = Date::parse(text).unwrap();
            assert_eq!(date.to_day_number(), number, "{text}");
            assert_eq!(Date::from_day_number(number), Some(date), "{text}");
        }
        let today = Date::parse("2026-12-31").unwrap();
        assert_eq!(today.plus_days(1), Date::parse("2027-01-01").ok());
        assert_eq!(today.plus_days(-365), Date::parse("2025-12-31").ok());
        assert_eq!(Date::parse("9999-12-31").unwrap().plus_days(1), None);
        assert_eq!(today.plus_days(i64::MAX), None);
    }
}
