//! Exercise the Avok calendar and Files endpoints against the SPA contract.

use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use laravel::{
    foundation::Application,
    http::client::Attachment,
    testing::{MakesHttpRequests, TestRequest, TestResponse},
};
use serde_json::{Value, json};
use uuid::Uuid;

#[path = "support/identity.rs"]
mod identity;
#[path = "support/openapi.rs"]
mod openapi;

const OWNER: &str = "files-calendar-admin";
const MEMBER: &str = "files-calendar-member";
const PREFIX: &str = "/workspaces/{workspace}";
const CALENDAR: &str = "/workspaces/{workspace}/calendar";
const FILE: &str = "/workspaces/{workspace}/files/{file}";

fn acting(request: TestRequest) -> TestRequest {
    as_actor(request, OWNER)
}

fn as_actor(request: TestRequest, actor: &str) -> TestRequest {
    request
        .with_session(app::testing::acting_as(actor))
        .with_session(json!({"_token": "files-calendar-xsrf"}))
        .header("x-xsrf-token", "files-calendar-xsrf")
}

fn contract(response: &TestResponse, method: &str, path: &str, status: u16) -> Value {
    openapi::assert_response(response, method, path, status);
    if response
        .header("content-type")
        .is_some_and(|value| value.starts_with("application/json"))
    {
        response.json()
    } else {
        Value::Null
    }
}

fn id(value: &Value) -> &str {
    value["id"].as_str().expect("resource ID")
}

fn href(value: &str) -> String {
    let url = url::Url::parse(value).expect("absolute URL");
    match url.query() {
        Some(query) => format!("{}?{query}", url.path()),
        None => url.path().to_owned(),
    }
}

async fn tenant() -> Uuid {
    let tenant = Uuid::new_v4();
    identity::actor_in_workspace(OWNER, tenant, "admin")
        .await
        .unwrap();
    tenant
}

#[laravel::test]
async fn calendar_window_replays_create_and_conceals_foreign_events(app: Application) {
    let workspace = tenant().await;
    let foreign = tenant().await;
    let base = format!("/api/v1/workspaces/{workspace}/calendar");
    let events = format!("{base}/events");
    let draft = json!({
        "title": "Standup", "start_at": "2026-12-01T10:00:00+01:00",
        "recurrence_rule": "0 9 * * *"
    });
    let event_path = format!("{CALENDAR}/events/{{event}}");
    let mut event = None;
    for _ in 0..2 {
        let response = acting(app.post(&events))
            .header("Idempotency-Key", "standup")
            .json(draft.clone())
            .await;
        let body = contract(&response, "post", &format!("{CALENDAR}/events"), 201);
        if let Some(recorded) = &event {
            assert_eq!(recorded, &body);
        }
        event = Some(body);
    }
    let event = event.unwrap();
    let event_id = id(&event);
    let this_event = format!("{events}/{event_id}");
    let window = format!("{events}?starts_at=2026-12-01T00:00:00Z&ends_at=2026-12-02T10:00:00Z");
    let response = acting(app.get(format!("{window}&limit=1"))).await;
    let body = contract(&response, "get", &format!("{CALENDAR}/events"), 200);
    assert_eq!(body["data"][0]["is_occurrence"], true);
    let cursor = body["meta"]["next_cursor"].as_str().unwrap();
    let next = acting(app.get(format!("{window}&limit=1&cursor={cursor}"))).await;
    let next = contract(&next, "get", &format!("{CALENDAR}/events"), 200);
    assert_eq!(next["data"].as_array().unwrap().len(), 1);
    assert_ne!(body["data"][0]["start_at"], next["data"][0]["start_at"]);
    // A parseable civil date with year zero is not a valid occurrence cursor.
    let year_zero = URL_SAFE_NO_PAD
        .encode(json!({"key": ["0000-12-01T09:00:00", event_id], "backward": false}).to_string());
    let invalid = acting(app.get(format!("{window}&cursor={year_zero}"))).await;
    contract(&invalid, "get", &format!("{CALENDAR}/events"), 422);

    let shown = acting(app.get(&this_event)).await;
    assert_eq!(
        contract(&shown, "get", &event_path, 200)["is_occurrence"],
        false
    );
    let bad_end = acting(app.patch(&this_event))
        .json(json!({"end_at": "2026-11-30T00:00:00Z"}))
        .await;
    assert_eq!(
        contract(&bad_end, "patch", &event_path, 422)["code"],
        "validation_failed"
    );
    let edited = acting(app.patch(&this_event))
        .json(json!({"title": "Planning"}))
        .await;
    assert_eq!(
        contract(&edited, "patch", &event_path, 200)["title"],
        "Planning"
    );
    let foreign_event = format!("/api/v1/workspaces/{foreign}/calendar/events/{event_id}");
    let concealed = acting(app.get(&foreign_event)).await;
    contract(&concealed, "get", &event_path, 404);

    let attendees = format!("{this_event}/attendees");
    let collection = format!("{event_path}/attendees");
    // People from another workspace cannot be invited, and the session names the creator.
    identity::actor_in_workspace(MEMBER, foreign, "member")
        .await
        .unwrap();
    let refused = acting(app.post(&attendees))
        .json(json!({"user_id": MEMBER}))
        .await;
    contract(&refused, "post", &collection, 404);
    let mut forged = draft.clone();
    forged["attendee_ids"] = json!([MEMBER]);
    let refused = acting(app.post(&events))
        .header("Idempotency-Key", "foreign-attendee")
        .json(forged.clone())
        .await;
    contract(&refused, "post", &format!("{CALENDAR}/events"), 404);
    forged["attendee_ids"] = json!([]);
    forged["creator_id"] = json!(MEMBER);
    let created = acting(app.post(&events))
        .header("Idempotency-Key", "forged-creator")
        .json(forged)
        .await;
    let created = contract(&created, "post", &format!("{CALENDAR}/events"), 201);
    assert_eq!(created["creator_id"], OWNER);
    let response = acting(app.post(&attendees))
        .json(json!({"user_id": OWNER}))
        .await;
    let attendee = contract(&response, "post", &collection, 201);
    assert_eq!(attendee["status"], "pending");
    let attendee_url = format!("{attendees}/{}", id(&attendee));
    let attendee_path = format!("{collection}/{{attendee}}");
    let listed = acting(app.get(&attendees)).await;
    assert_eq!(
        contract(&listed, "get", &collection, 200)["data"][0]["id"],
        attendee["id"]
    );
    let edited = acting(app.patch(&attendee_url))
        .json(json!({"status": "accepted"}))
        .await;
    assert_eq!(
        contract(&edited, "patch", &attendee_path, 200)["status"],
        "accepted"
    );
    let retried = acting(app.post(&attendees))
        .json(json!({"user_id": OWNER}))
        .await;
    assert_eq!(
        contract(&retried, "post", &collection, 200)["status"],
        "accepted"
    );
    let shown = acting(app.get(&attendee_url)).await;
    contract(&shown, "get", &attendee_path, 200);
    let removed = acting(app.delete(&attendee_url)).await;
    contract(&removed, "delete", &attendee_path, 204);
    let removed = acting(app.delete(&this_event)).await;
    contract(&removed, "delete", &event_path, 204);
}

#[laravel::test]
async fn calendar_feeds_are_personal_revocable_and_transfer_is_bounded(app: Application) {
    let workspace = tenant().await;
    identity::actor_in_workspace(MEMBER, workspace, "member")
        .await
        .unwrap();
    let base = format!("/api/v1/workspaces/{workspace}/calendar");
    let response = acting(app.post(format!("{base}/feeds")))
        .header("Idempotency-Key", "feed")
        .json(json!({"name": "Planning"}))
        .await;
    let collection = format!("{CALENDAR}/feeds");
    let feed = contract(&response, "post", &collection, 201);
    let url = href(feed["url"].as_str().unwrap());
    assert!(app.get(&url).await.text().contains("X-WR-CALNAME:Planning"));
    let route = format!("{base}/feeds/{}", id(&feed));
    let route_template = format!("{collection}/{{feed}}");
    let listed = acting(app.get(format!("{base}/feeds"))).await;
    assert_eq!(
        contract(&listed, "get", &collection, 200)["data"][0]["id"],
        feed["id"]
    );
    let read = as_actor(app.get(&route), MEMBER).await;
    contract(&read, "get", &route_template, 404);
    let read = acting(app.get(&route)).await;
    contract(&read, "get", &route_template, 200);
    let edited = acting(app.patch(&route))
        .json(json!({"name": "Renamed"}))
        .await;
    assert_eq!(
        contract(&edited, "patch", &route_template, 200)["name"],
        "Renamed"
    );
    assert!(app.get(&url).await.text().contains("X-WR-CALNAME:Renamed"));
    let revoked = acting(app.delete(&route)).await;
    contract(&revoked, "delete", &route_template, 204);
    app.get(&url).await.assert_status(404);

    let ics = b"BEGIN:VCALENDAR\r\nBEGIN:VEVENT\r\nSUMMARY:Imported event\r\nDTSTART:20261202T090000Z\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";
    for _ in 0..2 {
        let import = acting(app.post(format!("{base}/import-file")))
            .header("Idempotency-Key", "ics")
            .attach("file", Attachment::from_data(ics.to_vec(), "events.ics"))
            .await;
        assert_eq!(
            contract(&import, "post", &format!("{CALENDAR}/import-file"), 200)["imported_count"],
            1
        );
    }
    let denied = acting(app.post(format!("{base}/import-url")))
        .header("Idempotency-Key", "private-ics")
        .json(json!({"url": "http://127.0.0.1/calendar.ics"}))
        .await;
    assert!(
        contract(&denied, "post", &format!("{CALENDAR}/import-url"), 422)["errors"]["url"]
            .is_array()
    );
    let export = acting(app.get(format!("{base}/export"))).await;
    contract(&export, "get", &format!("{CALENDAR}/export"), 200);
    assert_eq!(export.text().matches("SUMMARY:Imported event").count(), 1);
}

#[laravel::test]
async fn files_lifecycle_uses_private_versions_and_preserves_independent_trash(app: Application) {
    let _local = app
        .resolve::<laravel::storage::StorageManager>()
        .await
        .fake("local")
        .unwrap();
    let workspace = tenant().await;
    let foreign = tenant().await;
    let base = format!("/api/v1/workspaces/{workspace}");
    let files = format!("{base}/files");
    let folder = acting(app.post(format!("{base}/folders")))
        .header("Idempotency-Key", "folder")
        .json(json!({"name": "Project files"}))
        .await;
    let folder = contract(&folder, "post", &format!("{PREFIX}/folders"), 201);
    let parent = id(&folder);
    // A fresh key sees the existing slot. Each key replays its own status.
    for (key, status) in [
        ("folder", 201),
        ("ensure-folder", 200),
        ("ensure-folder", 200),
    ] {
        let response = acting(app.post(format!("{base}/folders")))
            .header("Idempotency-Key", key)
            .json(json!({"name": "Project files"}))
            .await;
        assert_eq!(
            contract(&response, "post", &format!("{PREFIX}/folders"), status),
            folder
        );
    }
    let first = acting(app.post(&files))
        .header("Idempotency-Key", "first")
        .form([("folder_id", parent)])
        .attach("file", Attachment::from_data(b"Hello".to_vec(), "note.txt"))
        .await;
    let first = contract(&first, "post", &format!("{PREFIX}/files"), 201);
    let file_id = id(&first);
    let file = format!("{files}/{file_id}");
    assert_eq!(first["size_bytes"], 5);
    assert_eq!(first["folder_id"], parent);
    let listed = acting(app.get(format!("{files}?folder_id={parent}&search=note"))).await;
    assert_eq!(
        contract(&listed, "get", &format!("{PREFIX}/files"), 200)["data"][0]["id"],
        file_id
    );
    let shown = acting(app.get(&file)).await;
    assert_eq!(contract(&shown, "get", FILE, 200)["name"], "note.txt");
    let edited = acting(app.patch(&file))
        .json(json!({"name": "renamed.txt", "description": "A note"}))
        .await;
    assert_eq!(contract(&edited, "patch", FILE, 200)["name"], "renamed.txt");
    let nested = acting(app.patch(format!("{files}/{parent}")))
        .json(json!({"folder_id": parent}))
        .await;
    contract(&nested, "patch", FILE, 422);
    let copied = acting(app.post(format!("{file}/copy")))
        .header("Idempotency-Key", "copy")
        .json(json!({"folder_id": null}))
        .await;
    assert_ne!(
        contract(&copied, "post", &format!("{FILE}/copy"), 201)["id"],
        file_id
    );
    let download = acting(app.get(format!("{file}/download"))).await;
    contract(&download, "get", &format!("{FILE}/download"), 200);
    assert_eq!(download.text(), "Hello");
    // A viewer may issue a read grant. An owner's session cannot redeem it once
    // the viewer's membership is revoked.
    let viewer = "files-grant-viewer";
    identity::actor_in_workspace(viewer, workspace, "viewer")
        .await
        .unwrap();
    let signed = as_actor(app.post(format!("{file}/download-url")), viewer).await;
    assert_eq!(signed.header("cache-control"), Some("private, no-store"));
    let signed = contract(&signed, "post", &format!("{FILE}/download-url"), 200);
    let link = href(signed["url"].as_str().unwrap());
    let redeemed = app.get(&link).await;
    let redeem_path = "/file-downloads/{tenant}/{file}/{version}";
    contract(&redeemed, "get", redeem_path, 200);
    assert_eq!(redeemed.text(), "Hello");
    let tampered = app.get(format!("{link}0")).await;
    contract(&tampered, "get", redeem_path, 403);
    laravel::db::query!(
        "DELETE FROM workspace_members WHERE workspace_id = {workspace} AND user_id = {viewer}"
    )
    .statement()
    .await
    .unwrap();
    let revoked = acting(app.get(&link)).await;
    contract(&revoked, "get", redeem_path, 404);

    let foreign = acting(app.get(format!("/api/v1/workspaces/{foreign}/files/{file_id}"))).await;
    contract(&foreign, "get", FILE, 404);
    let independent = acting(app.post(&files))
        .header("Idempotency-Key", "independent")
        .form([("folder_id", parent)])
        .attach(
            "file",
            Attachment::from_data(b"Keep me".to_vec(), "independent.txt"),
        )
        .await;
    let independent = contract(&independent, "post", &format!("{PREFIX}/files"), 201);
    let independent_url = format!("{files}/{}", id(&independent));
    let parent_url = format!("{files}/{parent}");
    for url in [&independent_url, &parent_url] {
        let deleted = acting(app.delete(url)).await;
        contract(&deleted, "delete", FILE, 204);
    }
    let trash = acting(app.get(format!("{files}/trash?limit=1"))).await;
    assert_eq!(
        contract(&trash, "get", &format!("{PREFIX}/files/trash"), 200)["meta"]["has_more"],
        true
    );
    let revoked = app.get(&link).await;
    contract(&revoked, "get", redeem_path, 404);
    let blocked = acting(app.post(format!("{independent_url}/restore"))).await;
    contract(&blocked, "post", &format!("{FILE}/restore"), 409);
    let restored = acting(app.post(format!("{parent_url}/restore"))).await;
    contract(&restored, "post", &format!("{FILE}/restore"), 204);
    acting(app.delete(&parent_url)).await.assert_status(204);
    let purged = acting(app.delete(format!("{parent_url}/purge")))
        .header("Idempotency-Key", "purge-parent")
        .await;
    contract(&purged, "delete", &format!("{FILE}/purge"), 204);
    let restored = acting(app.post(format!("{independent_url}/restore"))).await;
    contract(&restored, "post", &format!("{FILE}/restore"), 204);
    let shown = acting(app.get(&independent_url)).await;
    assert_eq!(contract(&shown, "get", FILE, 200)["folder_id"], Value::Null);

    // EventLog records the outcome with a scoped file subject, without bytes.
    let event = laravel::db::query!(
        "SELECT id FROM workspace_events WHERE workspace_id = {workspace}
          AND type = 'file.purge' AND subject = {parent}"
    )
    .select_one()
    .await
    .unwrap();
    assert!(event.is_some());
}

#[laravel::test]
async fn disk_configuration_remains_private_and_a_team_cannot_purge_without_approval(
    app: Application,
) {
    let workspace = tenant().await;
    let base = format!("/api/v1/workspaces/{workspace}");
    let route = format!("{base}/storage-disks");
    let collection = format!("{PREFIX}/storage-disks");
    let resource = format!("{collection}/{{disk}}");
    let mut identifiers = Vec::new();
    for name in ["Main", "Other"] {
        let result = acting(app.post(&route)).header("Idempotency-Key", name)
            .json(json!({"name": name, "driver": "local", "config": {"password": "write-only-value"}})).await;
        let body = contract(&result, "post", &collection, 201);
        assert!(body.get("config").is_none());
        assert_eq!(body["is_default"], name == "Main");
        identifiers.push(id(&body).to_owned());
    }
    let listed = acting(app.get(format!("{route}?limit=1"))).await;
    assert_eq!(
        contract(&listed, "get", &collection, 200)["meta"]["has_more"],
        true
    );
    let first = format!("{route}/{}", identifiers[0]);
    let second = format!("{route}/{}", identifiers[1]);
    let shown = acting(app.get(&first)).await;
    contract(&shown, "get", &resource, 200);
    let tested = acting(app.post(format!("{first}/test-connection"))).await;
    contract(&tested, "post", &format!("{resource}/test-connection"), 204);
    let changed = acting(app.post(format!("{second}/make-default"))).await;
    contract(&changed, "post", &format!("{resource}/make-default"), 204);
    let invalid = acting(app.patch(&second))
        .json(json!({"enabled": false}))
        .await;
    contract(&invalid, "patch", &resource, 409);
    let disabled = acting(app.patch(&first))
        .json(json!({"enabled": false}))
        .await;
    assert_eq!(
        contract(&disabled, "patch", &resource, 200)["enabled"],
        false
    );
    let removed = acting(app.delete(&first)).await;
    contract(&removed, "delete", &resource, 204);

    identity::actor_in_workspace(MEMBER, workspace, "member")
        .await
        .unwrap();
    let denied = as_actor(app.post(&route), MEMBER)
        .header("Idempotency-Key", "denied")
        .json(json!({"name": "Denied", "driver": "local"}))
        .await;
    contract(&denied, "post", &collection, 403);
    let created = as_actor(app.post(format!("{base}/folders")), MEMBER)
        .header("Idempotency-Key", "trash")
        .json(json!({"name": "Trash me"}))
        .await;
    let created = contract(&created, "post", &format!("{PREFIX}/folders"), 201);
    let file = format!("{base}/files/{}", id(&created));
    as_actor(app.delete(&file), MEMBER).await.assert_status(204);
    let request = as_actor(app.delete(format!("{file}/purge")), MEMBER)
        .header("Idempotency-Key", "propose-file-purge")
        .await;
    let pending = contract(&request, "delete", &format!("{FILE}/purge"), 202);
    assert_eq!(pending["approval"]["purge"]["area"], "files");
    let reviewed = acting(app.post(pending["decision_url"].as_str().unwrap()))
        .json(json!({"decision":"approved"}))
        .await;
    let reviewed = contract(
        &reviewed,
        "post",
        "/workspaces/{workspace}/approvals/{approval}/decide",
        200,
    );
    assert!(reviewed["purge"]["completed_at"].is_string());
    acting(app.get(&file)).await.assert_status(404);
}

#[laravel::test]
async fn replacement_preserves_old_bytes_and_checks_quota_and_signed_version(app: Application) {
    use app::{
        config::files::FileSettings, domains::files, models::workspace_scope::WorkspaceScope,
    };

    let _local = app
        .resolve::<laravel::storage::StorageManager>()
        .await
        .fake("local")
        .unwrap();
    let workspace = tenant().await;
    let scope = WorkspaceScope::new(workspace);
    let base = format!("/api/v1/workspaces/{workspace}/files");
    let uploaded = acting(app.post(&base))
        .header("Idempotency-Key", "revision")
        .attach(
            "file",
            Attachment::from_data(b"first".to_vec(), "revision.txt"),
        )
        .await;
    let uploaded = contract(&uploaded, "post", &format!("{PREFIX}/files"), 201);
    // The multipart client's type is advisory. Files still detect ordinary
    // text so the SPA can fetch and display a preview.
    assert_eq!(uploaded["mime_type"], "text/plain");
    let id = id(&uploaded);

    let signed = acting(app.post(format!("{base}/{id}/download-url"))).await;
    let signed = contract(&signed, "post", &format!("{FILE}/download-url"), 200);
    let url = href(signed["url"].as_str().unwrap());

    // Replacement retains the first version's object. The quota counts it
    // alongside the new live object but excludes any duplicate current pointer.
    let settings = FileSettings {
        max_upload_bytes: 10,
        workspace_quota_bytes: 11,
        s3_endpoints: Vec::new(),
    };
    let hash = files::content_hash(b"first");
    files::replace_contents(&scope, &settings, id, OWNER, &hash, b"second")
        .await
        .unwrap();
    let versions = files::versions(&scope, id).await.unwrap();
    assert_eq!(versions.len(), 2);
    assert_eq!(
        files::version_contents(&scope, &settings, id, 1)
            .await
            .unwrap(),
        b"first"
    );
    assert_eq!(
        files::version_contents(&scope, &settings, id, 2)
            .await
            .unwrap(),
        b"second"
    );
    let stale = app.get(&url).await;
    contract(
        &stale,
        "get",
        "/file-downloads/{tenant}/{file}/{version}",
        404,
    );
    assert!(
        files::replace_contents(&scope, &settings, id, OWNER, &hash, b"third")
            .await
            .is_err()
    );
    assert!(
        files::replace_contents(
            &scope,
            &settings,
            id,
            OWNER,
            &files::content_hash(b"second"),
            b"third"
        )
        .await
        .is_err()
    );
}

#[laravel::test]
async fn failed_files_purge_is_retryable_and_cannot_restore_a_claimed_batch(app: Application) {
    use app::{domains::files, models::workspace_scope::WorkspaceScope};

    let local = app
        .resolve::<laravel::storage::StorageManager>()
        .await
        .fake("local")
        .unwrap();
    let workspace = tenant().await;
    let scope = WorkspaceScope::new(workspace);
    let base = format!("/api/v1/workspaces/{workspace}/files");
    let uploaded = acting(app.post(&base))
        .header("Idempotency-Key", "purge")
        .attach(
            "file",
            Attachment::from_data(b"Retry".to_vec(), "retry.txt"),
        )
        .await;
    let uploaded = contract(&uploaded, "post", &format!("{PREFIX}/files"), 201);
    let id = id(&uploaded);
    let key = files::item(&scope, id, Some(false))
        .await
        .unwrap()
        .storage_path
        .unwrap();
    let disk = laravel::storage::disk("local").unwrap();
    // Model a storage refusal by replacing the object with a directory. The
    // object delete must fail without allowing a partially purged batch to restore.
    disk.delete(&key).await.unwrap();
    disk.make_directory(&key).await.unwrap();
    let file = format!("{base}/{id}");
    acting(app.delete(&file)).await.assert_status(204);
    let failed = acting(app.delete(format!("{file}/purge")))
        .header("Idempotency-Key", "retry-file-purge")
        .await;
    contract(&failed, "delete", &format!("{FILE}/purge"), 500);
    let trash = acting(app.get(format!("{base}/trash"))).await;
    assert_eq!(
        contract(&trash, "get", &format!("{PREFIX}/files/trash"), 200)["data"][0]["purge_in_progress"],
        true
    );
    let restore = acting(app.post(format!("{file}/restore"))).await;
    contract(&restore, "post", &format!("{FILE}/restore"), 409);

    disk.delete_directory(&key).await.unwrap();
    disk.put(&key, "Retry").await.unwrap();
    let purged = acting(app.delete(format!("{file}/purge")))
        .header("Idempotency-Key", "retry-file-purge")
        .await;
    contract(&purged, "delete", &format!("{FILE}/purge"), 204);
    assert!(!disk.exists(&key).await.unwrap());
    drop(local);
}

#[laravel::test]
async fn placement_only_files_are_concealed_from_the_general_files_surface(app: Application) {
    let workspace = tenant().await;
    let base = format!("/api/v1/workspaces/{workspace}/files");
    let owner = OWNER;
    for (chat, docs) in [(true, false), (false, true)] {
        let id = Uuid::new_v4().to_string();
        laravel::db::query!(
            "INSERT INTO public.workspace_files
                (id, workspace_id, name, owner_id, chat_attachment_only, document_attachment_only)
             VALUES ({id}, {workspace}, 'Private attachment', {owner}, {chat}, {docs})"
        )
        .insert()
        .await
        .unwrap();

        let shown = acting(app.get(format!("{base}/{id}"))).await;
        contract(&shown, "get", FILE, 404);
        let downloaded = acting(app.get(format!("{base}/{id}/download"))).await;
        contract(&downloaded, "get", &format!("{FILE}/download"), 404);
        let capability = acting(app.post(format!("{base}/{id}/download-url"))).await;
        contract(&capability, "post", &format!("{FILE}/download-url"), 404);
    }
    let listed = acting(app.get(format!("{base}?scope=workspace"))).await;
    assert_eq!(
        contract(&listed, "get", &format!("{PREFIX}/files"), 200)["data"],
        json!([])
    );
}

#[laravel::test]
async fn legacy_static_attachments_are_private_while_public_avatars_still_resolve(
    app: Application,
) {
    let _legacy = app
        .resolve::<laravel::storage::StorageManager>()
        .await
        .fake("public")
        .unwrap();
    let disk = laravel::storage::disk("public").unwrap();
    let attachment = format!("{}/message-attachments/legacy.txt", Uuid::new_v4());
    disk.put(&attachment, "Private").await.unwrap();
    disk.put("avatars/legacy-avatar.svg", "<svg/>")
        .await
        .unwrap();
    app.get(format!("/storage/{attachment}"))
        .await
        .assert_status(404);
    let avatar = app.get("/storage/avatars/legacy-avatar.svg").await;
    avatar.assert_status(200);
    assert_eq!(avatar.text(), "<svg/>");
}

/// An approved destructive storage claim survives an interrupted delete. Only
/// an eligible answer against the same card may continue it.
#[laravel::test]
async fn approved_file_purge_retries_the_original_storage_claim(app: Application) {
    use app::{domains::files, models::workspace_scope::WorkspaceScope};

    let local = app
        .resolve::<laravel::storage::StorageManager>()
        .await
        .fake("local")
        .unwrap();
    let workspace = tenant().await;
    let reviewer = "file-purge-reviewer";
    identity::actor_in_workspace(reviewer, workspace, "approver")
        .await
        .unwrap();
    let scope = WorkspaceScope::new(workspace);
    let base = format!("/api/v1/workspaces/{workspace}/files");
    let uploaded = acting(app.post(&base))
        .header("Idempotency-Key", "upload-review")
        .attach(
            "file",
            Attachment::from_data(b"Retry".to_vec(), "retry-approved.txt"),
        )
        .await;
    let uploaded = contract(&uploaded, "post", &format!("{PREFIX}/files"), 201);
    let item = id(&uploaded);
    let key = files::item(&scope, item, Some(false))
        .await
        .unwrap()
        .storage_path
        .unwrap();
    let file = format!("{base}/{item}");
    let disk = laravel::storage::disk("local").unwrap();
    disk.delete(&key).await.unwrap();
    disk.make_directory(&key).await.unwrap();
    acting(app.delete(&file)).await.assert_status(204);

    let proposed = acting(app.delete(format!("{file}/purge")))
        .header("Idempotency-Key", "propose-interrupted-purge")
        .await;
    let proposed = contract(&proposed, "delete", &format!("{FILE}/purge"), 202);
    let path = "/workspaces/{workspace}/approvals/{approval}/decide";
    let respond = || {
        as_actor(
            app.post(proposed["decision_url"].as_str().unwrap()),
            reviewer,
        )
        .json(json!({"decision":"approved"}))
    };
    contract(&respond().await, "post", path, 500);
    let card = as_actor(
        app.get(proposed["approval_url"].as_str().unwrap()),
        reviewer,
    )
    .await;
    assert_eq!(card.json()["purge"]["can_retry"], true);
    acting(app.post(format!("{file}/restore")))
        .await
        .assert_status(409);

    disk.delete_directory(&key).await.unwrap();
    disk.put(&key, "Retry").await.unwrap();
    let completed = contract(&respond().await, "post", path, 200);
    assert!(completed["purge"]["completed_at"].is_string());
    assert_eq!(completed["purge"]["can_retry"], false);
    assert!(!disk.exists(&key).await.unwrap());
    contract(&respond().await, "post", path, 409);
    drop(local);
}
