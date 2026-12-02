//! Validate responses from either backend against the bundled v1 contract.

use std::sync::LazyLock;

use laravel::testing::TestResponse;
use serde_json::{Value, json};

static SPEC: LazyLock<Value> = LazyLock::new(|| {
    let contract = oas3::from_yaml(include_str!("../../../../../api/openapi/dist/openapi.yaml"))
        .expect("parse the bundled OpenAPI document");
    serde_json::to_value(contract).expect("represent the OpenAPI document as JSON")
});

/// Verify response status, declared headers and JSON body using Draft 2020-12.
pub fn assert_response<'a>(
    response: &'a TestResponse,
    method: &str,
    path: &str,
    status: u16,
) -> &'a TestResponse {
    response.assert_status(status);
    let operation = &SPEC["paths"][path][method];
    let responses = &operation["responses"];
    let result = responses
        .get(status.to_string())
        .or_else(|| responses.get("default"))
        .unwrap_or_else(|| panic!("no response defined for {method} {path} {status}"));
    let result = resolve(result);
    let headers = result["headers"].as_object();
    for key in headers.into_iter().flatten().map(|(key, _)| key) {
        assert!(
            response.header(key).is_some(),
            "{method} {path} {status} missing {key}"
        );
    }

    if let Some(schema) = result.pointer("/content/application~1json/schema") {
        let schema = json!({"allOf": [schema], "components": SPEC["components"]});
        let validator = jsonschema::draft202012::options()
            .should_validate_formats(true)
            .build(&schema)
            .expect("compile OpenAPI response schema");
        validator
            .validate(&response.json())
            .unwrap_or_else(|error| {
                panic!("{method} {path} {status} schema violation: {error}");
            });
    } else {
        assert!(
            response.text().is_empty(),
            "{method} {path} {status} must have an empty body"
        );
    }
    response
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
