//! OpenAI-compatible gateway routes sit beside the versioned workspace API.

use laravel::routing::Router;

use crate::http::{handlers::gateway, middleware::gateway::Authenticate};

/// Mount bearer-only routes with shared trusted-proxy and rate-limit policy.
pub(crate) fn register(router: &mut Router, auth: Authenticate) {
    router
        .prefix("/api/ai-gateway/v1")
        .middleware(auth)
        .group(|router| {
            router.get("/models", gateway::models);
            router.post("/chat/completions", gateway::chat);
            router.post("/embeddings", gateway::embeddings);
        });
}
