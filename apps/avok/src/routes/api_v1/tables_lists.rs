//! Workspace tables and lists routes from the v1 contract.

use laravel::{http::{Method, middleware::LimitUploads}, routing::Router};
use crate::http::handlers::api_v1::{
    client_config::MAX_FILE_SIZE_BYTES,
    tables_lists::{lists, tables, transfer},
};

/// Register the area under the workspace authorization boundary.
pub(super) fn register(router: &mut Router) {
    router.prefix("/workspaces/{workspace}").group(|router| {
        router.prefix("/tables").group(|router| {
            router.get("/", tables::index);
            router.post("/", tables::store);
            router.get("/stats", tables::stats);
            router.get("/trash", tables::trash_index);
            router.prefix("/{table}").group(|router| {
                router.get("/", tables::show);
                router.patch("/", tables::patch);
                router.on(&[Method::DELETE], "/", tables::trash_definition);
                router.post("/restore", tables::restore);
                router.on(&[Method::DELETE], "/purge", tables::purge);
                router.post("/duplicate", tables::duplicate);
                router.post("/import", transfer::import)
                    .middleware(LimitUploads::bytes(MAX_FILE_SIZE_BYTES as usize + 64 * 1024));
                router.get("/export", transfer::download);
                router.post("/export/download-url", transfer::issue_url);
                router.get("/export/signed", transfer::redeem);
                router.get("/columns", tables::columns_index);
                router.post("/columns", tables::column_store);
                router.put("/columns/order", tables::column_order);
                router.get("/columns/{column}", tables::column_show);
                router.patch("/columns/{column}", tables::column_patch);
                router.on(&[Method::DELETE], "/columns/{column}", tables::column_destroy);
                router.get("/rows", tables::rows_index);
                router.post("/rows", tables::row_store);
                router.get("/rows/count", tables::rows_count);
                router.post("/rows/bulk-create", tables::bulk_create);
                router.post("/rows/bulk-trash", tables::bulk_trash);
                router.get("/rows/{row}", tables::row_show);
                router.patch("/rows/{row}", tables::row_patch);
                router.on(&[Method::DELETE], "/rows/{row}", tables::row_destroy);
                router.post("/rows/{row}/restore", tables::row_restore);
                router.get("/views", tables::views_index);
                router.post("/views", tables::view_store);
                router.get("/views/{view}", tables::view_show);
                router.patch("/views/{view}", tables::view_patch);
                router.on(&[Method::DELETE], "/views/{view}", tables::view_destroy);
            });
        });
        router.get("/list-assignees", lists::assignees);
        router.get("/list-channels", lists::channels);
        router.get("/list-items", lists::items_index);
        router.post("/list-items", lists::item_store);
        router.put("/list-items/order", lists::items_order);
        router.get("/list-items/{item}", lists::item_show);
        router.patch("/list-items/{item}", lists::item_patch);
        router.on(&[Method::DELETE], "/list-items/{item}", lists::item_destroy);
        router.post("/list-items/{item}/restore", lists::item_restore);
        router.get("/list-items/{item}/comments", lists::comments_index);
        router.post("/list-items/{item}/comments", lists::comment_store);
        router.get("/list-items/{item}/comments/{comment}", lists::comment_show);
        router.on(&[Method::DELETE], "/list-items/{item}/comments/{comment}", lists::comment_destroy);
        router.get("/list-statuses", lists::statuses_index);
        router.post("/list-statuses", lists::status_store);
        router.put("/list-statuses/order", lists::statuses_order);
        router.get("/list-statuses/{status}", lists::status_show);
        router.patch("/list-statuses/{status}", lists::status_patch);
        router.on(&[Method::DELETE], "/list-statuses/{status}", lists::status_destroy);
        router.get("/list-templates", lists::templates_index);
        router.post("/list-templates", lists::template_store);
        router.get("/list-templates/{template}", lists::template_show);
        router.patch("/list-templates/{template}", lists::template_patch);
        router.on(&[Method::DELETE], "/list-templates/{template}", lists::template_destroy);
        router.post("/list-templates/{template}/items", lists::template_item);
    });
}
