//! Shared cron calculations for definition edits, preview and slot claims.

use calendar::RecurrenceRule;
use jiff::{Timestamp, tz::TimeZone};
use laravel::validation::InvalidInput;

/// Resolve a bounded list of future instants on an IANA wall clock. Reject
/// schedules that parse but cannot produce an occurrence.
pub(crate) fn occurrences<const N: usize>(
    expression: &str,
    timezone: &str,
    clock: Timestamp,
) -> laravel::Result<[Timestamp; N]> {
    let mut invalid = InvalidInput::new();
    let rule = RecurrenceRule::parse(expression);
    if rule.is_err() || !(1..=255).contains(&expression.chars().count()) {
        invalid.add(
            "cron_expression",
            "Enter a valid five-field cron expression.",
        );
    }
    let zone = TimeZone::get(timezone);
    if zone.is_err() || !(1..=255).contains(&timezone.chars().count()) {
        invalid.add("timezone", "Enter an IANA timezone.");
    }
    if !invalid.is_empty() {
        return Err(invalid.into());
    }
    let (Ok(rule), Ok(zone)) = (rule, zone) else {
        return Err(invalid.into());
    };
    let mut local = clock.to_zoned_datetime(zone);
    let mut dates = [clock; N];
    for date in &mut dates {
        local = rule.next_run(&local).map_err(|_| {
            InvalidInput::new().with(
                "cron_expression",
                "The cron expression has no upcoming occurrence.",
            )
        })?;
        *date = local.timestamp();
    }
    Ok(dates)
}

#[cfg(test)]
mod tests {
    use super::occurrences;

    #[test]
    fn previews_in_the_schedule_timezone_and_rejects_impossible_dates() {
        let clock = "2026-12-02T02:00:00Z".parse().unwrap();
        let times = occurrences::<5>("0 9 * * *", "Europe/Brussels", clock).unwrap();
        assert_eq!(times[0].to_string(), "2026-12-02T08:00:00Z");
        assert_eq!(times[4].to_string(), "2026-12-06T08:00:00Z");
        assert!(occurrences::<1>("0 9 31 2 *", "UTC", clock).is_err());
    }
}
