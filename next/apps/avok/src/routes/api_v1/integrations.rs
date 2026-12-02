//! Workspace integrations operations from the bundled API contract.

use laravel::{http::Method, routing::Router};

use crate::http::handlers::api_v1::integrations::{
    codex, gateway, mcp, memory, providers, telegram,
};

/// Register integration routes beneath the authorized workspace prefix.
pub(super) fn register(router: &mut Router) {
    router
        .prefix("/workspaces/{workspace}/telegram")
        .group(|router| {
            router.get("/diagnostics", telegram::diagnostics);
            router.post("/check-health", telegram::health);
            router.get("/receipts", telegram::receipts);
            router.get("/deliveries", telegram::deliveries);
        });
    router.prefix("/workspaces/{workspace}").group(|router| {
        router.get("/memory/settings", memory::show);
        router.patch("/memory/settings", memory::patch);
        router.get("/memory/summary-model-providers", memory::summaries);
        router.get("/embedding-models", memory::embeddings);
        router.get("/reranking-models", memory::rerank);
        router.get("/ollama/status", memory::status);
        router.post("/ollama/pull-model", memory::pull);
    });
    router
        .prefix("/workspaces/{workspace}/ai-gateway")
        .group(|router| {
            router.get("/settings", gateway::settings);
            router.on(&[Method::PUT], "/settings", gateway::replace);
            router.get("/keys", gateway::index);
            router.post("/keys", gateway::issue);
            router.on(&[Method::DELETE], "/keys/{key}", gateway::revoke);
        });
    router
        .prefix("/workspaces/{workspace}/mcp-servers")
        .group(|router| {
            router.get("/", mcp::index);
            router.post("/", mcp::register_server);
            router.post("/check-connection", mcp::check_draft);
            router.get("/{server}", mcp::show);
            router.patch("/{server}", mcp::patch);
            router.on(&[Method::DELETE], "/{server}", mcp::remove);
            router.post("/{server}/check-connection", mcp::check);
            router.post("/{server}/discover-tools", mcp::discover);
        });
    router
        .prefix("/workspaces/{workspace}/installation/codex")
        .group(|router| {
            router.get("/connection", codex::show);
            router.on(&[Method::DELETE], "/connection", codex::disconnect);
            router.post("/check-connection", codex::check);
            router.post("/device-attempts", codex::start);
            router.post("/device-attempts/{attempt}/poll", codex::poll);
        });
    router.post(
        "/workspaces/{workspace}/ai-providers/{provider}/refresh-models",
        providers::discover,
    );
    for path in [
        "/workspaces/{workspace}/ai-providers",
        "/workspaces/{workspace}/web-providers",
        "/workspaces/{workspace}/chat-providers",
    ] {
        router.prefix(path).group(|router| {
            router.get("/", providers::index);
            router.get("/{provider}", providers::show);
            router.patch("/{provider}", providers::patch);
            router.post("/{provider}/check-connection", providers::check);
            router.get("/{provider}/accounts", providers::accounts);
            router.post("/{provider}/accounts", providers::create_account);
            router.on(
                &[Method::DELETE],
                "/{provider}/accounts/{alias}",
                providers::remove_account,
            );
            router.on(
                &[Method::PUT],
                "/{provider}/accounts/{alias}/default",
                providers::set_default,
            );
        });
    }
}
