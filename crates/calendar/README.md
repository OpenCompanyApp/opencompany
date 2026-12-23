# OpenCompany calendar

`calendar` is OpenCompany's pure calendar logic: recurrence expansion and the ICS codec.
It depends on nothing but [`jiff`](https://docs.rs/jiff) for time: no storage, no workspace
scoping, no clock.

The API is documented in rustdoc (`cargo doc -p calendar --open`). In one paragraph:

- Load `calendar_events` rows into [`Event`] values; every date-time is a wall clock in the
  application time zone, as the rows store them.
- `list(events, Window, tz)` is the events API: single events plus occurrences of recurring
  series, in listing order. Series it cannot expand are reported in
  `Listing::skipped` instead of being dropped silently.
- `feed::listing(events, now, tz)` and `ics::encode` build the public feed; `ics::encode`
  with `Calendar::Export` builds the ICS export. Both preserve the series timestamps.
- `ics::import` reads an uploaded ICS file into `ImportedEvent` values.
- `RecurrenceRule` validates the cron expression of a series.

## Conformance

`tests/conformance.rs` replays the fixtures in
[`tests/conformance/calendar`](../../tests/conformance/calendar/README.md), recorded from the
earlier PHP application: the same occurrences, the same ICS bytes, the same imported events.
The deliberate differences are in `tests/fixtures/expected_fix.json`.

## Time-zone rules

The crate keeps PHP's wall-clock conversion rules, so events stored earlier keep their times.
The fixtures cover the daylight-saving transitions of Europe/Amsterdam, America/New_York and
Australia/Lord_Howe. A wall clock inside a daylight-saving gap resolves to the instant after
the gap, a repeated wall clock written by an operation keeps the offset it was written with,
and the duration between a start and an end is an exact number of seconds. Jiff's bundled
IANA database supplies the offsets.
