//! REST routes for the OpenAPI chat area.

use laravel::{
    http::{Method, middleware::LimitUploads},
    routing::Router,
};

use crate::http::handlers::api_v1::chat;

/// Mount endpoints under the API session and XSRF middleware. Handlers
/// extract workspace authority before they access data.
pub(super) fn register(router: &mut Router) {
    router.prefix("/workspaces/{workspace}").group(|router| {
        router.get("/chat-participants", chat::list_people);
        router.get("/chat-status", chat::status);
        router.get("/channels", chat::list_channels);
        router.post("/channels", chat::create_channel);
        router.put("/direct-messages/{participant}", chat::open_direct);
        router.prefix("/channels/{channel}").group(|router| {
            router.get("/", chat::get_channel);
            router.put("/members/{participant}", chat::add_member);
            router.on(
                &[Method::DELETE],
                "/members/{participant}",
                chat::remove_member,
            );
            router.put("/read", chat::mark_read);
            router.put("/typing", chat::typing);
            router.post("/compact", chat::compact);
            router.get("/response-tasks", chat::response_tasks);
            router.post("/response-tasks/{task}/cancel", chat::cancel_response_task);
            router.get("/approval-cards", chat::approval_cards);
            router.get("/messages", chat::list_messages);
            router.post("/messages", chat::post_message);
            router.get("/messages/{message}", chat::get_message);
            router.on(
                &[Method::DELETE],
                "/messages/{message}",
                chat::delete_message,
            );
            router.post("/messages/{message}/reactions", chat::add_reaction);
            router.on(
                &[Method::DELETE],
                "/messages/{message}/reactions/{reaction}",
                chat::remove_reaction,
            );
            router.put("/messages/{message}/pin", chat::pin_message);
            router.on(
                &[Method::DELETE],
                "/messages/{message}/pin",
                chat::unpin_message,
            );
            router
                .post("/attachments", chat::upload_attachment)
                .middleware(LimitUploads::bytes(
                    crate::domains::chat::CHAT_UPLOAD_LIMIT as usize + 128 * 1024,
                ));
            router.get("/attachments/{attachment}", chat::download_attachment);
            router.post(
                "/attachments/{attachment}/download-url",
                chat::attachment_link,
            );
        });
    });
}
