//! Translation of an MCP tool's input schema into the JSON Schema the agent runtime uses.
//!
//! An MCP server publishes each tool with a JSON Schema for its arguments. That schema
//! can use anything JSON Schema allows: type unions, `$ref`, `oneOf`, constraints. The
//! agent runtime asks every tool for the small, closed subset of JSON Schema that
//! providers accept, so the server's schema is narrowed to it here, exactly as the
//! PHP `McpSchemaTranslator` and `McpProxyTool::parameters()` did. The vectors in
//! `tests/conformance/mcp` were recorded from those two and are run unchanged.
//!
//! Two shapes come out:
//!
//! * [`translate`] is the object schema handed to the model: one `type` per property
//!   (`string` when the server named none or something else), `enum` on strings,
//!   `items` on arrays (`string` when the server gave none), nested `properties` on
//!   objects, and the names of the required properties hoisted into the object's
//!   `required` list. It is the shape Laravel's `JsonSchema` factory serialised.
//! * [`parameters`] is the flat map the external-tool registry used: top-level
//!   properties only, `required` as a flag on the property, and the server's `type`
//!   copied as written.
//!
//! # What is kept and what is not
//!
//! `title`, `default`, `minimum` and every other constraint are dropped: the PHP
//! adapters dropped them, and a constraint the model cannot see in the schema it is
//! given is enforced by the server anyway. Descriptions are kept because they are how
//! the model learns what an argument means. They are written by the server and are
//! untrusted text; the runtime labels them as such.
//!
//! # Malformed schemas
//!
//! A schema is server-written input, so nothing here fails: where PHP threw a
//! `TypeError` (a property that is not an object, `items` that is not an object, a
//! description that is not a string, `enum` or `required` that is not a list), the
//! translation treats the member as absent. Those cases are recorded in the vectors
//! with `"error": true`, which is what the conformance test asserts. Recursion is
//! capped at [`MAX_DEPTH`] so a server cannot overflow the stack with a
//! self-nesting schema; a property at the cap becomes a `string`.

use serde_json::{Map, Value};

/// Deepest nesting translated. A property at this depth is translated as `string`
/// whatever it claims to be.
pub const MAX_DEPTH: usize = 32;

/// Translates a tool's input schema into the object schema the agent runtime uses.
///
/// `input_schema` is the tool's `inputSchema` member. Anything that is not an object,
/// or an object without properties, translates to `{"type": "object"}`.
pub fn translate(input_schema: &Value) -> Value {
    translate_object(input_schema, 0)
}

/// Translates a tool's input schema into the flat parameter map the external-tool
/// registry used: top-level properties only.
///
/// The key order of the result is the server's, and the `required` list of
/// [`translate`] follows it, because `serde_json` is built with `preserve_order` by
/// this crate.
pub fn parameters(input_schema: &Value) -> Map<String, Value> {
    let mut parameters = Map::new();
    let Some(properties) = member_object(input_schema, "properties") else {
        return parameters;
    };
    let required = required_names(input_schema);
    for (name, definition) in properties {
        let mut parameter = Map::new();
        // The server's `type` is copied as written, a type list included.
        let type_name = definition
            .as_object()
            .and_then(|object| object.get("type"))
            .cloned()
            .unwrap_or(Value::String("string".to_owned()));
        parameter.insert("type".to_owned(), type_name);
        if required.iter().any(|entry| entry == name) {
            parameter.insert("required".to_owned(), Value::Bool(true));
        }
        if let Some(description) = definition
            .as_object()
            .and_then(|object| object.get("description"))
            && !php_empty(description)
        {
            parameter.insert("description".to_owned(), description.clone());
        }
        if let Some(enum_values) = definition.as_object().and_then(|object| object.get("enum"))
            && !php_empty(enum_values)
        {
            parameter.insert("enum".to_owned(), enum_values.clone());
        }
        parameters.insert(name.clone(), Value::Object(parameter));
    }
    parameters
}

/// Builds the object schema for one level: `{ type: object, properties, required }`.
fn translate_object(schema: &Value, depth: usize) -> Value {
    let mut object = Map::new();
    let properties =
        member_object(schema, "properties").filter(|properties| !properties.is_empty());
    let Some(properties) = properties else {
        object.insert("type".to_owned(), Value::String("object".to_owned()));
        return Value::Object(object);
    };
    let required = required_names(schema);
    let mut translated = Map::new();
    let mut required_here = Vec::new();
    for (name, property) in properties {
        let mut value = translate_property(property, depth);
        if let Some(fields) = value.as_object_mut() {
            if required.iter().any(|entry| entry == name) {
                required_here.push(Value::String(name.clone()));
            }
            if let Some(Value::String(description)) = property
                .as_object()
                .and_then(|object| object.get("description"))
            {
                fields.insert("description".to_owned(), Value::String(description.clone()));
            }
        }
        translated.insert(name.clone(), value);
    }
    object.insert("properties".to_owned(), Value::Object(translated));
    object.insert("type".to_owned(), Value::String("object".to_owned()));
    if !required_here.is_empty() {
        object.insert("required".to_owned(), Value::Array(required_here));
    }
    Value::Object(object)
}

/// Translates one property's schema into the narrow type the runtime accepts.
fn translate_property(schema: &Value, depth: usize) -> Value {
    let type_name = schema.as_object().and_then(|object| object.get("type"));
    // At the depth cap the property is a leaf, so a self-nesting schema cannot
    // recurse without end.
    let type_name = if depth >= MAX_DEPTH { None } else { type_name };
    match type_name {
        // A missing type is a string, with the enum a string may carry.
        None => string_type(schema),
        Some(Value::String(name)) => match name.as_str() {
            "string" => string_type(schema),
            "integer" | "number" | "boolean" => Value::Object(Map::from_iter([(
                "type".to_owned(),
                Value::String(name.clone()),
            )])),
            "array" => array_type(schema, depth),
            "object" => translate_object(schema, depth + 1),
            // An unknown type is a plain string; PHP's `match` skipped the enum arm.
            _ => plain_string(),
        },
        // A type list (a union) is not a string, so it took the default arm too.
        Some(_) => plain_string(),
    }
}

/// `{"type": "string"}` with the server's `enum` when it is a list.
fn string_type(schema: &Value) -> Value {
    let mut value = plain_string();
    if let Some(fields) = value.as_object_mut()
        && let Some(Value::Array(enum_values)) =
            schema.as_object().and_then(|object| object.get("enum"))
    {
        fields.insert("enum".to_owned(), Value::Array(enum_values.clone()));
    }
    value
}

fn plain_string() -> Value {
    Value::Object(Map::from_iter([(
        "type".to_owned(),
        Value::String("string".to_owned()),
    )]))
}

/// `{"type": "array", "items": …}`; `items` is a string when the server gave none or
/// something that is not an object.
fn array_type(schema: &Value, depth: usize) -> Value {
    let items = schema
        .as_object()
        .and_then(|object| object.get("items"))
        .filter(|items| items.is_object())
        .map_or_else(plain_string, |items| translate_property(items, depth + 1));
    Value::Object(Map::from_iter([
        ("type".to_owned(), Value::String("array".to_owned())),
        ("items".to_owned(), items),
    ]))
}

/// The `properties` member when it is an object.
fn member_object<'a>(schema: &'a Value, member: &str) -> Option<&'a Map<String, Value>> {
    schema
        .as_object()
        .and_then(|object| object.get(member))
        .and_then(Value::as_object)
}

/// The names in a `required` member, in the server's order. A `required` that is not a
/// list names nothing.
fn required_names(schema: &Value) -> Vec<String> {
    schema
        .as_object()
        .and_then(|object| object.get("required"))
        .and_then(Value::as_array)
        .map(|names| {
            names
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default()
}

/// PHP's `empty()`: the false-y values of the language, which the flat parameter map
/// used to decide whether a description or an enum was worth keeping.
fn php_empty(value: &Value) -> bool {
    match value {
        Value::Null => true,
        Value::Bool(flag) => !flag,
        Value::Number(number) => number.as_f64() == Some(0.0),
        Value::String(text) => text.is_empty() || text == "0",
        Value::Array(items) => items.is_empty(),
        Value::Object(fields) => fields.is_empty(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn required_names_follow_the_server_property_order() {
        let schema = json!({
            "type": "object",
            "properties": {
                "query": {"type": "string"},
                "count": {"type": "integer"},
                "nested": {"type": "object", "properties": {"x": {"type": "string"}}},
                "list": {"type": "array"}
            },
            "required": ["nested", "query"]
        });

        assert_eq!(translate(&schema)["required"], json!(["query", "nested"]));
    }

    #[test]
    fn a_self_nesting_schema_stops_at_the_depth_cap() {
        let mut schema = json!({"type": "object", "properties": {}});
        for _ in 0..(MAX_DEPTH * 4) {
            schema = json!({"type": "object", "properties": {"next": schema}});
        }

        let translated = translate(&schema);

        // Walk down: the first MAX_DEPTH levels are objects, then a string.
        let mut current = &translated;
        for _ in 0..MAX_DEPTH {
            current = &current["properties"]["next"];
            assert_eq!(current["type"], "object");
        }
        current = &current["properties"]["next"];
        assert_eq!(current, &json!({"type": "string"}));
    }

    #[test]
    fn php_empty_matches_the_false_y_values() {
        for empty in [
            json!(null),
            json!(false),
            json!(0),
            json!(""),
            json!("0"),
            json!([]),
            json!({}),
        ] {
            assert!(php_empty(&empty), "{empty}");
        }
        for not_empty in [
            json!(true),
            json!(1),
            json!("x"),
            json!(["x"]),
            json!({"a": 1}),
            json!("00"),
        ] {
            assert!(!php_empty(&not_empty), "{not_empty}");
        }
    }
}
