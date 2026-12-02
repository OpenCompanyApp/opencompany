//! Replays the PHP-recorded calendar fixtures unchanged.
//!
//! `tests/conformance/calendar/*.json` are produced by the PHP calendar code (see
//! `tests/Feature/Conformance/CalendarConformanceTest.php` and the README next to the
//! files). Every case is fed to this crate and its output must equal the recorded output
//! exactly: the same occurrences in the same order, the same ICS bytes, the same imported
//! events. The fixtures are read as generic JSON so the crate itself stays JSON-free.

use std::path::{Path, PathBuf};

use calendar::ics::{Calendar, IcsOptions};
use calendar::{Attendee, Event, RecurrenceRule, Window, feed, ics};
use jiff::civil::DateTime;
use jiff::tz::{Offset, TimeZone};
use jiff::{Timestamp, ZonedDateTime};
use serde_json::{Value, json};

/// The fixtures, relative to this crate's manifest (`next/crates/calendar`).
const DIRECTORY: &str = "../../../tests/conformance/calendar";

fn fixture(name: &str) -> Value {
    let path: PathBuf = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join(DIRECTORY)
        .join(format!("{name}.json"));
    let text = std::fs::read_to_string(&path)
        .unwrap_or_else(|error| panic!("read {}: {error}", path.display()));
    let document: Value = serde_json::from_str(&text)
        .unwrap_or_else(|error| panic!("parse {}: {error}", path.display()));
    let format = match name {
        "cron-next-run" => "cron",
        other => other,
    };
    assert_eq!(
        document["format"],
        format!("opencompany.calendar.{format}/v1"),
        "{name}: unknown fixture format"
    );
    with_corrections(name, document)
}

/// Rust-only corrections, kept beside this test because PHP re-records the shared fixtures
/// byte for byte. Each `<fixture>/<case>` entry becomes that case's `expected_fix`, which
/// the assertions prefer over the PHP-recorded `expected`. An entry that matches no case
/// fails the test so a stale correction cannot linger after a re-record.
fn with_corrections(name: &str, mut document: Value) -> Value {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/expected_fix.json");
    let text = std::fs::read_to_string(&path)
        .unwrap_or_else(|error| panic!("read {}: {error}", path.display()));
    let corrections: Value = serde_json::from_str(&text)
        .unwrap_or_else(|error| panic!("parse {}: {error}", path.display()));
    let prefix = format!("{name}/");
    for (key, fix) in corrections["overrides"].as_object().unwrap() {
        let Some(case_name) = key.strip_prefix(&prefix) else {
            continue;
        };
        let case = document["cases"]
            .as_array_mut()
            .unwrap()
            .iter_mut()
            .find(|case| case["name"] == *case_name)
            .unwrap_or_else(|| panic!("{key}: correction matches no fixture case"));
        case["expected_fix"] = fix.clone();
    }
    document
}

fn cases(name: &str) -> Vec<Value> {
    fixture(name)["cases"]
        .as_array()
        .cloned()
        .unwrap_or_default()
}

fn zone(name: &str) -> TimeZone {
    TimeZone::get(name).unwrap_or_else(|error| panic!("unknown time zone {name}: {error}"))
}

/// A stored wall clock, `YYYY-MM-DD HH:MM:SS`.
fn wall(text: &str) -> DateTime {
    text.replace(' ', "T")
        .parse()
        .unwrap_or_else(|error| panic!("bad wall clock {text:?}: {error}"))
}

fn wall_text(wall: DateTime) -> String {
    wall.strftime("%Y-%m-%d %H:%M:%S").to_string()
}

fn string<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    value[key].as_str()
}

fn events(case: &Value) -> Vec<Event> {
    case["events"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|spec| Event {
            id: string(spec, "id").unwrap().to_string(),
            title: string(spec, "title").unwrap().to_string(),
            description: string(spec, "description").map(str::to_string),
            location: string(spec, "location").map(str::to_string),
            start_at: wall(string(spec, "startAt").unwrap()),
            end_at: string(spec, "endAt").map(wall),
            all_day: spec["allDay"].as_bool().unwrap(),
            recurrence_rule: string(spec, "recurrenceRule").map(str::to_string),
            recurrence_end: string(spec, "recurrenceEnd").map(wall),
            created_at: wall(string(spec, "createdAt").unwrap()),
            updated_at: wall(string(spec, "updatedAt").unwrap()),
            attendees: spec["attendees"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|attendee| Attendee {
                    name: string(attendee, "name").map(str::to_string),
                    email: string(attendee, "email").map(str::to_string),
                })
                .collect(),
        })
        .collect()
}

fn window(range: &Value) -> Window {
    Window {
        start: string(range, "start").map(wall),
        end: string(range, "end").map(wall),
    }
}

/// The PHP exception class a failed run-date search corresponds to, which is what the
/// fixture records. PHP distinguishes them by class; the crate reports the reason.
fn php_class(error: &calendar::RecurrenceError) -> &'static str {
    match error {
        calendar::RecurrenceError::NoRunDate(message) => match *message {
            "Impossible CRON expression" | "Unable to return nearest weekday" => "RuntimeException",
            "Undefined array key" => "ErrorException",
            "Union of day searches is empty" => "TypeError",
            _ => "ValueError",
        },
        calendar::RecurrenceError::OutOfRange(_) => "OutOfRangeException",
    }
}

/// Reports the first line where two ICS files differ, so a drift is readable in the test log.
fn assert_same_ics(case: &Value, actual: &str, context: &str) {
    let expected = case["expected_fix"]
        .as_str()
        .or_else(|| case["expected"].as_str())
        .unwrap();
    if actual == expected {
        return;
    }
    let mut message = context.to_string();
    for (index, (actual_line, expected_line)) in actual.lines().zip(expected.lines()).enumerate() {
        if actual_line != expected_line {
            message.push_str(&format!(
                "  line {}: expected {expected_line:?}\n           actual   {actual_line:?}\n",
                index + 1
            ));
            break;
        }
    }
    message.push_str(&format!(
        "  expected {} lines, actual {} lines\n--- expected ---\n{expected}\n--- actual ---\n{actual}",
        expected.lines().count(),
        actual.lines().count()
    ));
    panic!("{}", message);
}

#[test]
fn cron_next_run_matches_php() {
    let mut checked = 0;
    for case in cases("cron-next-run") {
        let expression = case["expression"].as_str().unwrap();
        let tz_name = case["timezone"].as_str().unwrap();
        let tz = zone(tz_name);
        let name = format!("{expression:?} in {tz_name} after {}", case["after"]);
        let rule = RecurrenceRule::parse(expression);
        assert_eq!(
            rule.is_ok(),
            case["valid"].as_bool().unwrap(),
            "{name}: validity differs"
        );
        let Ok(rule) = rule else {
            continue;
        };
        assert_eq!(rule.expression(), expression, "{name}: expression");
        let mut cursor = ZonedDateTime::new(
            Timestamp::from_second(case["after"].as_i64().unwrap()).unwrap(),
            tz.clone(),
        );
        for (index, run) in case["runs"].as_array().unwrap().iter().enumerate() {
            match (rule.next_run(&cursor), run.as_array().map(Vec::as_slice)) {
                (Ok(next), Some([wall, offset, utc])) => {
                    assert_eq!(
                        wall_text(next.datetime()),
                        wall.as_str().unwrap(),
                        "{name}, run {index}: wall clock"
                    );
                    assert_eq!(
                        i64::from(next.offset().seconds()),
                        offset.as_i64().unwrap(),
                        "{name}, run {index}: UTC offset"
                    );
                    assert_eq!(
                        wall_text(Offset::UTC.to_datetime(next.timestamp())),
                        utc.as_str().unwrap(),
                        "{name}, run {index}: UTC"
                    );
                    // The calendar code advances its cursor by one exact minute.
                    let next_at =
                        Timestamp::from_second(next.timestamp().as_second() + 60).unwrap();
                    cursor = ZonedDateTime::new(next_at, tz.clone());
                }
                (Err(error), None) => {
                    assert_eq!(
                        run.as_str(),
                        Some(php_class(&error)),
                        "{name}, run {index}: the search fails differently"
                    );
                }
                (result, recorded) => {
                    panic!(
                        "{name}, run {index}: PHP recorded {recorded:?}, Rust returned {result:?}"
                    )
                }
            }
            checked += 1;
        }
    }
    assert!(
        checked > 500,
        "only {checked} runs checked; the fixture looks truncated"
    );
}

#[test]
fn expansion_matches_php() {
    let mut checked = 0;
    for case in cases("expansion") {
        let name = case["name"].as_str().unwrap();
        let tz = zone(case["timezone"].as_str().unwrap());
        let events = events(&case);
        let window = match &case["range"] {
            Value::Null => Window::default(),
            range => window(range),
        };
        let listing = calendar::list(&events, window, &tz).unwrap();
        let actual: Vec<Value> = listing
            .occurrences
            .iter()
            .map(|occurrence| {
                json!({
                    "id": occurrence.event.id,
                    "startAt": wall_text(occurrence.start_at),
                    "endAt": occurrence.end_at.map(wall_text),
                    "isRecurrenceInstance": occurrence.is_recurrence_instance,
                    "originalEventId": occurrence.is_recurrence_instance.then_some(occurrence.event.id.as_str()),
                })
            })
            .collect();
        assert_eq!(
            actual,
            *case["expected"].as_array().unwrap(),
            "{name}: occurrences differ"
        );
        checked += actual.len();
    }
    assert!(
        checked > 400,
        "only {checked} occurrences checked; the fixture looks truncated"
    );
}

#[test]
fn ics_export_matches_php() {
    for case in cases("ics-export") {
        let name = case["name"].as_str().unwrap();
        let tz = zone(case["timezone"].as_str().unwrap());
        let events = events(&case);
        let window = match &case["range"] {
            Value::Null => Window::default(),
            range => window(range),
        };
        let listing = calendar::list(&events, window, &tz).unwrap();
        let actual = ics::encode(
            &listing,
            &tz,
            &IcsOptions {
                calendar: Calendar::Export,
                now: wall(case["now"].as_str().unwrap()),
            },
        )
        .unwrap();
        assert_same_ics(
            &case,
            &actual,
            &format!("ICS export differs from PHP for {name}:\n"),
        );
    }
}

#[test]
fn ics_feed_matches_php() {
    for case in cases("ics-feed") {
        let name = case["name"].as_str().unwrap();
        let tz = zone(case["timezone"].as_str().unwrap());
        let now = wall(case["now"].as_str().unwrap());
        let events = events(&case);
        // The controller derives the window from the request time; check that derivation.
        let derived = feed::window(now, &tz).unwrap();
        let recorded = window(&case["range"]);
        assert_eq!(
            (derived.start, derived.end),
            (recorded.start, recorded.end),
            "{name}: feed window differs"
        );
        let listing = feed::listing(&events, now, &tz).unwrap();
        let actual = ics::encode(
            &listing,
            &tz,
            &IcsOptions {
                calendar: Calendar::Feed {
                    name: case["feedName"].as_str(),
                },
                now,
            },
        )
        .unwrap();
        assert_same_ics(
            &case,
            &actual,
            &format!("ICS feed differs from PHP for {name}:\n"),
        );
    }
}

#[test]
fn ics_import_matches_php() {
    for case in cases("ics-import") {
        let name = case["name"].as_str().unwrap();
        let tz = zone(case["timezone"].as_str().unwrap());
        let imported = ics::import(case["ics"].as_str().unwrap(), &tz).unwrap();
        let actual: Vec<Value> = imported
            .iter()
            .map(|event| {
                json!({
                    "title": event.title,
                    "description": event.description,
                    "location": event.location,
                    "startAt": wall_text(event.start_at),
                    "endAt": event.end_at.map(wall_text),
                    "allDay": event.all_day,
                })
            })
            .collect();
        assert_eq!(
            actual,
            *case["expected"].as_array().unwrap(),
            "{name}: imported events differ"
        );
    }
}
