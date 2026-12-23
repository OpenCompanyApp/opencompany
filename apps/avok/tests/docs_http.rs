//! Exercise document version guards and hierarchy through the bundled API.

use laravel::testing::{TestRequest, TestResponse, prelude::*};
use serde_json::json;

#[path = "support/identity.rs"]
mod identity;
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
        .header("x-xsrf-token", cookies.cookie("XSRF-TOKEN").unwrap())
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
    conforms(&missing, "patch", DOCUMENT, 428).assert_json_path("code", "precondition_required");
    assert_eq!(missing.header("ETag"), Some(initial));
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
    conforms(&stale, "patch", DOCUMENT, 412).assert_json_path("code", "precondition_failed");
    assert_eq!(stale.header("ETag"), saved.header("ETag"));
    let current = app.get(&url).with_cookies_from(&cookies).await;
    conforms(&current, "get", DOCUMENT, 200).assert_json_path("content_format", "markdown");
    assert_eq!(current.header("ETag"), stale.header("ETag"));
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
    let snapshot = app
        .get(format!("{url}/versions/{version}"))
        .with_cookies_from(&cookies)
        .await;
    conforms(
        &snapshot,
        "get",
        "/workspaces/{workspace}/documents/{document}/versions/{version}",
        200,
    )
    .assert_json_path("content_format", "html");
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

    // A stemmed query cannot pass the literal fallback. Indexing and full
    // text search are available on installations without an embedding model.
    let stemmed = app
        .get(format!("{base}/search?query=lighthouses"))
        .with_cookies_from(&cookies)
        .await;
    conforms(
        &stemmed,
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

#[laravel::test]
async fn attachment_download_rechecks_the_document_and_file_placement(app: Application) {
    // A grant can be used without the session, but cannot outlive document access.
    let _disk = laravel::storage::fake("local").unwrap();
    let (base, cookies) = setup(&app).await;
    let xsrf = cookies.cookie("XSRF-TOKEN").unwrap();
    let created = app
        .post(&base)
        .with_cookies_from(&cookies)
        .header("x-xsrf-token", &xsrf)
        .json(json!({"title": "Notes"}))
        .await;
    let path = format!(
        "{base}/{}/attachments",
        created.json()["id"].as_str().unwrap()
    );
    const ATTACHMENTS: &str = "/workspaces/{workspace}/documents/{document}/attachments";
    const ATTACHMENT: &str =
        "/workspaces/{workspace}/documents/{document}/attachments/{attachment}";
    const GRANT: &str =
        "/workspaces/{workspace}/documents/{document}/attachments/{attachment}/download-url";
    let uploaded = app
        .post(&path)
        .with_cookies_from(&cookies)
        .header("x-xsrf-token", &xsrf)
        .header("content-type", "multipart/form-data; boundary=docs-test")
        .body(concat!(
            "--docs-test\r\n",
            "Content-Disposition: form-data; name=\"file\"; filename=\"notes.txt\"\r\n",
            "Content-Type: text/plain\r\n\r\n",
            "private notes\r\n",
            "--docs-test--\r\n",
        ))
        .await;
    conforms(&uploaded, "post", ATTACHMENTS, 201);
    let attachment = uploaded.json();
    let detail = format!("{path}/{}", attachment["id"].as_str().unwrap());
    let download = attachment["download_url"].as_str().unwrap();
    let page = app.get(&path).with_cookies_from(&cookies).await;
    conforms(&page, "get", ATTACHMENTS, 200);
    let metadata = app.get(&detail).with_cookies_from(&cookies).await;
    conforms(&metadata, "get", ATTACHMENT, 200);
    let bytes = app.get(download).with_cookies_from(&cookies).await;
    conforms(
        &bytes,
        "get",
        "/workspaces/{workspace}/documents/{document}/attachments/{attachment}/download",
        200,
    );
    assert_eq!(bytes.text(), "private notes");
    assert_eq!(bytes.header("x-content-type-options"), Some("nosniff"));
    assert_eq!(bytes.header("cache-control"), Some("private, no-store"));
    assert!(
        bytes
            .header("content-disposition")
            .unwrap()
            .contains("notes.txt")
    );

    let grant = app
        .post(format!("{detail}/download-url"))
        .with_cookies_from(&cookies)
        .header("x-xsrf-token", &xsrf)
        .await;
    conforms(&grant, "post", GRANT, 200);
    assert_eq!(grant.header("cache-control"), Some("private, no-store"));
    let granted = grant.json();
    let signed = url::Url::parse(granted["url"].as_str().unwrap()).unwrap();
    let request = format!("{}?{}", signed.path(), signed.query().unwrap());
    let bytes = app.get(&request).await;
    conforms(
        &bytes,
        "get",
        "/document-attachment-downloads/{workspace}/{document}/{attachment}",
        200,
    );
    assert_eq!(bytes.text(), "private notes");
    app.get(format!("{request}&tamper=yes"))
        .await
        .assert_status(403);

    let deleted = app
        .delete(&detail)
        .with_cookies_from(&cookies)
        .header("x-xsrf-token", &xsrf)
        .await;
    conforms(&deleted, "delete", ATTACHMENT, 204);
    app.get(&request).await.assert_status(404);
    app.get(download)
        .with_cookies_from(&cookies)
        .await
        .assert_status(404);
}

fn acting(request: TestRequest, actor: &str) -> TestRequest {
    request
        .with_session(app::testing::acting_as(actor))
        .with_session(json!({"_token": "docs-test-xsrf"}))
        .header("x-xsrf-token", "docs-test-xsrf")
}

#[laravel::test]
async fn sharing_is_inherited_and_admin_cannot_bypass_it(app: Application) {
    // A readable folder can contain a child individually shared with someone
    // else. Recursive mutation must fail before touching even the folder.
    let workspace = laravel::str::Uuid::new_v4();
    for (actor, role) in [
        ("doc-owner", "member"),
        ("doc-admin", "admin"),
        ("doc-reader", "member"),
    ] {
        identity::actor_in_workspace(actor, workspace, role)
            .await
            .unwrap();
    }
    let base = format!("/api/v1/workspaces/{workspace}/documents");
    let folder = acting(app.post(&base), "doc-owner")
        .json(json!({"title": "Folder", "is_folder": true}))
        .await;
    conforms(&folder, "post", COLLECTION, 201);
    let folder_id = folder.json()["id"].as_str().unwrap().to_owned();
    let document = acting(app.post(&base), "doc-owner")
        .json(
            json!({"title": "Hidden match", "parent_id": folder_id, "viewer_ids": ["doc-reader"]}),
        )
        .await;
    conforms(&document, "post", COLLECTION, 201);
    let url = format!("{base}/{}", document.json()["id"].as_str().unwrap());

    let readable = acting(app.get(&url), "doc-reader").await;
    conforms(&readable, "get", DOCUMENT, 200);
    let denied_edit = acting(app.patch(&url), "doc-reader")
        .json(json!({"title": "Cannot edit"}))
        .await;
    conforms(&denied_edit, "patch", DOCUMENT, 403)
        .assert_json_path("code", "document_editor_required");

    let concealed = acting(app.get(&url), "doc-admin").await;
    conforms(&concealed, "get", DOCUMENT, 404).assert_json_path("code", "not_found");
    for suffix in ["comments", "versions", "attachments"] {
        acting(app.get(format!("{url}/{suffix}")), "doc-admin")
            .await
            .assert_status(404);
    }
    let search = acting(app.get(format!("{base}/search?query=match")), "doc-admin").await;
    conforms(
        &search,
        "get",
        "/workspaces/{workspace}/documents/search",
        200,
    )
    .assert_json_path("data", json!([]));
    let folder_url = format!("{base}/{folder_id}");
    let denied_trash = acting(app.delete(&folder_url), "doc-admin").await;
    conforms(&denied_trash, "delete", DOCUMENT, 404);
    acting(app.get(&folder_url), "doc-admin")
        .await
        .assert_status(200);
    acting(app.get(&url), "doc-owner").await.assert_status(200);
}

fn with_fake_embeddings() -> Application {
    use app::domains::memory::{Embedder, Space};
    use app::models::workspace_scope::WorkspaceScope;
    use async_trait::async_trait;
    use std::sync::Arc;

    struct Fake {
        space: Space,
    }

    #[async_trait]
    impl Embedder for Fake {
        fn space(&self) -> &Space {
            &self.space
        }

        async fn embed(
            &self,
            _: &WorkspaceScope,
            texts: &[String],
        ) -> laravel::Result<Vec<Vec<f32>>> {
            Ok(texts
                .iter()
                .map(|text| {
                    if text == "different width" {
                        vec![1.0, 0.0, 0.0]
                    } else {
                        vec![1.0, 0.0]
                    }
                })
                .collect())
        }
    }

    // Use real queue jobs, worker, pgvector and PostgreSQL search, with a
    // deterministic embedding transport that never opens a network connection.
    app::testing::configure()
        .with_services(|services| {
            services.instance_as::<dyn Embedder>(Arc::new(Fake {
                space: Space {
                    provider: "fixture".into(),
                    model: "fixture".into(),
                    key: "memory-ci-fixture".into(),
                },
            }));
        })
        .refresh_database()
        .create()
}

#[laravel::test(app = with_fake_embeddings)]
async fn hybrid_search_keeps_unindexed_text_and_isolates_cache_and_vectors(app: Application) {
    use laravel::str::Uuid;

    let first = Uuid::new_v4();
    let second = Uuid::new_v4();
    let author = "index-owner";
    let other = "index-foreign";
    identity::actor_in_workspace(author, first, "admin")
        .await
        .unwrap();
    identity::actor_in_workspace(other, second, "admin")
        .await
        .unwrap();

    let create = |workspace, actor: &str, title, content| {
        acting(
            app.post(format!("/api/v1/workspaces/{workspace}/documents")),
            actor,
        )
        .json(json!({"title":title,"content":content}))
    };
    let indexed = create(first, author, "Ranked", "fleet deployment").await;
    conforms(&indexed, "post", COLLECTION, 201);
    let sibling = create(first, author, "Same text", "fleet deployment").await;
    conforms(&sibling, "post", COLLECTION, 201);
    let foreign = create(second, other, "Another workspace", "fleet deployment").await;
    conforms(&foreign, "post", COLLECTION, 201);

    // Per-workspace dedupe shares one cache entry between the two first
    // documents, while the same content in the other workspace has its own.
    let cached = laravel::db::query!(
        "SELECT count(*) FROM embedding_cache WHERE workspace_id IN ({first}, {second})"
    )
    .scalar::<i64>()
    .await
    .unwrap();
    assert_eq!(cached, Some(2));

    let index_id = indexed.json()["id"].as_str().unwrap().to_owned();
    let pending = Uuid::new_v4().to_string();
    laravel::db::query!(
        "INSERT INTO public.documents (id, workspace_id, title, content, author_id)
         VALUES ({pending}, {first}, 'Pending', 'operational playbook', {author})"
    )
    .statement()
    .await
    .unwrap();

    let results = app
        .get(format!(
            "/api/v1/workspaces/{first}/documents/search?query=operational%20playbook"
        ))
        .with_session(app::testing::acting_as(author))
        .await;
    conforms(
        &results,
        "get",
        "/workspaces/{workspace}/documents/search",
        200,
    );
    let results = results.json();
    let rows = results["data"].as_array().unwrap();
    assert!(rows.iter().any(|row| row["id"] == index_id));
    assert_eq!(rows[0]["id"], pending);
    assert!(rows.iter().all(|row| row["title"] != "Another workspace"));

    // A second vector width must keep the original workspace's vectors.
    let resized = create(second, other, "Wider vector", "different width").await;
    conforms(&resized, "post", COLLECTION, 201);
    let dimensions = laravel::db::query!(
        "SELECT count(DISTINCT vector_dims(embedding)) FROM document_chunks
          WHERE workspace_id IN ({first}, {second})"
    )
    .scalar::<i64>()
    .await
    .unwrap();
    assert_eq!(dimensions, Some(2));
    let owned = laravel::db::query!(
        "SELECT count(*) FROM document_chunks WHERE workspace_id = {first} AND vector_dims(embedding) = 2"
    ).scalar::<i64>().await.unwrap();
    assert_eq!(owned, Some(2));
}
