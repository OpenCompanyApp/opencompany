//! The errors the calendar logic returns.

use std::fmt;

/// Everything the calendar logic can refuse. User input reaches none of these in practice:
/// they are the edges of the supported date range and ICS values that are not real dates.
#[derive(Debug)]
pub enum CalendarError {
    /// A date left the range jiff can represent (years `-9999..=9999`).
    OutOfRange(jiff::Error),
    /// An ICS value parsed as a date-time but does not name a real one (February 30th, hour
    /// 24). PHP lets Carbon throw for it, which aborts the whole import.
    InvalidIcsDate {
        /// The property the value came from, such as `DTSTART`.
        property: String,
        /// The offending value, exactly as written.
        value: String,
    },
}

impl fmt::Display for CalendarError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::OutOfRange(error) => write!(f, "date out of range: {error}"),
            Self::InvalidIcsDate { property, value } => {
                write!(f, "{property} is not a valid date: {value}")
            }
        }
    }
}

impl std::error::Error for CalendarError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::OutOfRange(error) => Some(error),
            Self::InvalidIcsDate { .. } => None,
        }
    }
}

impl From<jiff::Error> for CalendarError {
    fn from(error: jiff::Error) -> Self {
        Self::OutOfRange(error)
    }
}
