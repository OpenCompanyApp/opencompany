//! Document routes from the API contract.

use crate::http::handlers::api_v1::docs;
use docs::attachments;
use laravel::{
    http::{Method, middleware::LimitUploads},
    routing::Router,
};

/// Mount the workspace document tree and its subresources.
pub(super) fn register(router: &mut Router) {
    router
        .prefix("/workspaces/{workspace}/documents")
        .group(|router| {
            router.get("/", docs::index);
            router.post("/", docs::store);
            router.get("/search", docs::search);
            router.prefix("/{document}").group(|router| {
                router.get("/", docs::show);
                router.patch("/", docs::patch);
                router.on(&[Method::DELETE], "/", docs::trash);
                router.post("/restore", docs::restore);
                router.get("/comments", docs::comments);
                router.post("/comments", docs::create_comment);
                router.get("/comments/{comment}", docs::comment);
                router.patch("/comments/{comment}", docs::update_comment);
                router.on(
                    &[Method::DELETE],
                    "/comments/{comment}",
                    docs::delete_comment,
                );
                router.get("/versions", docs::versions);
                router.get("/versions/{version}", docs::version);
                router.post("/versions/{version}/restore", docs::restore_version);
                router.get("/attachments", attachments::index);
                router
                    .post("/attachments", attachments::upload)
                    .middleware(LimitUploads::bytes(
                        attachments::MAX_FILE_SIZE_BYTES as usize + 128 * 1024,
                    ));
                router.get("/attachments/{attachment}", attachments::show);
                router.on(
                    &[Method::DELETE],
                    "/attachments/{attachment}",
                    attachments::remove,
                );
                router.get("/attachments/{attachment}/download", attachments::download);
                router.post("/attachments/{attachment}/download-url", attachments::grant);
            });
        });
    router.get(
        "/document-attachment-downloads/{workspace}/{document}/{attachment}",
        attachments::redeem,
    );
}
