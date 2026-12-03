//! Exercise the wire contract independently of the gateway and check its published artifacts.

use std::{error::Error, fs, path::Path};

use opencompany_stream::{
    ClientFrame, Cursor, EventPage, ServerFrame, Topic, WireError, decode_client, decode_server,
    decode_sse_event, encode_client, encode_server, encode_sse_event, schemas,
};
use serde_json::{Value, json};

const FIXTURES: &str = "../../../tests/conformance/stream";

#[test]
fn committed_schemas_and_examples_agree() -> Result<(), Box<dyn Error>> {
    // All examples must satisfy the schema and survive the Rust codecs without shape changes.
    let directory = Path::new(env!("CARGO_MANIFEST_DIR")).join(FIXTURES);
    for (name, exported) in schemas() {
        let path = directory.join("schema").join(format!("{name}.json"));
        let committed: Value = serde_json::from_slice(&fs::read(path)?)?;
        assert_eq!(committed, exported, "{name} schema drift");
        let validator = jsonschema::validator_for(&committed)?;
        let examples: Vec<Value> = serde_json::from_slice(&fs::read(
            directory.join("examples").join(format!("{name}.json")),
        )?)?;
        assert!(!examples.is_empty(), "{name} must have examples");
        for example in examples {
            validator
                .validate(&example)
                .map_err(|error| error.to_string())?;
            let wire = serde_json::to_string(&example)?;
            let round_trip = match name {
                "client" => encode_client(&decode_client(&wire)?)?,
                "server" => {
                    let frame = decode_server(&wire)?;
                    let sse = encode_sse_event(&frame)?;
                    assert_eq!(decode_sse_event(&sse)?, frame);
                    encode_server(&frame)?
                }
                "event-page" => serde_json::to_string(&serde_json::from_str::<EventPage>(&wire)?)?,
                _ => return Err(format!("missing example handler for {name}").into()),
            };
            assert_eq!(serde_json::from_str::<Value>(&round_trip)?, example);
        }
    }
    Ok(())
}

#[test]
fn cursors_preserve_order_and_reject_noncanonical_values() -> Result<(), Box<dyn Error>> {
    // Clients can store the full u64 range without JSON number precision loss.
    let namespace = [0x12; 16];
    let earlier = Cursor::new(namespace, 255);
    let later = Cursor::new(namespace, u64::MAX);
    assert!(earlier < later && earlier.to_string() < later.to_string());
    assert_eq!(later.to_string().parse::<Cursor>()?, later);
    assert_eq!(later.position(), u64::MAX);
    assert_eq!(later.namespace(), namespace);
    for malformed in [
        "v2.12121212121212121212121212121212.ffffffffffffffff",
        "v1.12121212121212121212121212121212.FFFFFFFFFFFFFFFF",
        "v1.12121212121212121212121212121212.ff",
        "v1.12121212121212121212121212121212.fffffffffffffff💡",
    ] {
        assert!(malformed.parse::<Cursor>().is_err(), "{malformed}");
    }
    Ok(())
}

#[test]
fn topics_match_exact_scope_with_only_the_declared_optional_selector() -> Result<(), Box<dyn Error>>
{
    // An unscoped task selector receives all routed tasks. Other scopes match exactly.
    let decode = |value: Value| serde_json::from_value::<Topic>(value);
    let tasks = decode(json!({"name":"task.updated"}))?;
    let task = decode(json!({"name":"task.updated","task_id":"task-1"}))?;
    let other = decode(json!({"name":"task.updated","task_id":"task-2"}))?;
    let channel = decode(json!({"name":"chat.message.created","channel_id":"task-1"}))?;
    assert!(tasks.matches(&task));
    assert!(task.matches(&task));
    assert!(!task.matches(&tasks));
    assert!(!task.matches(&other));
    assert!(!tasks.matches(&channel));
    assert!(decode(json!({"name":"chat.message.created","channel_id":"*"})).is_err());
    assert!(decode(json!({"name":"chat.message.created"})).is_err());
    assert!(decode(json!({"name":"workspace.event","event_type":"run.*"})).is_err());
    assert!(
        !decode(json!({"name":"workspace.event","event_type":"run.failed"}))?.matches(&decode(
            json!({"name":"workspace.event","event_type":"run.completed"})
        )?)
    );
    Ok(())
}

#[test]
fn codecs_check_direction_size_and_sse_boundaries() -> Result<(), Box<dyn Error>> {
    // SSE framing must not turn a newline in a JSON value into a second SSE event.
    let wire =
        r#"{"type":"error","code":"forbidden","message":"line 1\n\nevent: fake","action":"none"}"#;
    let frame = decode_server(wire)?;
    let sse = encode_sse_event(&frame)?;
    assert_eq!(sse.lines().count(), 3);
    assert_eq!(decode_sse_event(&sse.replace('\n', "\r\n"))?, frame);
    assert!(decode_sse_event(&(sse.clone() + &sse)).is_err());
    assert!(decode_sse_event(sse.trim_end()).is_err());
    assert!(decode_client(wire).is_err());
    assert!(decode_server(r#"{"type":"pong","nonce":"ping-1"}"#).is_err());
    assert!(matches!(
        decode_client(&" ".repeat(8193)),
        Err(WireError::TooLarge)
    ));
    assert!(matches!(
        decode_server(&" ".repeat(65537)),
        Err(WireError::TooLarge)
    ));
    let _: ClientFrame =
        decode_client(r#"{"type":"pong","nonce":"ping-1","future_optional_field":true}"#)?;
    let _: ServerFrame = decode_server(wire)?;
    Ok(())
}

#[test]
fn untrusted_json_survives_nested_frame_decoding() -> Result<(), Box<dyn Error>> {
    // The app turns on arbitrary precision. Compare the nested payload against a direct JSON parse.
    let page = include_str!("../../../../tests/conformance/stream/examples/server.json");
    let examples: Vec<Value> = serde_json::from_str(page)?;
    let mut event = examples
        .into_iter()
        .find(|value| value["type"] == "event")
        .ok_or("missing durable example")?;
    let payload: Value = serde_json::from_str(
        r#"{"nested":[-4,18446744073709551616,123456789012345678901234567890.000001]}"#,
    )?;
    event["event"]["payload"] = payload;
    let wire = serde_json::to_string(&event)?;
    let direct: Value = serde_json::from_str(&wire)?;
    let round_trip: Value = serde_json::from_str(&encode_server(&decode_server(&wire)?)?)?;
    assert_eq!(round_trip, direct);
    assert!(direct["event"]["payload"]["nested"][2].is_number());
    Ok(())
}

#[test]
fn schema_and_codec_reject_invalid_wire_grammar() -> Result<(), Box<dyn Error>> {
    // Consumers using JSON Schema need the same identifier, cursor and sequence bounds.
    let [(_, client_schema), (_, server_schema), (_, page_schema)] = schemas();
    let client = jsonschema::validator_for(&client_schema)?;
    let server = jsonschema::validator_for(&server_schema)?;
    let page = jsonschema::validator_for(&page_schema)?;
    for invalid in [
        json!({"type":"subscribe","subscription_id":"lane","topic":{"name":"workspace.event","event_type":"run.*"}}),
        json!({"type":"subscribe","subscription_id":"lane","topic":{"name":"chat.typing","channel_id":""}}),
        json!({"type":"subscribe","subscription_id":"lane","topic":{"name":"unknown"}}),
        json!({"type":"subscribe","subscription_id":"lane","topic":{"name":"object.changed"},"after":"bad-cursor"}),
    ] {
        assert!(!client.is_valid(&invalid), "{invalid}");
        assert!(decode_client(&invalid.to_string()).is_err(), "{invalid}");
    }
    for seq in [0_u64, 4_294_967_296] {
        let invalid = json!({
            "type":"ephemeral", "subscription_id":"lane", "stream_id":"stream-1",
            "seq":seq, "update":{"kind":"stream_end"}
        });
        assert!(!server.is_valid(&invalid), "{invalid}");
        assert!(decode_server(&invalid.to_string()).is_err(), "{invalid}");
    }
    let missing_pagination_fields = json!({
        "data": [],
        "meta": {"has_more": false, "through": Cursor::new([0; 16], 0)}
    });
    assert!(!page.is_valid(&missing_pagination_fields));
    assert!(serde_json::from_value::<EventPage>(missing_pagination_fields).is_err());
    Ok(())
}
