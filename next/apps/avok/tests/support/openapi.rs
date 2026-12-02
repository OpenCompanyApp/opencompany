//! Validate responses from either backend against the bundled v1 contract.

use std::sync::LazyLock;

use laravel::testing::TestResponse;
use serde_json::{Value, json};

static SPEC: LazyLock<Value> = LazyLock::new(|| {
    let input = match std::env::var_os("OPENCOMPANY_OPENAPI_TEST_BUNDLE") {
        Some(path) => std::borrow::Cow::Owned(
            std::fs::read_to_string(path).expect("read the supplied OpenAPI bundle"),
        ),
        None => {
            std::borrow::Cow::Borrowed(include_str!("../../../../../api/openapi/dist/openapi.yaml"))
        }
    };
    let contract = oas3::from_yaml(input).expect("parse the bundled OpenAPI document");
    serde_json::to_value(contract).expect("represent the OpenAPI document as JSON")
});

/// Verify response status, declared headers and JSON body using Draft 2020-12.
#[allow(dead_code)]
pub fn assert_response<'a>(
    response: &'a TestResponse,
    method: &str,
    path: &str,
    status: u16,
) -> &'a TestResponse {
    response.assert_status(status);
    let result = declared_response(method, path, status);
    let headers = result["headers"].as_object();
    for key in headers.into_iter().flatten().map(|(key, _)| key) {
        assert!(
            response.header(key).is_some(),
            "{method} {path} {status} missing {key}"
        );
    }

    if result
        .pointer("/content/application~1json/schema")
        .is_some()
    {
        assert_json_body(method, path, status, &response.json());
    } else if let Some(content) = result.get("content").and_then(Value::as_object) {
        let media_type = response
            .header("content-type")
            .expect("response has a content type");
        let media_type = media_type.split(';').next().expect("MIME essence");
        assert!(
            content.contains_key(media_type) || content.contains_key("*/*"),
            "{method} {path} {status} unexpected media type {media_type}"
        );
    } else {
        assert!(
            response.text().is_empty(),
            "{method} {path} {status} must have an empty body"
        );
    }
    response
}

/// Validate an already decoded JSON body from a real network response.
pub fn assert_json_body(method: &str, path: &str, status: u16, body: &Value) {
    let schema = declared_response(method, path, status)
        .pointer("/content/application~1json/schema")
        .expect("declared JSON response schema");
    let schema = json!({"allOf": [schema], "components": SPEC["components"]});
    let validator = jsonschema::draft202012::options()
        .should_validate_formats(true)
        .build(&schema)
        .expect("compile OpenAPI response schema");
    validator.validate(body).unwrap_or_else(|error| {
        panic!("{method} {path} {status} schema violation: {error}");
    });
}

/// Resolve the matching response, falling back only to a declared default.
fn declared_response(method: &str, path: &str, status: u16) -> &'static Value {
    let responses = &SPEC["paths"][path][method]["responses"];
    let result = responses
        .get(status.to_string())
        .or_else(|| responses.get("default"))
        .unwrap_or_else(|| panic!("no response defined for {method} {path} {status}"));
    resolve(result)
}

/// The bundled spec uses local component references for reusable responses.
fn resolve(value: &Value) -> &Value {
    value
        .get("$ref")
        .and_then(Value::as_str)
        .and_then(|path| path.strip_prefix('#'))
        .map_or(value, |pointer| {
            SPEC.pointer(pointer).expect("resolve bundled response")
        })
}

/// Enumerate tagged operations for area authorization coverage.
#[allow(dead_code)]
pub fn operations(tags: &[&str]) -> Vec<(&'static str, &'static str)> {
    SPEC["paths"]
        .as_object()
        .into_iter()
        .flatten()
        .flat_map(|(path, methods)| {
            methods
                .as_object()
                .into_iter()
                .flatten()
                .filter_map(move |(method, operation)| {
                    operation["tags"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .any(|tag| tag.as_str().is_some_and(|tag| tags.contains(&tag)))
                        .then_some((method.as_str(), path.as_str()))
                })
        })
        .collect()
}
