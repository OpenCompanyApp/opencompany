//! Files and Calendar OpenAPI route group. Tenant authorization lives on handlers.

use laravel::{http::{Method, middleware::LimitUploads}, routing::Router};
use crate::http::handlers::api_v1::files_calendar::{calendar, files};

/// Register the workspace endpoints beneath the common session/XSRF layer.
pub(super) fn register(router: &mut Router) {
    router.get("/file-downloads/{tenant}/{file}/{version}", files::redeem_download);
    router.prefix("/workspaces/{workspace}").group(|router| {
        router.get("/files", files::list_files);
        router.post("/files", files::upload_file).middleware(
            LimitUploads::bytes(crate::config::files::MAX_UPLOAD_BYTES + 128 * 1024));
        router.post("/folders", files::create_folder);
        router.get("/files/trash", files::list_trash);
        router.get("/files/{file}", files::get_file);
        router.on(&[Method::PATCH], "/files/{file}", files::update_file);
        router.on(&[Method::DELETE], "/files/{file}", files::trash_file);
        router.post("/files/{file}/restore", files::restore_file);
        router.on(&[Method::DELETE], "/files/{file}/purge", files::purge_file);
        router.post("/files/{file}/copy", files::copy_file);
        router.get("/files/{file}/download", files::download_file);
        router.post("/files/{file}/download-url", files::download_url);
        router.get("/storage-disks", files::list_disks);
        router.post("/storage-disks", files::create_disk);
        router.get("/storage-disks/{disk}", files::get_disk);
        router.on(&[Method::PATCH], "/storage-disks/{disk}", files::update_disk);
        router.on(&[Method::DELETE], "/storage-disks/{disk}", files::delete_disk);
        router.post("/storage-disks/{disk}/make-default", files::make_default);
        router.post("/storage-disks/{disk}/test-connection", files::test_disk);
    });
    router.prefix("/workspaces/{workspace}/calendar").group(|router| {
        router.get("/events", calendar::list_events);
        router.post("/events", calendar::create_event);
        router.get("/events/{event}", calendar::get_event);
        router.on(&[Method::PATCH], "/events/{event}", calendar::update_event);
        router.on(&[Method::DELETE], "/events/{event}", calendar::delete_event);
        router.get("/events/{event}/attendees", calendar::list_attendees);
        router.post("/events/{event}/attendees", calendar::add_attendee);
        router.get("/events/{event}/attendees/{attendee}", calendar::get_attendee);
        router.on(&[Method::PATCH], "/events/{event}/attendees/{attendee}", calendar::update_attendee);
        router.on(&[Method::DELETE], "/events/{event}/attendees/{attendee}", calendar::delete_attendee);
        router.get("/feeds", calendar::list_feeds);
        router.post("/feeds", calendar::create_feed);
        router.get("/feeds/{feed}", calendar::get_feed);
        router.on(&[Method::PATCH], "/feeds/{feed}", calendar::update_feed);
        router.on(&[Method::DELETE], "/feeds/{feed}", calendar::delete_feed);
        router.get("/export", calendar::export);
        router.post("/import-file", calendar::import_file).middleware(
            LimitUploads::bytes(crate::domains::calendar::MAX_ICS_BYTES + 128 * 1024));
        router.post("/import-url", calendar::import_url);
    });
}
