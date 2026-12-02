//! Mount the operations routes for the Telegram bot connected to a workspace.

use crate::http::handlers::api_v1::telegram_ops as telegram;
use laravel::routing::Router;

pub(super) fn register(router: &mut Router) {
    router
        .prefix("/workspaces/{workspace}/telegram")
        .group(|router| {
            router.get("/diagnostics", telegram::diagnostics);
            router.post("/check-health", telegram::health);
            router.post("/sync-profile", telegram::configure);
            router.put("/webhook", telegram::configure);
            router.post("/webhook/rotate-secret", telegram::rotate_secret);
            router.get("/receipts", telegram::receipts);
            router.get("/deliveries", telegram::deliveries);
            router.post("/receipts/{receipt}/replay", telegram::recover);
            router.post("/deliveries/{delivery}/retry", telegram::recover);
            router.post("/repair", telegram::repair);
            router.post("/test-deliveries", telegram::test_delivery);
        });
}
