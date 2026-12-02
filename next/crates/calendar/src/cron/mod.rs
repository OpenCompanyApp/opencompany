//! A behavioural port of `Cron\CronExpression` 3.6.1, forward search only.
//!
//! OpenCompany stores a recurring event's rule as a cron expression and expands it by
//! repeatedly asking that library for the next run date after a cursor. This module
//! reproduces what the library returns for a cursor in a named zone, including its quirks,
//! because stored rules and every feed built from them must expand identically after the
//! port:
//!
//! * exactly five fields; a sixth (year) field is rejected because the library has no
//!   field type for it;
//! * `@daily`-style aliases, case-insensitively;
//! * `?` only in the day-of-month or day-of-week field, never in both;
//! * day-of-month and day-of-week both restricted means *either* matches (the Vixie cron
//!   union), which the library implements by searching both halves separately and taking the
//!   earlier result;
//! * the search starts by dropping the cursor's seconds, never returns the cursor itself,
//!   and gives up after 1000 failed candidates.
//!
//! The day-of-week and hour searches carry the library's own daylight-saving heuristics;
//! they are kept operation by operation in [`field`] so a transition night yields the same
//! candidates as PHP. Wall-clock arithmetic itself lives in [`crate::php_time`].
//!
//! Only the forward direction is ported (`getNextRunDate`); the PHP calendar code never asks
//! for a previous run date, and `$invert` is always `false` there.

mod field;

use crate::php_time::{self, Zdt};
use field::Kind;
use std::fmt;

/// Positions of the five fields, as `CronExpression` numbers them.
const MINUTE: usize = 0;
const HOUR: usize = 1;
const DAY: usize = 2;
const MONTH: usize = 3;
const WEEKDAY: usize = 4;

/// The maximum number of candidate dates the library examines before it gives up.
const MAX_ITERATIONS: usize = 1000;

/// `CronExpression::$registeredAliases`, applied to the lower-cased expression.
const ALIASES: [(&str, &str); 7] = [
    ("@yearly", "0 0 1 1 *"),
    ("@annually", "0 0 1 1 *"),
    ("@monthly", "0 0 1 * *"),
    ("@weekly", "0 0 * * 0"),
    ("@daily", "0 0 * * *"),
    ("@midnight", "0 0 * * *"),
    ("@hourly", "0 * * * *"),
];

/// A cron expression the library rejects: fewer than five fields, a sixth field, a `?` in
/// the wrong place, or a field value that does not validate.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct InvalidExpression(pub(crate) String);

impl fmt::Display for InvalidExpression {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "`{}` is not a valid cron expression", self.0)
    }
}

/// Why the library stopped without a run date. The variants follow what the two callers do
/// with the PHP exception, not its class: `getMultipleRunDates` (the day-of-month and
/// day-of-week union) keeps the run dates it already found when the search throws a
/// `RuntimeException`, while every other failure propagates to the calendar code, which
/// drops the series at that point.
#[derive(Debug)]
pub(crate) enum RunDateError {
    /// A `RuntimeException` thrown by the library: the candidate budget is spent, or no
    /// nearest weekday exists for a `W` rule in the month being examined.
    Runtime(&'static str),
    /// Any other throwable: a PHP warning promoted to an `ErrorException` by Laravel (an
    /// empty candidate list was indexed, or a step divided into a negative slot), a
    /// `ValueError` or `InvalidArgumentException` from a step or weekday that is out of
    /// range, or the `TypeError` PHP raises when the union of two day searches is empty.
    Propagated(&'static str),
    /// A date outside the range jiff can represent (years `-9999..=9999`).
    Range(jiff::Error),
}

impl From<jiff::Error> for RunDateError {
    fn from(error: jiff::Error) -> Self {
        Self::Range(error)
    }
}

/// A parsed cron expression: five field texts plus the knowledge that they validate.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Cron {
    /// The field texts exactly as written, after alias substitution and whitespace
    /// splitting. Kept as text because matching re-parses the fields the way PHP does.
    parts: [String; 5],
}

impl Cron {
    /// `new CronExpression($expression)`.
    pub(crate) fn parse(expression: &str) -> Result<Cron, InvalidExpression> {
        let lowered = expression.to_ascii_lowercase();
        let expression = ALIASES
            .iter()
            .find(|(alias, _)| *alias == lowered)
            .map_or(expression, |(_, expanded)| *expanded);

        // `preg_split('/\s/', $value, -1, PREG_SPLIT_NO_EMPTY)`: single ASCII whitespace
        // bytes separate the fields; other bytes, including UTF-8 continuation bytes,
        // stay inside a field.
        let split: Vec<&str> = expression
            .split([' ', '\t', '\n', '\r', '\x0c', '\x0b'])
            .filter(|part| !part.is_empty())
            .collect();

        let invalid = || InvalidExpression(expression.to_string());
        // The four structural checks of `setExpression()`, in its order.
        let question_mark_in_invalid_part =
            split.first() == Some(&"?") || split.get(1) == Some(&"?") || split.get(3) == Some(&"?");
        let too_many_question_marks = split.get(2) == Some(&"?") && split.get(4) == Some(&"?");
        if split.len() < 5 || question_mark_in_invalid_part || too_many_question_marks {
            return Err(invalid());
        }

        // More than five fields fail here too: the field factory has no type for position 5.
        let mut parts = [const { String::new() }; 5];
        for (position, part) in split.iter().enumerate() {
            let Some(kind) = Kind::at(position) else {
                return Err(invalid());
            };
            if !field::validate(kind, part) {
                return Err(invalid());
            }
            parts[position] = (*part).to_string();
        }
        Ok(Cron { parts })
    }

    /// `getExpression($part)`: the text of one field.
    fn part(&self, position: usize) -> &str {
        &self.parts[position]
    }

    /// `getNextRunDate($current)`: the first matching minute strictly after the minute of
    /// `current`, evaluated on the wall clock of `current`'s zone.
    pub(crate) fn next_run_date(&self, current: &Zdt) -> Result<Zdt, RunDateError> {
        // The library rebuilds the cursor with `createFromFormat('!Y-m-d H:iO', …)`, which
        // keeps the instant and zeroes the seconds.
        let current = php_time::start_of_minute(current)?;

        // Day-of-month and day-of-week both restricted: the library switches to its union
        // search (`0 0 1 * 1` runs on the first of the month and on every Monday).
        if self.part(DAY) != "*" && self.part(WEEKDAY) != "*" {
            return self.union_run_date(&current);
        }

        // `self::$order` without the year field: the fields the library checks, each only
        // when it is present and not `*`.
        let constrained: Vec<(Kind, &str)> = Kind::CHECK_ORDER
            .into_iter()
            .filter(|kind| self.part(kind.position()) != "*")
            .map(|kind| (kind, self.part(kind.position())))
            .collect();

        let mut next = current.clone();
        for _ in 0..MAX_ITERATIONS {
            // `None` means a field was not satisfied and moved the candidate: start over
            // and count the pass against the budget.
            let Some(found) = self.first_satisfying_candidate(&mut next, &constrained)? else {
                continue;
            };
            // `!$allowCurrentDate && $nextRun == $currentDate`: DateTime `==` compares
            // instants, so only the cursor's own minute is skipped.
            if found.timestamp() != current.timestamp() {
                return Ok(found.clone());
            }
            // Advance to the next allowed minute (plain `+1 minute` when the field is `*`).
            field::increment(
                Kind::Minute,
                &mut next,
                (self.part(MINUTE) != "*").then_some(self.part(MINUTE)),
            )?;
        }
        Err(RunDateError::Runtime("Impossible CRON expression"))
    }

    /// One pass of the library's inner loop over the constrained fields, in its order.
    /// Returns `Ok(None)` after an increment so the caller restarts the pass and counts the
    /// iteration against the budget.
    fn first_satisfying_candidate<'a>(
        &self,
        candidate: &'a mut Zdt,
        constrained: &[(Kind, &str)],
    ) -> Result<Option<&'a Zdt>, RunDateError> {
        for &(kind, part) in constrained {
            let satisfied = if part.contains(',') {
                let mut satisfied = false;
                for list_part in part.split(',') {
                    if field::is_satisfied_by(kind, candidate, list_part)? {
                        satisfied = true;
                        break;
                    }
                }
                satisfied
            } else {
                field::is_satisfied_by(kind, candidate, part)?
            };
            if !satisfied {
                field::increment(kind, candidate, Some(part))?;
                return Ok(None);
            }
        }
        Ok(Some(candidate))
    }

    /// The day-of-month/day-of-week union. The library builds a day-of-month-only
    /// expression (`min hour dom month *`) and a day-of-week-only one
    /// (`min hour * month dow`), asks each for its next run date from the same cursor and
    /// keeps the earlier answer. A `?` in one field removes that half.
    fn union_run_date(&self, current: &Zdt) -> Result<Zdt, RunDateError> {
        let day = self.part(DAY);
        let weekday = self.part(WEEKDAY);
        let mut combined: Vec<Zdt> = Vec::new();
        if day != "?" {
            let dom = format!(
                "{} {} {} {} *",
                self.part(MINUTE),
                self.part(HOUR),
                day,
                self.part(MONTH)
            );
            let dom =
                Self::parse(&dom).map_err(|_| RunDateError::Propagated("Union day expression"))?;
            combined.extend(dom.multiple_run_dates(1, current)?);
        }
        if weekday != "?" {
            let dow = format!(
                "{} {} * {} {}",
                self.part(MINUTE),
                self.part(HOUR),
                self.part(MONTH),
                weekday
            );
            let dow = Self::parse(&dow)
                .map_err(|_| RunDateError::Propagated("Union weekday expression"))?;
            combined.extend(dow.multiple_run_dates(1, current)?);
        }
        // `$combined[$nth]` is null, which PHP rejects as the `DateTime` return type.
        if combined.is_empty() {
            return Err(RunDateError::Propagated("Union of day searches is empty"));
        }
        // `usort` by the formatted wall clock; PHP's sort is stable, so an exact tie keeps
        // the day-of-month result first.
        combined.sort_by_key(wall_order_key);
        Ok(combined.swap_remove(0))
    }

    /// `getMultipleRunDates($total, $current)`: up to `total` successive run dates starting
    /// strictly after `current`. A `RuntimeException` ends the list early; other failures
    /// propagate.
    fn multiple_run_dates(&self, total: usize, current: &Zdt) -> Result<Vec<Zdt>, RunDateError> {
        let mut matches = Vec::new();
        let mut cursor = current.clone();
        for _ in 0..total {
            match self.next_run_date(&cursor) {
                Ok(run) => {
                    cursor = run.clone();
                    matches.push(run);
                }
                Err(RunDateError::Runtime(_)) => break,
                Err(error) => return Err(error),
            }
        }
        Ok(matches)
    }
}

/// Sort key equivalent to comparing `format('Y-m-d H:i:s')` strings for the years jiff
/// prints with four digits.
fn wall_order_key(date: &Zdt) -> (i16, i8, i8, i8, i8, i8) {
    let dt = date.datetime();
    (
        dt.year(),
        dt.month(),
        dt.day(),
        dt.hour(),
        dt.minute(),
        dt.second(),
    )
}
