//! Transport-independent Telegram pipeline regressions.

use app::domains::telegram::{batch, deliver};
use opencompany_channels::{Actor, ConversationKind, Destination, Event, EventKind, Message};
use serde_json::json;

fn update(text: &str) -> Event {
    Event {
        idempotency_key: "42".into(),
        actor: Some(Actor {
            id: "123".into(),
            username: None,
            is_bot: false,
            is_chat: false,
        }),
        destination: Some(Destination {
            channel: "123".into(),
            thread: Some("5".into()),
            kind: ConversationKind::Direct,
        }),
        provider_kind: "message".into(),
        kind: EventKind::Message {
            message: Message {
                id: "1".into(),
                text: text.into(),
                reply_to: None,
                media_group: None,
                files: vec![],
            },
        },
        payload: json!({}),
    }
}

#[test]
fn text_batches_are_actor_and_topic_local() {
    // A reply, command or different topic must never be merged into a previous prompt.
    let first = update("hello");
    let other_text = update("world");
    assert_eq!(batch::key(&first), batch::key(&other_text));
    assert!(batch::key(&first).is_some());
    let mut other_topic = update("world");
    other_topic.destination.as_mut().unwrap().thread = Some("6".into());
    assert_ne!(batch::key(&first), batch::key(&other_topic));
    let mut reply = update("world");
    if let EventKind::Message { message } = &mut reply.kind {
        message.reply_to = Some("10".into());
    }
    assert!(batch::key(&reply).is_none());
    assert!(batch::key(&update("/link")).is_none());
}

#[test]
fn long_deliveries_split_on_unicode_boundaries_without_losing_text() {
    // Astral characters consume two UTF-16 units on the Bot API.
    let text = "🙂".repeat(6000) + "\nfinal";
    let parts = deliver::parts(&text);
    assert!(parts.len() > 1);
    assert!(parts.iter().all(|part| part.encode_utf16().count() <= 4096));
    assert_eq!(parts.concat(), text);
}

#[test]
fn retry_uses_telegram_delay_and_distinguishes_ambiguous_delivery() {
    use opencompany_channels::Error;
    use std::time::Duration;

    assert_eq!(
        deliver::retry_delay(&Error::RateLimited {
            retry_after: Some(Duration::from_secs(90))
        }),
        Some(90)
    );
    assert_eq!(deliver::retry_delay(&Error::Transport), None);
}

/// Live smoke is opt-in and performs only a Bot API identity check.
#[tokio::test]
async fn live_telegram_identity_smoke() {
    let Ok(token) = std::env::var("OPENCOMPANY_TELEGRAM_TEST_BOT_TOKEN") else {
        return;
    };
    use opencompany_channels::telegram::{Config, Telegram};
    let bot = Telegram::new(Config::hosted(token, "avok_live_test".into()).unwrap()).unwrap();
    assert!(bot.identity().await.is_ok(), "Telegram getMe failed");
}

#[path = "support/openapi.rs"]
mod openapi;

/// Exercise the post-normalization routes through Avok's actual middleware.
#[tokio::test]
async fn telegram_commands_use_the_normalized_paths() {
    use laravel::{
        config::Env,
        crypt::{Cipher, Encrypter},
        testing::MakesHttpRequests,
    };
    let key = Encrypter::generate_key(Cipher::Aes256Cbc);
    let env = Env::from_iter([
        ("APP_ENV", "testing"),
        ("APP_URL", "http://localhost"),
        ("APP_KEY", key.as_str()),
        ("SESSION_DRIVER", "memory"),
        ("CACHE_STORE", "memory"),
        (
            "DATABASE_URL",
            "postgres://fixture@localhost/telegram_contract_test",
        ),
    ]);
    let app = app::app::configure(env).unwrap().create();
    let workspace = uuid::Uuid::nil();
    for command in [
        "check-health",
        "sync-profile",
        "webhook/rotate-secret",
        "repair",
    ] {
        let response = app
            .post(format!("/api/v1/workspaces/{workspace}/telegram/{command}"))
            .await;
        response.assert_status(419);
        if std::env::var_os("OPENCOMPANY_OPENAPI_TEST_BUNDLE").is_some() {
            openapi::assert_response(
                &response,
                "post",
                &format!("/workspaces/{{workspace}}/telegram/{command}"),
                419,
            );
        }
    }
    for previous in [
        "health-check",
        "profile-sync",
        "webhook/secret-rotation",
        "repairs",
    ] {
        app.post(format!(
            "/api/v1/workspaces/{workspace}/telegram/{previous}"
        ))
        .await
        .assert_status(404);
    }
}
