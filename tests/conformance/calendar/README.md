# Calendar conformance fixtures

Language-neutral recordings of the PHP calendar code, replayed unchanged by the Rust
`calendar` crate (`crates/calendar/tests/conformance.rs`). The PHP side recomputes every
file on each run of `tests/Feature/Conformance/CalendarConformanceTest.php` and fails on the
slightest drift, so the files are always what the current PHP code produces. The Rust crate
must produce the same output from the same input, byte for byte where the output is text.

| File | PHP code it exercises | Rust test |
|---|---|---|
| `cron-next-run.json` | `Cron\CronExpression::getNextRunDate()` | `cron_next_run_matches_php` |
| `expansion.json` | `ManageCalendarEvents::list()` | `expansion_matches_php` |
| `ics-export.json` | `ManageCalendarEvents::exportIcs()` | `ics_export_matches_php` |
| `ics-feed.json` | `CalendarFeedController::feed()` | `ics_feed_matches_php` |
| `ics-import.json` | `ManageCalendarEvents::importIcsContent()` | `ics_import_matches_php` |

Every file is a JSON object with `format`, `description` and `cases`; the format id is
`opencompany.calendar.<area>/v1` (`opencompany.calendar.cron/v1` for `cron-next-run.json`).
Cases are independent and in no particular order; names are for humans only.

## Re-recording

The PHP recording instructions here apply to the [pre-cutover revision](https://github.com/OpenCompanyApp/opencompany/blob/3575b2ee0bbcf6a053485eb453b3512977b1e7b6/README.md).

```
CALENDAR_CONFORMANCE_RECORD=1 php artisan test --filter=CalendarConformance
```

Record, review the diff, and commit the files together with the change that made them
move. A recording is only trustworthy when a second run in verify mode passes, which the
normal test run does.

## Shared shapes

A wall clock is written as `YYYY-MM-DD HH:MM:SS` in the case's `timezone` (an IANA name),
which is the application time zone PHP is configured with for that case and the way
`calendar_events` stores its columns.

An **event** is a `calendar_events` row as an API request would have stored it:

| Key | Meaning |
|---|---|
| `id` | UUID; the first block is unique per case so rows never collide |
| `title`, `description`, `location` | text columns (`null` when absent) |
| `startAt`, `endAt` | wall clocks; `endAt` is inclusive and may be `null` |
| `allDay` | the `all_day` flag |
| `recurrenceRule` | the cron expression of a series, or `null` for a single event |
| `recurrenceEnd` | last wall clock an occurrence may start, or `null` |
| `createdAt`, `updatedAt` | row timestamps |
| `attendees` | `[{ name, email }]` in row order; either field may be `null` |

A **range** is `{ "start": …, "end": … }` with either bound `null` when the request did not
carry it, or `null` as a whole when it carried neither.

## `cron-next-run.json`

For an expression, a zone and a starting instant, the next two run dates of the expression,
each searched again one exact minute after the previous one (how the calendar code advances
its cursor). The starting instants sit a second past a wall clock, around every 2026
daylight-saving transition of the four zones and at a month end.

```json
{
  "expression": "0 9 * * *",
  "timezone": "Europe/Amsterdam",
  "after": 1792888200,
  "valid": true,
  "runs": [["2026-10-25 09:00:00", 7200, "2026-10-25 07:00:00"], ["2026-10-26 09:00:00", 3600, "2026-10-26 08:00:00"]]
}
```

- `after`: Unix seconds of the starting instant.
- `valid`: whether `new CronExpression($expression)` accepts the expression; invalid cases
  have no `runs`.
- `runs`: one entry per search. `[wall clock, UTC offset in seconds, wall clock in UTC]`, or
  the class name of the PHP exception the search threw (`RuntimeException`,
  `ErrorException`, `ValueError`, ...), which the calendar code treats as "no further
  occurrences".

## `expansion.json`

The events of a case are stored in a fresh workspace and listed over `range`; `expected` is
the listing in order.

```json
{
  "name": "amsterdam-daily-across-spring-forward",
  "timezone": "Europe/Amsterdam",
  "range": {"start": "2026-03-27 00:00:00", "end": "2026-03-31 00:00:00"},
  "events": [ … ],
  "expected": [
    {"id": "…", "startAt": "2026-03-27 09:00:00", "endAt": "2026-03-27 09:30:00", "isRecurrenceInstance": true, "originalEventId": "…"}
  ]
}
```

- `isRecurrenceInstance` and `originalEventId` are the flags the events API adds to an
  expanded occurrence; a single event has `false` and `null`.
- Wall clocks in `expected` are as PHP reads the stored value back, so a stored time inside a
  daylight-saving gap comes back after the gap.

## `ics-export.json` and `ics-feed.json`

`expected` is the whole ICS text (CRLF line endings, encoded as `\r\n` in the JSON string).

For the export, `range` is the request window (`null` for a request without bounds) and
`now` is the time of the export, pinned because PHP stamps an occurrence of a series with
it: the events API builds occurrences with `replicate()`, which drops the row's timestamps.

For the feed, `now` is the request time, `feedName` the feed's name (`null` for a feed
without one) and `range` the window the controller derives from `now`: 30 days back to a
year ahead on the wall clock. Feed occurrences keep their series' timestamps.

## `ics-import.json`

`ics` is the uploaded text and `expected` the events it creates, as stored:

```json
{
  "name": "all-day-event-with-an-exclusive-end",
  "timezone": "UTC",
  "ics": "BEGIN:VCALENDAR\r\n…",
  "expected": [
    {"title": "Launch day", "description": "Ship, then review", "location": "Remote", "startAt": "2026-05-19 00:00:00", "endAt": "2026-05-20 00:00:00", "allDay": true}
  ]
}
```

`description` and `location` are empty strings when the file has none, as PHP stores them.
The import is only recorded in UTC, the one time zone PHP configures: it stores the UTC text
of a timed `DTSTART` as-is, which means the same thing only there.

## Database independence

The recordings come from the test database the PHP suite runs on (SQLite in CI, PostgreSQL
locally) and are identical on both: the files were recorded on one and verified on the other.
