//! The vectors recorded from PHP in `tests/conformance/mcp`, run unchanged.
//!
//! Each file is produced by `tests/Feature/Conformance/McpConformanceTest.php` and
//! pins one pure adapter. Comparison is structural, with the one allowance the
//! fixture README documents: PHP serialises an empty map as `[]`, so an empty array
//! and an empty object are equal.
//!
//! The same vectors run under `--features serde_json/arbitrary_precision`, the
//! feature the application forces on the whole build, so a difference in how
//! numbers are parsed cannot change a result.

use std::path::PathBuf;

use mcp::Error;
use serde_json::Value;

fn fixture(name: &str) -> Value {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../../tests/conformance/mcp")
        .join(format!("{name}.json"));
    let text = std::fs::read_to_string(&path)
        .unwrap_or_else(|error| panic!("reading {}: {error}", path.display()));
    serde_json::from_str(&text)
        .unwrap_or_else(|error| panic!("parsing {}: {error}", path.display()))
}

fn cases<'a>(document: &'a Value, format: &str) -> &'a [Value] {
    assert_eq!(document["format"], format, "the fixture format changed");
    document["cases"]
        .as_array()
        .expect("a fixture holds a list of cases")
        .as_slice()
}

/// Structural equality with `[]` equal to `{}`.
fn php_equal(actual: &Value, expected: &Value) -> bool {
    match (actual, expected) {
        (Value::Array(a), Value::Object(b)) => a.is_empty() && b.is_empty(),
        (Value::Object(a), Value::Array(b)) => a.is_empty() && b.is_empty(),
        (Value::Array(a), Value::Array(b)) => {
            a.len() == b.len() && a.iter().zip(b).all(|(x, y)| php_equal(x, y))
        }
        (Value::Object(a), Value::Object(b)) => {
            a.len() == b.len()
                && a.iter()
                    .all(|(key, x)| b.get(key).is_some_and(|y| php_equal(x, y)))
        }
        _ => actual == expected,
    }
}

fn assert_php_equal(case: &Value, actual: Value, expected: &Value, member: &str) {
    assert!(
        php_equal(&actual, expected),
        "{}: {member} differs\n  rust: {actual}\n  php:  {expected}",
        case["name"].as_str().unwrap_or("?")
    );
}

#[test]
fn schema_translation_matches_php() {
    let document = fixture("schema-translation");
    let mut compared = 0;
    for case in cases(&document, "opencompany.mcp-schema/v1") {
        let input = &case["inputSchema"];
        let actual = mcp::translate(input);
        if case["error"] != Value::Bool(true) {
            assert_php_equal(case, actual.clone(), &case["schema"], "schema");
            compared += 1;
        }
        // The flat parameter map is derived from the same input and must never
        // fail either.
        let _ = mcp::parameters(input);
    }
    assert!(compared >= 20, "the fixture lost cases: {compared}");
}

#[test]
fn schema_inputs_that_threw_in_php_degrade_instead() {
    let document = fixture("schema-translation");
    let error_case = |name: &str| {
        cases(&document, "opencompany.mcp-schema/v1")
            .iter()
            .find(|case| case["name"] == name)
            .unwrap_or_else(|| panic!("the fixture lost the case {name:?}"))
            .clone()
    };
    let degraded = |name: &str, schema: Value| {
        let case = error_case(name);
        assert_eq!(case["error"], Value::Bool(true));
        let actual = mcp::translate(&case["inputSchema"]);
        assert_php_equal(&case, actual, &schema, "schema");
    };

    degraded(
        "throws in PHP: property schema is not an object",
        serde_json::json!({"type": "object", "properties": {"a": {"type": "string"}}}),
    );
    degraded(
        "throws in PHP: array items is not an object",
        serde_json::json!({"type": "object", "properties": {"a": {"type": "array", "items": {"type": "string"}}}}),
    );
    degraded(
        "throws in PHP: description is not a string",
        serde_json::json!({"type": "object", "properties": {"a": {"type": "string"}}}),
    );
    degraded(
        "throws in PHP: enum is not a list",
        serde_json::json!({"type": "object", "properties": {"a": {"type": "string"}}, "required": ["a"]}),
    );
    // A `required` that is not a list names nothing.
    degraded(
        "throws in PHP: required is not a list",
        serde_json::json!({"type": "object", "properties": {"a": {"type": "string"}}}),
    );
}

#[test]
fn parameters_match_php() {
    let document = fixture("parameters");
    for case in cases(&document, "opencompany.mcp-parameters/v1") {
        let actual = Value::Object(mcp::parameters(&case["inputSchema"]));
        assert_php_equal(case, actual, &case["parameters"], "parameters");
    }
}

#[test]
fn result_normalization_matches_php() {
    let document = fixture("result-normalization");
    let mut compared = 0;
    for case in cases(&document, "opencompany.mcp-result/v1") {
        let expected = &case["normalized"];
        let normalized = mcp::result::normalize_json(&case["result"])
            .expect("every recorded result is a valid tool result")
            .expect("every recorded result is a complete result");
        assert_eq!(
            Value::Bool(normalized.success),
            expected["success"],
            "{}: success differs",
            case["name"].as_str().unwrap_or("?")
        );
        assert_eq!(
            Value::String(normalized.text.clone()),
            expected["text"],
            "{}: text differs",
            case["name"].as_str().unwrap_or("?")
        );
        // `raw` is the result as the typed model keeps it. PHP recorded the array
        // it was given; passing it through the same model is the comparison.
        let php_raw = mcp::result::normalize_json(&expected["raw"])
            .expect("the recorded raw value is a valid result")
            .expect("the recorded raw value is a complete result")
            .raw;
        assert_php_equal(
            case,
            normalized.raw.clone(),
            &php_raw,
            "raw (through the typed model)",
        );
        compared += 1;
    }
    assert!(compared >= 10, "the fixture lost cases: {compared}");
}

#[test]
fn config_import_matches_php() {
    let document = fixture("config-import");
    for case in cases(&document, "opencompany.mcp-config/v1") {
        let name = case["name"].as_str().unwrap_or("?");
        let imported = mcp::config::import(&case["config"]);
        if case["error"] == Value::Bool(true) {
            assert!(
                matches!(imported, Err(Error::InvalidConfig(_))),
                "{name}: PHP threw, Rust must refuse the document"
            );
            continue;
        }
        let imported = imported.unwrap_or_else(|error| panic!("{name}: {error}"));
        let actual: Vec<Value> = imported
            .iter()
            .map(|server| serde_json::to_value(server).expect("plain data"))
            .collect();
        let actual = Value::Array(actual);
        assert_php_equal(case, actual, &case["servers"], "servers");
    }
}

#[test]
fn a_result_that_php_skipped_is_refused_by_the_typed_model() {
    // PHP ignored a block whose type it did not know and returned the other
    // text; the typed model refuses the result, so no part of it is lost quietly.
    let wire = serde_json::json!({"content": [
        {"type": "text", "text": "kept"},
        {"type": "data", "payload": 1}
    ]});

    assert!(matches!(
        mcp::result::normalize_json(&wire),
        Err(Error::Protocol { .. })
    ));
}
