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
    app.get("/api/v1/client-config")
        .await
        .assert_ok()
        .assert_json(json!({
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

#[laravel::test]
async fn a_disk_in_one_workspace_is_invisible_to_another(_app: Application) -> laravel::Result<()> {
    use app::models::workspace_scope::WorkspaceScope;
    use laravel::str::Uuid;

    let first = Uuid::new_v4();
    let second = Uuid::new_v4();
    // Insert fixtures directly inside the test transaction. The shipped
    // repository must handle the very same record ID differently per scope.
    laravel::db::query!(
        "INSERT INTO public.workspaces (id, name, slug)
         VALUES ({first}, 'First', 'first'), ({second}, 'Second', 'second')"
    )
    .statement()
    .await?;
    laravel::db::query!(
        "INSERT INTO public.workspace_disks (id, workspace_id, name, driver)
         VALUES ('test-disk', {first}, 'Test disk', 'local')"
    )
    .statement()
    .await?;
    assert!(
        WorkspaceScope::new(first)
            .contains_disk("test-disk")
            .await?
    );
    assert!(
        !WorkspaceScope::new(second)
            .contains_disk("test-disk")
            .await?
    );
    Ok(())
}

#[tokio::test]
async fn spa_navigation_and_api_failures_use_separate_fallbacks() {
    use std::path::Path;

    // Exercise the configured prefix on a disposable directory with only built
    // asset fixtures. Nothing should serve the SPA shell for missing API or asset paths.
    let mut env = app::testing::environment();
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/spa");
    // Laravel skips host checks in local and testing environments.
    env.set(vec![
        ("APP_ENV".into(), "staging".into()),
        ("APP_URL".into(), "http://localhost".into()),
        ("SESSION_DRIVER".into(), "memory".into()),
        (
            "APP_KEY".into(),
            laravel::crypt::Encrypter::generate_key(laravel::crypt::Cipher::Aes256Cbc),
        ),
        ("SPA_BASE_PATH".into(), "/next".into()),
        (
            "SPA_DIST_DIR".into(),
            fixture.to_string_lossy().into_owned(),
        ),
        (
            "ARTIFACT_ORIGIN".into(),
            "https://artifacts.example.test".into(),
        ),
        ("FORM_ORIGIN".into(), "https://forms.example.test".into()),
    ]);
    let app = app::app::configure(env)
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
    app.get("/next/assets/app.js")
        .await
        .assert_ok()
        .assert_see("avokFixture");
    app.get("/next/assets/missing.js").await.assert_status(404);
    app.get("/next/assets/missing").await.assert_status(404);
    app.get("/outside-next").await.assert_status(404);
    app.get("/up")
        .await
        .assert_ok()
        .assert_dont_see("Avok fixture");
    app.get("/api/v1/missing")
        .await
        .assert_status(404)
        .assert_dont_see("Avok fixture");
    app.get("/api/v1/invalid")
        .await
        .assert_status(422)
        .assert_json(json!({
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

async fn invalid_input() -> laravel::Result<()> {
    Err(InvalidInput::new()
        .with("name", "The name field is required.")
        .into())
}
