//! Exercise document version guards and hierarchy through the bundled API.

use laravel::testing::{TestResponse, prelude::*};
use serde_json::json;

#[path = "support/openapi.rs"]
mod openapi;
use openapi::assert_response as conforms;

const COLLECTION: &str = "/workspaces/{workspace}/documents";
const DOCUMENT: &str = "/workspaces/{workspace}/documents/{document}";

async fn setup(app: &Application) -> (String, TestResponse) {
    let cookies = app.get("/api/v1/auth/csrf").await;
    let setup = app
        .post("/api/v1/setup")
        .with_cookies_from(&cookies)
        .header("x-xsrf-token", &cookies.cookie("XSRF-TOKEN").unwrap())
        .json(json!({
            "name": "Ada", "email": "docs@example.test", "workspace_name": "Docs",
            "password": "test-password", "password_confirmation": "test-password"
        }))
        .await;
    setup.assert_status(201);
    (
        format!(
            "/api/v1/workspaces/{}/documents",
            setup.json()["workspace"]["id"].as_str().unwrap()
        ),
        setup,
    )
}

#[laravel::test]
async fn format_only_write_invalidates_base_and_restores_snapshot(app: Application) {
    // The historical content hash alone would miss this format-only write.
    let (base, cookies) = setup(&app).await;
    let xsrf = cookies.cookie("XSRF-TOKEN").unwrap();
    let created = app
        .post(&base)
        .with_cookies_from(&cookies)
        .header("x-xsrf-token", &xsrf)
        .json(json!({"title": "Notes", "content": "<p>Hi</p>", "content_format": "html"}))
        .await;
    conforms(&created, "post", COLLECTION, 201);
    let initial = created.header("ETag").unwrap();
    let url = format!("{base}/{}", created.json()["id"].as_str().unwrap());
    let missing = app
        .patch(&url)
        .with_cookies_from(&cookies)
        .header("x-xsrf-token", &xsrf)
        .json(json!({"content_format": "markdown"}))
        .await;
    conforms(&missing, "patch", DOCUMENT, 428);
    let saved = app
        .patch(&url)
        .with_cookies_from(&cookies)
        .header("x-xsrf-token", &xsrf)
        .header("if-match", initial)
        .json(json!({"content_format": "markdown", "save_version": true}))
        .await;
    conforms(&saved, "patch", DOCUMENT, 200);
    let stale = app
        .patch(&url)
        .with_cookies_from(&cookies)
        .header("x-xsrf-token", &xsrf)
        .header("if-match", initial)
        .json(json!({"content": "stale"}))
        .await;
    conforms(&stale, "patch", DOCUMENT, 412)
        .assert_json_path("document.content_format", "markdown");
    let history = app
        .get(format!("{url}/versions"))
        .with_cookies_from(&cookies)
        .await;
    conforms(
        &history,
        "get",
        concat!("/workspaces/{workspace}/documents/{document}", "/versions"),
        200,
    );
    let version = history.json()["data"][0]["id"].as_str().unwrap().to_owned();
    let restored = app
        .post(format!("{url}/versions/{version}/restore"))
        .with_cookies_from(&cookies)
        .header("x-xsrf-token", &xsrf)
        .header("if-match", saved.header("ETag").unwrap())
        .await;
    conforms(
        &restored,
        "post",
        concat!(
            "/workspaces/{workspace}/documents/{document}",
            "/versions/{version}/restore"
        ),
        200,
    )
    .assert_json_path("content_format", "html");
}

#[laravel::test]
async fn tree_search_comments_and_batch_restore(app: Application) {
    let (base, cookies) = setup(&app).await;
    let xsrf = cookies.cookie("XSRF-TOKEN").unwrap();
    let create = |body| {
        app.post(&base)
            .with_cookies_from(&cookies)
            .header("x-xsrf-token", &xsrf)
            .json(body)
    };
    let folder = create(json!({"title": "Folder", "is_folder": true})).await;
    conforms(&folder, "post", COLLECTION, 201);
    let folder_id = folder.json()["id"].as_str().unwrap().to_owned();
    let folder_url = format!("{base}/{folder_id}");
    let doc = create(json!({"title": "Roadmap", "content": "The lighthouse plan."})).await;
    let url = format!("{base}/{}", doc.json()["id"].as_str().unwrap());
    let show = app.get(&url).with_cookies_from(&cookies).await;
    conforms(&show, "get", DOCUMENT, 200);
    let moved = app
        .patch(&url)
        .with_cookies_from(&cookies)
        .header("x-xsrf-token", &xsrf)
        .json(json!({"parent_id": folder_id}))
        .await;
    conforms(&moved, "patch", DOCUMENT, 200).assert_json_path("parent_id", &folder_id);
    let cycle = app
        .patch(&folder_url)
        .with_cookies_from(&cookies)
        .header("x-xsrf-token", &xsrf)
        .json(json!({"parent_id": folder_id}))
        .await;
    conforms(&cycle, "patch", DOCUMENT, 422);
    let listed = app
        .get(format!("{base}?parent_id={folder_id}"))
        .with_cookies_from(&cookies)
        .await;
    conforms(&listed, "get", COLLECTION, 200).assert_json_path("data.0.title", "Roadmap");
    let search = app
        .get(format!("{base}/search?query=lighthouse"))
        .with_cookies_from(&cookies)
        .await;
    conforms(
        &search,
        "get",
        "/workspaces/{workspace}/documents/search",
        200,
    )
    .assert_json_path("data.0.title", "Roadmap");

    const COMMENTS: &str = "/workspaces/{workspace}/documents/{document}/comments";
    const COMMENT: &str = "/workspaces/{workspace}/documents/{document}/comments/{comment}";
    let comments = format!("{url}/comments");
    let comment = app
        .post(&comments)
        .with_cookies_from(&cookies)
        .header("x-xsrf-token", &xsrf)
        .json(json!({"content": "A note"}))
        .await;
    conforms(&comment, "post", COMMENTS, 201);
    let comment_url = format!("{comments}/{}", comment.json()["id"].as_str().unwrap());
    let list = app.get(&comments).with_cookies_from(&cookies).await;
    conforms(&list, "get", COMMENTS, 200);
    let show = app.get(&comment_url).with_cookies_from(&cookies).await;
    conforms(&show, "get", COMMENT, 200);
    let resolved = app
        .patch(&comment_url)
        .with_cookies_from(&cookies)
        .header("x-xsrf-token", &xsrf)
        .json(json!({"resolved": true}))
        .await;
    conforms(&resolved, "patch", COMMENT, 200).assert_json_path("resolved", true);
    let deleted = app
        .delete(&comment_url)
        .with_cookies_from(&cookies)
        .header("x-xsrf-token", &xsrf)
        .await;
    conforms(&deleted, "delete", COMMENT, 204);

    let trash = app
        .delete(&folder_url)
        .with_cookies_from(&cookies)
        .header("x-xsrf-token", &xsrf)
        .await;
    conforms(&trash, "delete", DOCUMENT, 204);
    let child = app.get(&url).with_cookies_from(&cookies).await;
    conforms(&child, "get", DOCUMENT, 404);
    let restore = app
        .post(format!("{url}/restore"))
        .with_cookies_from(&cookies)
        .header("x-xsrf-token", &xsrf)
        .await;
    conforms(
        &restore,
        "post",
        "/workspaces/{workspace}/documents/{document}/restore",
        404,
    );
    let restore = app
        .post(format!("{folder_url}/restore"))
        .with_cookies_from(&cookies)
        .header("x-xsrf-token", &xsrf)
        .await;
    conforms(
        &restore,
        "post",
        "/workspaces/{workspace}/documents/{document}/restore",
        200,
    );
    let child = app.get(&url).with_cookies_from(&cookies).await;
    conforms(&child, "get", DOCUMENT, 200).assert_json_path("parent_id", &folder_id);

    // Every affected child has an event in the same workspace transaction.
    let events = laravel::db::query!(
        "SELECT count(*)::bigint FROM public.workspace_events WHERE type = 'document.trashed'"
    )
    .scalar::<i64>()
    .await
    .unwrap();
    assert_eq!(events, Some(2));
}
