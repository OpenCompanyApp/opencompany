# OpenCompany AI transport

`opencompany-ai` sends one model turn through an injected `reqwest::Client`. The app
resolves workspace credentials and endpoints, executes approved tools, owns OAuth
refresh, and decides when to retry or persist results. Pass the app's governed
egress client to `ChatClient::new`, with redirects disabled or restricted to the
same origin on credential-bearing requests.

## Runtime worker integration

1. Call `Catalog::bundled()` at startup. Use `catalog.resolve(provider, model)`
   to canonicalize a stored provider alias and apply any alias-specific model
   upgrade. A custom model on a known provider inherits the provider defaults.
2. Build `Provider::new(info.clone(), credentials, configured_url)`. OAuth
   callers supply `Credentials::Codex { bearer, account_id }`. Use
   `with_timeouts` to apply app configuration. Defaults are 300 seconds for
   chat and 30 seconds for embeddings and reranking.
3. Build a `ChatRequest` with the full ordered history and tool definitions. Set
   model-specific options as needed. Call `generate` or `stream` based on the
   resolved model's streaming capability. The explicit `stream` method is
   also available for endpoint checks. The ChatGPT backend uses SSE on both
   methods because it requires `stream: true` and `store: false`.
4. While displaying deltas, feed every successful event to `ResponseCollector`.
   Persist an assistant turn and consider its tool calls for execution only
   after `Stop`. A terminal reason of `ToolCalls` signals a follow-up turn.
   Run the app's guards and validate arguments against the tool schema before
   executing any call. Treat a stream error as a failed turn.
5. For a tool follow-up, append `Message::Assistant { content: reply.content }`
   in its original block order, then `Message::Tool { results }`. Include the
   call IDs and names. The content includes signed Anthropic thinking, Gemini
   thought signatures, encrypted Responses items, and compatible-chat
   reasoning metadata. Store those fields alongside the assistant turn so
   the next request can replay them. Locally generated tool IDs for Gemini
   and Ollama correlate results within that assistant turn.
6. Read `reply.usage` and `reply.metadata` for the ledger. Input totals include
   cache reads and writes. Output includes billable reasoning, which is also
   reported separately when the provider supplies it. Use
   `model_info.pricing.as_ref().and_then(|price| price.estimate(reply.usage))`
   for the catalog estimate. Provider HTTP request IDs, response IDs, and actual cost are exposed separately.
   OpenRouter uses the response ID for billing reconciliation.

```rust
use futures_util::StreamExt;
use opencompany_ai::{AiError, ChatClient, ChatRequest, ChatResponse, ResponseCollector};

async fn collect_turn(
    client: &ChatClient,
    request: &ChatRequest,
) -> Result<ChatResponse, AiError> {
    let mut stream = client.stream(request).await?;
    let mut reply = ResponseCollector::default();
    while let Some(event) = stream.next().await {
        // Check the app's run guard and publish display deltas here.
        reply.push(&event?);
    }
    reply.complete().ok_or(AiError::Interrupted)
}
```

Anthropic cache breakpoints come from catalog capability and cache options.
The default marks the last system block and the last tool definition.
`CachePolicy.system_prefix` can limit the stable system blocks, and
`conversation_prefix` can mark the last cacheable content block in the stable
conversation prefix. The conversation count excludes system messages. These
are prefix lengths, with zero disabling the corresponding breakpoint.

Call `embed` for batch OpenAI-compatible, Gemini or Ollama embeddings. Its
vectors retain input order. Supply dimensions only if the selected endpoint
supports custom dimensionality. Call `rerank` with a Cohere provider to obtain
scores and indexes into the input documents.

## Updating the catalog and testing

Regenerate the embedded catalog from the repository root with
`php next/crates/ai/tools/export-catalog.php`. The script merges the PHP generated
and override catalogs and adds wire compatibility flags. The Rust build and the
runtime read only the checked-in JSON. Chat Completions uses local wire shapes
to preserve compatible-provider fields outside the standard OpenAI schema.

From `next/`:

```sh
cargo test -p opencompany-ai --locked
cargo test -p opencompany-ai --locked --features serde_json/arbitrary_precision
cargo test -p opencompany-ai --locked --test live_glm -- --ignored --test-threads=1
```

The last command requires `GLM_API_KEY` and accepts `GLM_URL` when it matches the
catalog coding endpoint. The tests exercise nonstream chat, streamed reasoning,
and a tool call followed by its result. The coding endpoint is used for chat.
Z.ai exposes embeddings on its separately billed general API.
