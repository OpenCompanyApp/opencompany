//! Conformance and authentication vectors for the two RSA-authenticated chat
//! providers. Signed vectors contain only test public keys and bearer values.

#![cfg(any(feature = "teams", feature = "google-chat"))]

use std::{collections::BTreeSet, sync::Arc};

use async_trait::async_trait;
use http::{HeaderMap, Method, header::AUTHORIZATION};
use opencompany_channels::{
    Adapter, Button, ButtonAction, Card, CardKind, Error, EventKind, Inbound, RichText, Webhook,
};
use serde_json::{Value, json};

#[cfg(not(feature = "teams"))]
use google_chat::{KeySource, SigningKey};
#[cfg(feature = "google-chat")]
use opencompany_channels::google_chat;
#[cfg(feature = "teams")]
use opencompany_channels::teams;
#[cfg(feature = "teams")]
use teams::{KeySource, SigningKey};

struct FixedKeys(SigningKey);

#[async_trait]
impl KeySource for FixedKeys {
    async fn key(&self, kid: &str) -> Result<Option<SigningKey>, Error> {
        Ok((kid == self.0.kid).then(|| self.0.clone()))
    }
}

struct NoToken;

#[cfg(feature = "teams")]
#[async_trait]
impl teams::TokenSource for NoToken {
    async fn fetch(&self) -> Result<teams::AccessToken, Error> {
        panic!("inbound verification must never request outbound credentials")
    }
}

#[cfg(feature = "google-chat")]
#[async_trait]
impl google_chat::TokenSource for NoToken {
    async fn access_token(&self, _: &str) -> Result<String, Error> {
        panic!("inbound verification must never request outbound credentials")
    }
}

fn vectors() -> Value {
    serde_json::from_str(include_str!("fixtures/jwt/vectors.json")).unwrap()
}

fn keys(vectors: &Value) -> SigningKey {
    serde_json::from_value(vectors["key"].clone()).unwrap()
}

async fn receive(
    adapter: &dyn Adapter,
    jwt: &Value,
    event: &Value,
    now: i64,
) -> Result<Inbound, Error> {
    let mut headers = HeaderMap::new();
    headers.insert(
        AUTHORIZATION,
        format!("Bearer {}", jwt.as_str().unwrap()).parse().unwrap(),
    );
    adapter
        .verify_and_parse(Webhook {
            method: &Method::POST,
            headers: &headers,
            body: &serde_json::to_vec(event).unwrap(),
            received_at: now,
        })
        .await
}

/// Verify all signatures and negative claim cases before the adapter parses
/// an interaction payload.
async fn check_jwt(adapter: &dyn Adapter, vectors: &Value, mode: &str, event: &Value) {
    let now = vectors["now"].as_i64().unwrap();
    receive(adapter, &vectors[mode]["valid"], event, now)
        .await
        .unwrap();
    for (name, token) in vectors[mode].as_object().unwrap() {
        if name != "valid" {
            assert_eq!(
                receive(adapter, token, event, now).await.unwrap_err(),
                Error::Unauthorized,
                "{mode}: {name}"
            );
        }
    }
    let missing = adapter
        .verify_and_parse(Webhook {
            method: &Method::POST,
            headers: &HeaderMap::new(),
            body: b"bad json",
            received_at: now,
        })
        .await;
    assert_eq!(missing.unwrap_err(), Error::Unauthorized);
}

fn assert_legacy_message(batch: &Inbound, projection: &Value) {
    let normalized = &batch.events[0];
    let EventKind::Message { message } = &normalized.kind else {
        panic!("expected message");
    };
    assert_eq!(
        json!({"id": message.id, "text": message.text, "actor": normalized.actor.as_ref().unwrap().id}),
        *projection
    );
}

fn approval() -> Card {
    Card {
        kind: CardKind::Approval {
            source: "Release room".into(),
            reason: "Review <prod>".into(),
            expires_in: Some("5 min".into()),
        },
        title: "Ship release".into(),
        fields: vec![("Region".into(), "EU & UK".into())],
        body: RichText::text("One service"),
        buttons: vec![vec![
            Button {
                label: "Approve".into(),
                action: ButtonAction::Callback("approve-123".into()),
            },
            Button {
                label: "Open".into(),
                action: ButtonAction::Link("https://example.com/review".into()),
            },
        ]],
        fallback_url: None,
    }
}

fn snapshot(name: &str) -> Value {
    let snapshots: Value = serde_json::from_str(include_str!("fixtures/jwt/render.json")).unwrap();
    snapshots[name].clone()
}

#[cfg(feature = "teams")]
mod teams_wire {
    use super::*;

    fn adapter(key: SigningKey) -> teams::Teams {
        teams::Teams::new(
            teams::Config {
                app_id: "teams-app".into(),
                bot_id: Some("28:bot".into()),
                service_url: "https://smba.trafficmanager.net/amer/".into(),
            },
            Arc::new(FixedKeys(key)),
            Arc::new(NoToken),
        )
        .unwrap()
    }

    #[tokio::test]
    async fn connection_checks_and_activity_projection() {
        let fixtures: Value = serde_json::from_str(include_str!(
            "../../../../tests/conformance/teams/inbound.json"
        ))
        .unwrap();
        let vectors = vectors();
        let adapter_instance = adapter(keys(&vectors));
        let jwt = &vectors["teams"]["valid"];
        let now = vectors["now"].as_i64().unwrap();
        check_jwt(
            &adapter_instance,
            &vectors,
            "teams",
            &fixtures["events"]["message"],
        )
        .await;

        // A valid RSA signature does not establish a different channel,
        // service URL or a key without the Teams endorsement.
        for (field, value) in [
            ("channelId", "webchat"),
            ("serviceUrl", "https://example.com/"),
        ] {
            let mut payload = fixtures["events"]["message"].clone();
            payload[field] = json!(value);
            assert_eq!(
                receive(&adapter_instance, jwt, &payload, now)
                    .await
                    .unwrap_err(),
                Error::Unauthorized
            );
        }
        let mut key = keys(&vectors);
        key.endorsements.clear();
        assert_eq!(
            receive(&adapter(key), jwt, &fixtures["events"]["message"], now)
                .await
                .unwrap_err(),
            Error::Unauthorized
        );

        let mut receipts = BTreeSet::new();
        for (name, payload) in fixtures["events"].as_object().unwrap() {
            let received = receive(&adapter_instance, jwt, payload, now).await.unwrap();
            let retried = receive(&adapter_instance, jwt, payload, now).await.unwrap();
            assert_eq!(received.events, retried.events);
            assert_eq!(received.response.status(), 200);
            for event in &received.events {
                assert!(receipts.insert(event.idempotency_key.clone()));
                assert_eq!(&event.payload, payload);
                let destination = event.destination.as_ref().unwrap();
                assert_eq!(destination.channel, "19:demo@thread.tacv2");
                let expected_thread = (name != "members").then_some("1700000000000");
                assert_eq!(destination.thread.as_deref(), expected_thread);
            }
            match name.as_str() {
                "message" => assert_legacy_message(&received, &fixtures["php_message"]),
                "members" => {
                    let actual: BTreeSet<_> = received
                        .events
                        .iter()
                        .map(|event| {
                            let EventKind::MemberChange {
                                member_id,
                                new_status,
                                own_bot,
                                ..
                            } = &event.kind
                            else {
                                panic!("expected member change");
                            };
                            (member_id.as_str(), new_status.as_str(), *own_bot)
                        })
                        .collect();
                    assert_eq!(
                        actual,
                        BTreeSet::from([
                            ("28:bot", "member", true),
                            ("29:guest", "member", false),
                            ("29:former", "left", false)
                        ])
                    );
                }
                "reaction" => assert_eq!(
                    received.events[0].kind,
                    EventKind::Reaction {
                        message_id: "1700000000001".into(),
                        added: vec!["like".into()],
                        removed: vec!["heart".into()],
                        counts: vec![],
                    }
                ),
                "execute" | "submit" | "submit_message" => {
                    let EventKind::Button {
                        action, message_id, ..
                    } = &received.events[0].kind
                    else {
                        panic!("expected button");
                    };
                    assert_eq!(action.as_deref(), Some("approve-123"));
                    assert_eq!(message_id.as_deref(), Some("1700000000001"));
                    if name == "execute" {
                        assert_eq!(
                            serde_json::from_slice::<Value>(received.response.body()).unwrap()["statusCode"],
                            200
                        );
                    } else {
                        assert!(received.response.body().is_empty());
                    }
                }
                _ => panic!("missing fixture assertion"),
            }
        }
    }

    #[test]
    fn adaptive_card_snapshot() {
        assert_eq!(teams::render_card(&approval()), snapshot("teams"));
    }

    #[tokio::test]
    async fn live_teams_credentials() {
        use teams::TokenSource;
        let (Ok(app_id), Ok(secret)) = (
            std::env::var("OPENCOMPANY_TEAMS_TEST_APP_ID"),
            std::env::var("OPENCOMPANY_TEAMS_TEST_APP_SECRET"),
        ) else {
            return;
        };
        let tenant = std::env::var("OPENCOMPANY_TEAMS_TEST_TENANT")
            .unwrap_or_else(|_| "botframework.com".into());
        let provider = teams::ClientCredentials::new(&tenant, app_id, secret).unwrap();
        let token = provider.fetch().await.unwrap();
        assert!(!token.value.is_empty());
        assert!(!token.expires_in.is_zero());
    }
}

#[cfg(feature = "google-chat")]
mod google_chat_wire {
    use super::*;
    use opencompany_channels::Content;

    fn adapter(audience: google_chat::Audience, key: SigningKey) -> google_chat::GoogleChat {
        google_chat::GoogleChat::with_keys(
            google_chat::Config {
                audience,
                bot_user_id: "users/999".into(),
            },
            Arc::new(FixedKeys(key)),
            Arc::new(NoToken),
        )
        .unwrap()
    }

    #[tokio::test]
    async fn both_audiences_and_interaction_projection() {
        let fixtures: Value = serde_json::from_str(include_str!(
            "../../../../tests/conformance/google_chat/inbound.json"
        ))
        .unwrap();
        let vectors = vectors();
        for (audience, mode) in [
            (
                google_chat::Audience::ProjectNumber("12345678".into()),
                "project",
            ),
            (
                google_chat::Audience::EndpointUrl("https://example.com/chat".into()),
                "oidc",
            ),
        ] {
            let chat = adapter(audience, keys(&vectors));
            let jwt = &vectors[mode]["valid"];
            let now = vectors["now"].as_i64().unwrap();
            check_jwt(&chat, &vectors, mode, &fixtures["events"]["message"]).await;
            let mut receipts = BTreeSet::new();
            for (name, payload) in fixtures["events"].as_object().unwrap() {
                let received = receive(&chat, jwt, payload, now).await.unwrap();
                let retried = receive(&chat, jwt, payload, now).await.unwrap();
                assert_eq!(received.events, retried.events);
                assert_eq!(received.response.body().as_slice(), b"{}");
                let event = &received.events[0];
                assert_eq!(&event.payload, payload);
                assert!(receipts.insert(event.idempotency_key.clone()));
                assert_eq!(event.destination.as_ref().unwrap().channel, "spaces/AAA");
                match name.as_str() {
                    "message" => {
                        assert_legacy_message(&received, &fixtures["php_message"]);
                        assert_eq!(
                            event.destination.as_ref().unwrap().thread.as_deref(),
                            Some("spaces/AAA/threads/BBB")
                        );
                    }
                    "added" | "removed" => assert_eq!(
                        event.kind,
                        EventKind::MemberChange {
                            member_id: "users/999".into(),
                            old_status: None,
                            new_status: if name == "added" { "member" } else { "left" }.into(),
                            own_bot: true,
                        }
                    ),
                    "click" => {
                        let EventKind::Button {
                            action, message_id, ..
                        } = &event.kind
                        else {
                            panic!("expected button");
                        };
                        assert_eq!(action.as_deref(), Some("approve-123"));
                        assert_eq!(message_id.as_deref(), Some("spaces/AAA/messages/BBB.CCC"));
                        let response = google_chat::synchronous_reply(
                            event,
                            &Content::Text(RichText::text("Received")),
                        )
                        .unwrap();
                        let body: Value = serde_json::from_slice(response.body()).unwrap();
                        assert_eq!(
                            body,
                            json!({"actionResponse": {"type": "NEW_MESSAGE"}, "thread": {"name": "spaces/AAA/threads/BBB"}, "text": "Received", "markupSyntax": "MARKUP_SYNTAX_CHAT"})
                        );

                        // A second click on the same card has its own receipt.
                        let mut later = payload.clone();
                        later["eventTime"] = json!("2025-02-01T10:00:02.000Z");
                        let later = receive(&chat, jwt, &later, now).await.unwrap();
                        assert_ne!(later.events[0].idempotency_key, event.idempotency_key);
                    }
                    _ => panic!("missing fixture assertion"),
                }
            }
        }
    }

    #[test]
    fn cards_v2_snapshot() {
        assert_eq!(
            google_chat::render_card(&approval()),
            snapshot("google_chat")
        );
    }

    #[tokio::test]
    async fn live_google_chat_space_lookup() {
        let (Ok(token), Ok(space)) = (
            std::env::var("OPENCOMPANY_GOOGLE_CHAT_TEST_ACCESS_TOKEN"),
            std::env::var("OPENCOMPANY_GOOGLE_CHAT_TEST_SPACE"),
        ) else {
            return;
        };
        let id = space.strip_prefix("spaces/").expect("space resource name");
        assert!(
            !id.is_empty()
                && id
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
        );
        let client = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(std::time::Duration::from_secs(8))
            .build()
            .unwrap();
        let response = client
            .get(format!("https://chat.googleapis.com/v1/{space}"))
            .bearer_auth(token)
            .send()
            .await
            .map_err(|_| Error::Transport)
            .unwrap();
        assert!(
            response.status().is_success(),
            "Chat API status {}",
            response.status()
        );
        assert_eq!(
            response
                .json::<Value>()
                .await
                .map_err(|_| Error::InvalidResponse)
                .unwrap()["name"],
            space
        );
    }
}
