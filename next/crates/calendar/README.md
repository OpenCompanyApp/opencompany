# OpenCompany calendar

`calendar` is the pure calendar logic of the Rust rewrite: recurrence expansion and the
ICS codec, ported behaviour for behaviour from the PHP calendar code
(`ManageCalendarEvents` and the public feed controller). It depends on nothing but
[`jiff`](https://docs.rs/jiff) for time: no storage, no workspace scoping, no clock.

The API is documented in rustdoc (`cargo doc -p calendar --open`). In one paragraph:

- Load `calendar_events` rows into [`Event`] values; every date-time is a wall clock in the
  application time zone, as the rows store them.
- `list(events, Window, tz)` is the events API: single events plus occurrences of recurring
  series, in the order PHP lists them. Series it cannot expand are reported in
  `Listing::skipped` instead of being dropped silently.
- `feed::listing(events, now, tz)` and `ics::encode` build the public feed; `ics::encode`
  with `Calendar::Export` builds the ICS export. The export time is passed in
  `IcsOptions::now`, because PHP stamps occurrences of a series with it.
- `ics::import` reads an uploaded ICS file into `ImportedEvent` values.
- `RecurrenceRule` validates a cron expression exactly like `Cron\CronExpression`.

## Conformance

`tests/conformance.rs` replays the fixtures in `tests/conformance/calendar/`, which the PHP
code records (`tests/Feature/Conformance/CalendarConformanceTest.php`). The crate must match
them unchanged: the same occurrences, the same ICS bytes, the same imported events.

## Time-zone rules

The port keeps PHP's own wall-clock conversion rules, read from timelib's source. The
fixtures cover the daylight-saving transitions of Europe/Amsterdam, America/New_York and
Australia/Lord_Howe; while porting, the rules were also checked against throwaway PHP
corpora of about 400,000 conversions in 36 zones (not committed). In short: a wall clock
inside a daylight-saving gap resolves to the instant after the gap, a repeated wall clock
written by an operation keeps the offset it was written with, and the duration between a
start and an end is an exact number of seconds. Jiff's bundled IANA database (2026f)
supplies the offsets; PHP reads the host's system copy, so the two drift apart only when
IANA changes a zone between releases.
