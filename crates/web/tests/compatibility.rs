//! Shared PHP data-format vectors that pin wire and cache behavior.

use serde_json::{Value, json};
use web::php_compat::{
    entities::html_entity_decode,
    float::{float_to_string, json_float},
    json::php_json_encode,
    strings::{numeric_float, string_cast},
    strip_tags::strip_tags,
    url::{filter_validate_url, http_build_query, parse_url_host, rawurlencode},
    utf8::utf8_to_utf8,
};

#[test]
fn recorded_php_value_formats() {
    let suite: Value = serde_json::from_str(include_str!(
        "../../../../tests/conformance/web/compat.json"
    ))
    .unwrap();
    let cases = |key| suite[key].as_array().unwrap().iter();
    for case in cases("casts") {
        assert_eq!(json!(string_cast(&case["value"])), case["string"], "{case}");
        let parsed = numeric_float(&case["value"]);
        assert_eq!(
            parsed.is_some(),
            case["is_numeric"].as_bool().unwrap(),
            "{case}"
        );
        assert_eq!(
            parsed.filter(|value| value.is_finite()),
            case["float"].as_f64(),
            "{case}"
        );
    }
    for case in cases("floats") {
        let value: f64 = case["value"].as_str().unwrap().parse().unwrap();
        assert_eq!(float_to_string(value), case["string"], "{case}");
        assert_eq!(json_float(value), case["json"], "{case}");
    }
    for case in cases("json") {
        let flags = case["flags"].as_u64().unwrap() as u32;
        assert_eq!(
            php_json_encode(&case["value"], flags),
            case["output"],
            "{}",
            case["name"]
        );
    }
    for case in cases("query") {
        let params = case["params"]
            .as_object()
            .unwrap()
            .clone()
            .into_iter()
            .collect::<Vec<_>>();
        assert_eq!(
            http_build_query(&params),
            case["output"],
            "{}",
            case["name"]
        );
    }
    for case in cases("rawurlencode") {
        assert_eq!(
            rawurlencode(case["input"].as_str().unwrap()),
            case["output"],
            "{case}"
        );
    }
    for case in cases("urls") {
        let url = case["url"].as_str().unwrap();
        assert_eq!(
            json!(parse_url_host(url).unwrap_or_default().to_ascii_lowercase()),
            case["host"],
            "{case}"
        );
        assert_eq!(
            filter_validate_url(url),
            case["valid"].as_bool().unwrap(),
            "{case}"
        );
    }
    for case in cases("strip_tags") {
        assert_eq!(
            strip_tags(case["input"].as_str().unwrap()),
            case["output"],
            "{case}"
        );
    }
    for case in cases("entities") {
        assert_eq!(
            html_entity_decode(case["input"].as_str().unwrap()),
            case["output"],
            "{case}"
        );
    }
    for case in cases("utf8") {
        let bytes = hex_bytes(case["input_hex"].as_str().unwrap());
        assert_eq!(
            utf8_to_utf8(&bytes).as_bytes(),
            hex_bytes(case["output_hex"].as_str().unwrap()),
            "{case}"
        );
    }
}

/// Decode the fixture's byte sequences, which can include invalid UTF-8.
fn hex_bytes(hex: &str) -> Vec<u8> {
    (0..hex.len())
        .step_by(2)
        .map(|start| u8::from_str_radix(&hex[start..start + 2], 16).unwrap())
        .collect()
}

#[test]
fn recorded_named_entity_table() {
    let suite: Value = serde_json::from_str(include_str!(
        "../../../../tests/conformance/web/entities.json"
    ))
    .unwrap();
    for (entity, result) in suite["entities"].as_object().unwrap() {
        assert_eq!(html_entity_decode(entity), *result, "{entity}");
    }
}
