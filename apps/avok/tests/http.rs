//! HTTP contract exercised through Laravel's mounted routes and middleware.

use app::http::api_v1::{CursorMeta, CursorPage, CursorQuery, ErrorEnvelope, Id};
use laravel::{testing::prelude::*, validation::InvalidInput};
use serde_json::{json, to_value};

#[laravel::test]
async fn health_and_api_misses_use_their_own_response_contracts(app: Application) {
    app.get("/up").await.assert_ok();
    app.get("/api/v1/workspaces/missing/disks")
        .await
        .assert_status(404)
        .assert_json(json!({"message": "Not found.", "code": "not_found"}));
    app.post("/api/v1/workspaces/missing/disks")
        .await
        .assert_status(404)
        .assert_json(json!({"message": "Not found.", "code": "not_found"}));
    app.get("/api/v1/client-config").await.assert_ok().assert_json(json!({
        "spa_base_path": "/",
        "auth": {"setup_required": true, "registration_open": true},
        "realtime": {"driver": "stream", "url": "/api/v1/workspaces/"},
        "uploads": {"max_file_size_bytes": 104857600}
    }));
    assert_eq!(app.config().queue.default, "sync");
}

#[test]
fn shared_wire_types_serialize_in_the_spa_contract_shape() {
    let errors = InvalidInput::new().with("name", "The name field is required.");
    assert_eq!(
        to_value(ErrorEnvelope::validation(&errors)).unwrap(),
        json!({
            "message": "The name field is required.",
            "code": "validation_failed",
            "errors": { "name": ["The name field is required."] }
        })
    );

    let page = CursorPage {
        data: vec![Id("42".into())],
        meta: CursorMeta {
            next_cursor: None,
            prev_cursor: Some("cursor".into()),
            has_more: false,
        },
    };
    assert_eq!(
        to_value(page).unwrap(),
        json!({
            "data": ["42"],
            "meta": {"next_cursor": null, "prev_cursor": "cursor", "has_more": false}
        })
    );

    assert_eq!(
        CursorQuery {
            cursor: None,
            limit: None
        }
        .validated_limit()
        .unwrap(),
        25
    );
    assert!(
        CursorQuery {
            cursor: Some(String::new()),
            limit: Some(101)
        }
        .validated_limit()
        .is_err()
    );
}

#[tokio::test]
async fn spa_navigation_and_api_failures_use_separate_fallbacks() {
    use std::path::Path;

    // Exercise the configured prefix on a disposable directory with only built
    // asset fixtures. Nothing should serve the SPA shell for missing API or asset paths.
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/site/public");
    // Laravel skips host checks in local and testing environments.
    let env = app::testing::environment(vec![
        ("APP_ENV".into(), "staging".into()),
        ("APP_URL".into(), "http://localhost".into()),
        ("SESSION_DRIVER".into(), "memory".into()),
        (
            "APP_KEY".into(),
            laravel::crypt::Encrypter::generate_key(laravel::crypt::Cipher::Aes256Cbc),
        ),
        ("SPA_BASE_PATH".into(), "/next".into()),
        ("SPA_DIST_DIR".into(), fixture.to_string_lossy().into_owned()),
        ("ARTIFACT_ORIGIN".into(), "https://artifacts.example.test".into()),
        ("FORM_ORIGIN".into(), "https://forms.example.test".into()),
    ]);
    let app = app::configure(env)
        .unwrap()
        .with_routing(|routing, _| {
            routing.api(|router| {
                router.get("/v1/invalid", invalid_input);
            });
            routing.web(|router| {
                router.get("/api/v1/invalid-session", invalid_input);
            });
        })
        .try_create()
        .unwrap();

    app.get("/next/settings/account")
        .await
        .assert_ok()
        .assert_see("Avok fixture");
    // A Telegram launch uses its own client entry point and never mounts the web shell.
    app.get("/next/telegram/mini-app?panel=approvals")
        .await
        .assert_ok()
        .assert_see("Avok Telegram fixture");
    app.get("/next/assets/app.js")
        .await
        .assert_ok()
        .assert_see("avokFixture")
        .assert_header_missing("cache-control");
    // A browser asks for a page again on every visit, and keeps its copy when nothing changed.
    for path in ["/next/settings/account", "/next/index.html", "/next/telegram/mini-app"] {
        let page = app.get(path).await;
        page.assert_ok().assert_header("cache-control", "no-cache");
        let modified = page.header("last-modified").unwrap();
        app.get(path)
            .header("if-modified-since", modified)
            .await
            .assert_status(304)
            .assert_header("cache-control", "no-cache");
    }
    // An installation upgraded in place can contain files under the old storage path.
    app.get("/next/storage").await.assert_status(404);
    app.get("/next/%73torage/legacy.txt").await.assert_status(404);
    app.get("/next/assets/missing.js").await.assert_status(404);
    app.get("/next/assets/missing").await.assert_status(404);
    app.get("/outside-next").await.assert_status(404);
    app.get("/up").await.assert_ok().assert_dont_see("Avok fixture");
    app.get("/api/v1/missing")
        .await
        .assert_status(404)
        .assert_dont_see("Avok fixture");
    app.get("/api/v1/invalid").await.assert_status(422).assert_json(json!({
        "message": "The name field is required.",
        "code": "validation_failed",
        "errors": {"name": ["The name field is required."]}
    }));
    app.get("/api/v1/invalid-session")
        .header("accept", "text/html")
        .await
        .assert_status(422)
        .assert_json_path("code", "validation_failed");
    app.post("/api/v1/invalid")
        .await
        .assert_status(405)
        .assert_header_contains("allow", "GET");

    for host in ["artifacts.example.test", "forms.example.test"] {
        app.get("/next").header("host", host).await.assert_ok();
    }
    app.get("/next")
        .header("host", "foreign.example.test")
        .await
        .assert_status(400);
}

#[tokio::test]
async fn the_root_spa_serves_bookmark_redirects_and_avatar_assets() {
    // The client is built into `public/` here, as it is by default. The framework sends the files in
    // that folder itself, before the fallback, unless a route answers first.
    let site = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/site");
    let env = app::testing::environment(vec![
        ("APP_ENV".into(), "testing".into()),
        ("DATABASE_URL".into(), "postgres://test@localhost/avok_test".into()),
        ("CACHE_STORE".into(), "memory".into()),
        ("SESSION_DRIVER".into(), "memory".into()),
        ("APP_URL".into(), "http://localhost".into()),
        ("SPA_BASE_PATH".into(), "/".into()),
        ("APP_BASE_PATH".into(), site.to_string_lossy().into_owned()),
    ]);
    let app = app::configure(env).unwrap().try_create().unwrap();

    for (path, text) in [
        ("/", "Avok fixture"),
        ("/index.html", "Avok fixture"),
        ("/settings/account", "Avok fixture"),
        ("/telegram.html", "Avok Telegram fixture"),
        ("/telegram/mini-app", "Avok Telegram fixture"),
    ] {
        let page = app.get(path).await;
        page.assert_ok()
            .assert_see(text)
            .assert_header("cache-control", "no-cache");
    }
    app.get("/assets/app.js")
        .await
        .assert_ok()
        .assert_header_missing("cache-control");

    // The fixture has the public storage folder of an installation upgraded in place.
    for path in [
        "/storage",
        "/storage/",
        "/storage/legacy.txt",
        "//storage/legacy.txt",
        "/./storage/legacy.txt",
        "/%73torage/legacy.txt",
        "/%2Fstorage/legacy.txt",
        "/Storage/legacy.txt",
    ] {
        app.get(path)
            .await
            .assert_status(404)
            .assert_dont_see("Legacy static file fixture");
    }

    // Retired bookmarks preserve encoded and repeated query values. A
    // double slash belongs to the existing host, even if it looks like a URL.
    for (path, target) in [
        (
            "/next/w/test-workspace/docs?tag=a%2Bb&tag=a%20b",
            "http://localhost/w/test-workspace/docs?tag=a%2Bb&tag=a%20b",
        ),
        ("/next//foreign.example.test", "http://localhost//foreign.example.test"),
    ] {
        let response = app.get(path).header("host", "localhost").await;
        response.assert_status(301);
        assert_eq!(response.header("location"), Some(target));
    }
    app.get("/app-assets/missing")
        .header("accept", "text/html")
        .await
        .assert_status(404);

    // Confirm the shell is available so a fallthrough would be observable.
    app.get("/settings/account")
        .await
        .assert_ok()
        .assert_see("Avok fixture");
    let asset = format!(
        "/agent-avatars/{}.svg",
        hex::encode(<sha2::Sha256 as sha2::Digest>::digest("New Agent"))
    );
    let avatar = app.get(&asset).header("accept", "text/html").await;
    avatar.assert_ok();
    assert_eq!(avatar.header("content-type"), Some("image/svg+xml"));
    assert!(avatar.text().starts_with("<svg "));
    avatar.assert_dont_see("Avok fixture");

    for path in ["/agent-avatars", "/agent-avatars/invalid.svg", "/agent-avatars/invalid"] {
        let missing = app.get(path).header("accept", "text/html").await;
        missing.assert_status(404);
        assert!(missing.text().is_empty());
        assert_eq!(missing.header("content-type"), None);
    }
}

async fn invalid_input() -> laravel::Result<()> {
    Err(InvalidInput::new().with("name", "The name field is required.").into())
}
