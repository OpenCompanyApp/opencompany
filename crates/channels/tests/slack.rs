#![cfg(feature = "slack")]
//! Projects Rust's shared envelopes onto Slack's recorded PHP wire fields.

use http::{HeaderMap, Method};
use opencompany_channels::{
    Adapter, Block, Card, Error, EventKind, RichText, Span, Webhook,
    slack::{Config, Slack, render_card, to_markdown},
};
use serde_json::{Value, json};

fn string(value: &Value) -> &str {
    value.as_str().unwrap()
}

fn fixture(contents: &str) -> Value {
    serde_json::from_str(contents).unwrap()
}

#[tokio::test]
async fn signed_webhooks_match_php_wire_snapshots() {
    let wire = fixture(include_str!(
        "../../../../tests/conformance/slack/inbound.json"
    ));
    let mut config = Config::new(string(&wire["secret"]), "fixture");
    config.bot_user_id = Some(string(&wire["bot_user_id"]).into());
    let slack = Slack::new(config).unwrap();
    for case in wire["cases"].as_array().unwrap() {
        let name = string(&case["name"]);
        let request = &case["request"];
        let expected = case["expected_fix"].get("output").unwrap_or(&case["php"]);
        let mut headers = HeaderMap::new();
        for (key, value) in request["headers"].as_object().unwrap() {
            headers.insert(
                key.parse::<http::HeaderName>().unwrap(),
                string(value).parse().unwrap(),
            );
        }
        let webhook = || Webhook {
            method: &Method::POST,
            headers: &headers,
            body: string(&request["body"]).as_bytes(),
            received_at: wire["now"].as_i64().unwrap(),
        };
        let result = slack.verify_and_parse(webhook()).await;
        match expected["status"].as_u64().unwrap() {
            401 => assert_eq!(result.unwrap_err(), Error::Unauthorized, "{name}"),
            400 => assert!(matches!(result, Err(Error::Invalid(_))), "{name}"),
            200 => {
                let inbound = result.unwrap_or_else(|error| panic!("{name}: {error}"));
                assert_eq!(inbound.response.status(), 200, "{name}");
                assert_eq!(
                    inbound.response.body(),
                    string(&expected["content"]).as_bytes(),
                    "{name}"
                );
                assert_eq!(
                    inbound
                        .response
                        .headers()
                        .get("content-type")
                        .map(|v| v.to_str().unwrap()),
                    expected["content_type"].as_str(),
                    "{name}"
                );
                let retry = slack.verify_and_parse(webhook()).await.unwrap();
                assert_eq!(inbound.events, retry.events, "{name}: retry");
                let handlers = expected["handlers"].as_array().unwrap();
                if let Some(record) = handlers.first() {
                    let [event] = inbound.events.as_slice() else {
                        panic!("{name}: expected one event")
                    };
                    let route = |thread: &Value| {
                        let (_, address) = string(thread).split_once(':').unwrap();
                        let (channel, root) = address.split_once(':').unwrap();
                        let actual = event.destination.as_ref().unwrap();
                        assert_eq!(actual.channel, channel, "{name}");
                        assert_eq!(
                            actual.thread.as_deref(),
                            (!root.is_empty()).then_some(root),
                            "{name}"
                        );
                    };
                    match &event.kind {
                        EventKind::Message { message } | EventKind::File { message } => {
                            let php = &record["message"];
                            assert_eq!(json!(message.id), php["id"], "{name}");
                            assert_eq!(json!(message.text), php["text"], "{name}");
                            let actor = event.actor.as_ref().unwrap();
                            assert_eq!(json!(actor.id), php["author"]["userId"], "{name}");
                            assert_eq!(json!(actor.is_bot), php["author"]["isBot"], "{name}");
                            route(&record["threadId"]);
                            if name == "message_with_files" {
                                assert_eq!(message.files[0].file_id, "F0RDC39U1");
                                assert_eq!(
                                    json!(message.files[0].size),
                                    php["attachments"][0]["size"]
                                );
                                assert_eq!(
                                    json!(message.files[0].mime_type),
                                    php["attachments"][0]["mimeType"]
                                );
                            }
                            if name == "app_mention" {
                                assert_eq!(event.provider_kind, "app_mention");
                            }
                        }
                        EventKind::Edit { message } => {
                            assert_eq!(record["handler"], "message_edited");
                            assert_eq!(json!(message.id), record["message"]["ts"]);
                            assert_eq!(json!(message.text), record["message"]["text"]);
                            // The shared destination represents an actual thread, when present.
                            assert!(event.destination.as_ref().unwrap().thread.is_none());
                        }
                        EventKind::Delete { message_ids } => {
                            assert_eq!(record["handler"], "message_deleted");
                            assert_eq!(json!(message_ids[0]), record["deletedTs"]);
                        }
                        EventKind::Reaction {
                            message_id,
                            added,
                            removed,
                            ..
                        } => {
                            assert_eq!(json!(message_id), record["messageId"]);
                            let changes = match string(&record["handler"]) {
                                "reaction_added" => added,
                                "reaction_removed" => removed,
                                _ => panic!("{name}"),
                            };
                            assert_eq!(json!(changes), json!([record["emoji"]]));
                            assert_eq!(
                                json!(event.actor.as_ref().unwrap().id),
                                record["user"]["userId"]
                            );
                        }
                        EventKind::Button {
                            action, message_id, ..
                        } => {
                            assert_eq!(record["handler"], "action");
                            assert_eq!(json!(action), record["value"]);
                            assert_eq!(message_id.as_deref(), Some("1548261231.000200"));
                            assert_eq!(
                                event.payload["actions"][0]["action_id"],
                                record["actionId"]
                            );
                            route(&record["threadId"]);
                        }
                        EventKind::Command { name, argument, .. } => {
                            assert_eq!(record["handler"], "slash_command");
                            assert_eq!(format!("/{name}"), string(&record["command"]));
                            assert_eq!(json!(argument), record["text"]);
                        }
                        EventKind::Provider => {
                            assert_eq!(
                                event.payload["view"]["callback_id"], record["callbackId"],
                                "{name}"
                            );
                            if name == "view_submission" {
                                assert_eq!(
                                    event.payload["view"]["state"]["values"],
                                    record["values"]
                                );
                            }
                        }
                        other => panic!("{name}: {other:?}"),
                    }
                } else {
                    match name {
                        "member_joined_channel"
                        | "member_left_channel"
                        | "channel_join_subtype" => {
                            let event = &inbound.events[0];
                            let EventKind::MemberChange { new_status, .. } = &event.kind else {
                                panic!("{name}")
                            };
                            assert_eq!(
                                new_status,
                                if name == "member_left_channel" {
                                    "left"
                                } else {
                                    "member"
                                }
                            );
                        }
                        "app_rate_limited"
                        | "unknown_envelope"
                        | "channel_name_subtype"
                        | "pinned_item_subtype" => {
                            assert!(
                                matches!(inbound.events[0].kind, EventKind::Provider),
                                "{name}"
                            );
                        }
                        _ => assert!(inbound.events.is_empty(), "{name}"),
                    }
                }
            }
            _ => panic!("{name}"),
        }
    }
}

#[test]
fn rich_text_and_cards_match_recorded_wire_format() {
    let wire = fixture(include_str!(
        "../../../../tests/conformance/slack/render.json"
    ));
    for case in wire["to_markdown"].as_array().unwrap() {
        let expected = case["expected_fix"].get("output").unwrap_or(&case["php"]);
        assert_eq!(
            to_markdown(string(&case["input"])),
            string(expected),
            "{}",
            case["input"]
        );
    }
    let adapter = Slack::new(Config::new("fixture", "fixture")).unwrap();
    let outgoing = [
        vec![Span::Bold("Check".into()), Span::Text(" & <raw>".into())],
        vec![Span::Link {
            label: "View".into(),
            url: "https://example.test/?a=1&b=2".into(),
        }],
        vec![Span::Text("Email iris@example.com or ping @iris".into())],
        vec![
            Span::Strike("removed".into()),
            Span::Text(" and ".into()),
            Span::Italic("kept".into()),
        ],
    ];
    let cases = wire["from_markdown"].as_array().unwrap();
    assert_eq!(outgoing.len(), cases.len());
    for (spans, case) in outgoing.into_iter().zip(cases) {
        let expected = case["expected_fix"].get("output").unwrap_or(&case["php"]);
        assert_eq!(
            adapter.render(&RichText(vec![Block::Paragraph(spans)])),
            string(expected)
        );
    }
    for case in wire["cards"].as_array().unwrap() {
        let expected = case["expected_fix"].get("blocks").unwrap_or(&case["php"]);
        let card: Card = serde_json::from_value(case["card"].clone()).unwrap();
        assert_eq!(
            json!(render_card(&card).unwrap()),
            *expected,
            "{}",
            case["name"]
        );
    }
}

#[tokio::test]
async fn live_auth_test_when_configured() {
    if let Ok(token) = std::env::var("OPENCOMPANY_SLACK_TEST_BOT_TOKEN") {
        let slack = Slack::new(Config::new("unused-in-live-auth-test", token)).unwrap();
        assert!(!slack.bot_user_id().await.unwrap().is_empty());
    }
}

#[tokio::test]
async fn verifies_original_bytes_and_installation_before_accepting_events() {
    // All installations can share an app signing secret. A valid signature
    // from a different installation must never get a receipt on this one.
    let wire = fixture(include_str!(
        "../../../../tests/conformance/slack/inbound.json"
    ));
    let request = &wire["cases"][1]["request"];
    let mut headers = HeaderMap::new();
    for (key, value) in request["headers"].as_object().unwrap() {
        headers.insert(
            key.parse::<http::HeaderName>().unwrap(),
            string(value).parse().unwrap(),
        );
    }
    let body = string(&request["body"]).as_bytes();
    let now = wire["now"].as_i64().unwrap();
    let signed = |body, received_at| Webhook {
        method: &Method::POST,
        headers: &headers,
        body,
        received_at,
    };

    let mut config = Config::new(string(&wire["secret"]), "fixture");
    config.team_id = Some("TDIFFERENT".into());
    let other = Slack::new(config).unwrap();
    assert_eq!(
        other.verify_and_parse(signed(body, now)).await.unwrap_err(),
        Error::Unauthorized
    );

    let mut config = Config::new(string(&wire["secret"]), "fixture");
    config.team_id = Some("T123ABC456".into());
    let slack = Slack::new(config).unwrap();
    let accepted = slack
        .verify_and_parse(signed(body, now + 300))
        .await
        .unwrap();
    assert_eq!(
        accepted.events[0].idempotency_key,
        "slack:event:Ev123ABC456"
    );
    assert_eq!(
        slack
            .verify_and_parse(signed(body, now + 301))
            .await
            .unwrap_err(),
        Error::Unauthorized
    );

    let mut rewritten = body.to_vec();
    rewritten.push(b' ');
    assert_eq!(
        slack
            .verify_and_parse(signed(&rewritten, now))
            .await
            .unwrap_err(),
        Error::Unauthorized
    );
}
