//! Edges of the public API that the conformance fixtures do not reach: how a listing
//! reports series it cannot expand, and how the crate fails instead of panicking on dates
//! at the edge of the supported range.

use calendar::ics::{Calendar, IcsOptions};
use calendar::{Attendee, CalendarError, Event, RecurrenceRule, Window, feed, ics, list};
use jiff::civil::DateTime;
use jiff::tz::TimeZone;

fn wall(text: &str) -> DateTime {
    text.replace(' ', "T").parse().expect("valid wall clock")
}

fn event(id: &str, start: &str, recurrence_rule: Option<&str>) -> Event {
    Event {
        id: id.to_string(),
        title: format!("Event {id}"),
        description: None,
        location: None,
        start_at: wall(start),
        end_at: None,
        all_day: false,
        recurrence_rule: recurrence_rule.map(str::to_string),
        recurrence_end: None,
        created_at: wall("2026-01-01 00:00:00"),
        updated_at: wall("2026-01-01 00:00:00"),
        attendees: Vec::new(),
    }
}

fn window(start: &str, end: &str) -> Window {
    Window::between(wall(start), wall(end))
}

fn utc() -> TimeZone {
    TimeZone::UTC
}

// PHP drops a series with an unparseable rule without a trace; the listing names it instead.
#[test]
fn an_invalid_rule_is_reported_and_yields_nothing() {
    let events = [
        event("a", "2026-05-19 09:00:00", Some("every day")),
        event("b", "2026-05-19 10:00:00", None),
    ];
    let listing = list(
        &events,
        window("2026-05-19 00:00:00", "2026-05-21 00:00:00"),
        &utc(),
    )
    .expect("listing");
    assert_eq!(listing.occurrences.len(), 1);
    assert_eq!(listing.occurrences[0].event.id, "b");
    assert_eq!(listing.skipped.len(), 1);
    assert_eq!(listing.skipped[0].event.id, "a");
    assert_eq!(listing.skipped[0].reason, calendar::SkipReason::InvalidRule);
    assert_eq!(listing.skipped[0].occurrences, 0);
    assert!(RecurrenceRule::parse("every day").is_err());
}

// A rule that validates but has no run date ends the series with the PHP exception's text.
#[test]
fn a_rule_without_a_run_date_is_reported_with_the_php_reason() {
    let impossible = [event("a", "2026-01-01 00:00:00", Some("0 0 31 2 *"))];
    let listing = list(
        &impossible,
        window("2026-01-01 00:00:00", "2027-01-01 00:00:00"),
        &utc(),
    )
    .expect("listing");
    assert!(listing.occurrences.is_empty());
    assert_eq!(
        listing.skipped[0].reason,
        calendar::SkipReason::RunFailed("Impossible CRON expression")
    );

    let negative_step = [event("b", "2026-01-01 00:00:00", Some("*/-2 * * * *"))];
    assert!(
        RecurrenceRule::parse("*/-2 * * * *").is_ok(),
        "PHP validates it too"
    );
    let listing = list(
        &negative_step,
        window("2026-01-01 00:00:00", "2026-01-02 00:00:00"),
        &utc(),
    )
    .expect("listing");
    assert!(listing.occurrences.is_empty());
    assert_eq!(
        listing.skipped[0].reason,
        calendar::SkipReason::RunFailed("range(): step must be greater than 0")
    );
}

// An alias is kept as written, and the rule still expands like its expansion.
#[test]
fn a_rule_keeps_the_alias_it_was_written_with() {
    let rule = RecurrenceRule::parse("@Weekly").expect("alias");
    assert_eq!(rule.expression(), "@Weekly");
    let start = jiff::civil::date(2026, 5, 19)
        .at(9, 0, 0, 0)
        .in_tz("UTC")
        .expect("zoned");
    let next = rule.next_run(&start).expect("next run");
    assert_eq!(
        next.datetime(),
        jiff::civil::date(2026, 5, 24).at(0, 0, 0, 0)
    );
}

// The last supported year cannot produce a following month: an error, not a panic.
#[test]
fn a_series_running_past_the_last_supported_year_is_an_error() {
    let events = [event("a", "9999-12-31 00:00:00", Some("0 0 * * *"))];
    let result = list(
        &events,
        window("9999-12-01 00:00:00", "9999-12-31 23:59:59"),
        &utc(),
    );
    assert!(
        matches!(result, Err(CalendarError::OutOfRange(_))),
        "{result:?}"
    );
}

// A feed's window is calendar arithmetic on the request time: a day the target year lacks
// rolls over, as PHP's `addYear()` does, and 30 days back keeps the time of day.
#[test]
fn a_feed_window_rolls_a_missing_day_over() {
    let window = feed::window(wall("2024-02-29 12:00:00"), &utc()).expect("window");
    assert_eq!(window.start, Some(wall("2024-01-30 12:00:00")));
    assert_eq!(window.end, Some(wall("2025-03-01 12:00:00")));
}

// Occurrences keep the series' timestamps in a feed and lose them in an events listing, as
// the two PHP callers build them differently.
#[test]
fn feed_occurrences_keep_their_series_timestamps() {
    let mut series = event("a", "2026-05-19 09:00:00", Some("0 9 * * *"));
    series.created_at = wall("2026-05-01 08:00:00");
    series.updated_at = wall("2026-05-02 08:00:00");
    let events = [series];

    let listed = list(
        &events,
        window("2026-05-19 00:00:00", "2026-05-20 00:00:00"),
        &utc(),
    )
    .expect("listing");
    assert_eq!(listed.occurrences[0].created_at, None);
    assert_eq!(listed.occurrences[0].updated_at, None);

    let fed = feed::listing(&events, wall("2026-06-15 12:00:00"), &utc()).expect("feed");
    assert_eq!(
        fed.occurrences[0].created_at,
        Some(wall("2026-05-01 08:00:00"))
    );
    assert_eq!(
        fed.occurrences[0].updated_at,
        Some(wall("2026-05-02 08:00:00"))
    );
}

// PHP lets the database reject an all-day event whose date does not exist; the import says
// so itself instead of handing the date on.
#[test]
fn an_imported_all_day_event_needs_a_real_date() {
    let ics =
        "BEGIN:VEVENT\r\nSUMMARY:No such day\r\nDTSTART;VALUE=DATE:20260230\r\nEND:VEVENT\r\n";
    assert!(
        matches!(
            ics::import(ics, &utc()),
            Err(CalendarError::InvalidIcsDate { ref property, ref value })
                if property == "DTSTART" && value == "20260230"
        ),
        "an all-day event without a real date must be refused"
    );
    // A timed value rolls over instead, like `createFromFormat()`.
    let ics = "BEGIN:VEVENT\r\nSUMMARY:Such a time\r\nDTSTART:20260230T100000Z\r\nEND:VEVENT\r\n";
    let imported = ics::import(ics, &utc()).expect("import");
    assert_eq!(imported[0].start_at, wall("2026-03-02 10:00:00"));
    assert!(!imported[0].all_day);
}

// What the writer writes, the reader reads back: single events survive a round trip.
#[test]
fn an_export_reads_back_as_the_same_single_events() {
    let mut first = event("a", "2026-05-19 09:00:00", None);
    first.title = "Comma, semicolon; backslash \\ and\nnewline".to_string();
    first.location = Some("Room 1, 2nd floor".to_string());
    first.end_at = Some(wall("2026-05-19 10:00:00"));
    let mut second = event("b", "2026-05-20 00:00:00", None);
    second.all_day = true;
    second.end_at = Some(wall("2026-05-21 00:00:00"));
    second.attendees.push(Attendee {
        name: Some("Alice".to_string()),
        email: None,
    });
    let events = [first, second];
    let listing = list(&events, Window::default(), &utc()).expect("listing");
    let text = ics::encode(
        &listing,
        &utc(),
        &IcsOptions {
            calendar: Calendar::Export,
            now: wall("2026-05-25 12:00:00"),
        },
    )
    .expect("ics");
    assert!(text.contains("ATTENDEE;CN=Alice:mailto:noreply@opencompany\r\n"));
    let imported = ics::import(&text, &utc()).expect("import");
    assert_eq!(imported.len(), 2);
    assert_eq!(
        imported[0].title,
        "Comma, semicolon; backslash \\ and\nnewline"
    );
    assert_eq!(imported[0].location, "Room 1, 2nd floor");
    assert_eq!(imported[0].start_at, wall("2026-05-19 09:00:00"));
    assert_eq!(imported[0].end_at, Some(wall("2026-05-19 10:00:00")));
    assert!(imported[1].all_day);
    assert_eq!(imported[1].end_at, Some(wall("2026-05-21 00:00:00")));
}
