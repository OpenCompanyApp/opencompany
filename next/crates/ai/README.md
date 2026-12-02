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
   for the catalog estimate. It reproduces the PHP `CostCalculator` bit for bit,
   including the rounding of exact ties, so ledger rows stay comparable across
   the rewrite. Provider HTTP request IDs, response IDs, and actual cost are exposed separately.
   OpenRouter uses the response ID for billing reconciliation. The transport
   falls back to the `X-Generation-Id` header when stream records omit the ID.
   xAI's exact charge (`cost_in_usd_ticks`) and OpenRouter's `usage.cost`
   become `actual_cost_usd`.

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

## Workspace model selection and budgets

Use `Catalog::resolve_cheap(provider, workspace_model)` when the caller
requests the `cheap` alias. Pass the configured model for the canonical
provider, if present. Otherwise the catalog uses its cheaper model or
the provider default. The exporter derives the cheaper model by comparing
catalog input and output token prices with equal weight. The workspace may
select an unlisted model by ID and it inherits provider defaults.

Attach an `Arc<dyn BudgetHook>` with `ChatClient::with_budget_hook` to apply
the workspace and run policy to chat, embeddings, and reranking. Each
outgoing operation asks for a reservation. The hook can refuse and the
client returns `AiError::BudgetDenied` before transmission. The estimate
uses roughly four bytes per input token and the requested or catalog
output allowance. It may be absent, for example when pricing is unknown,
the request contains media, or the provider bills per search.

An accepted reservation settles once on completion, failure or cancellation.
It receives the provider's reported usage and cost when available, or a
catalog cost based on the usage. An incomplete stream can have partial usage
or unknown cost. The callback should preserve enough state for the caller's
billing reconciliation. Budget storage, limits and concurrent reservation
remain caller-owned.

## Stop reasons and failures

Every wire's terminal reason maps onto `StopReason`. Token limits and an output
cut by the model's context window map to `MaxTokens`. Content filters, refusals
and sensitive-content stops map to `ContentFilter`. Anthropic's `pause_turn`
maps to `Pause`. The app can read unfamiliar reasons verbatim in `Unknown`.
The transport returns a protocol error if a tool-call stop has no corresponding call.

The app can use the redacted `AiError` variants to classify retries.

| Variant | Meaning | Retry |
|---|---|---|
| `BudgetDenied` | The caller's budget hook declined a reservation. | no |
| `RateLimited` | HTTP 429 or a rate-limit kind. `retry_after` comes from `Retry-After` (seconds or HTTP-date), OpenRouter's `retry-after-ms`, Anthropic's `anthropic-ratelimit-unified-retry-after`, or the provider body. | yes |
| `Overloaded` | Any 5xx, or an overloaded/unavailable/server kind, including mid-stream. Honors the same retry headers. | yes |
| `Auth` | 401/403, or an authentication kind or message (Gemini reports a bad key as 400). | no |
| `InsufficientCredits` | HTTP 402 or a provider quota, balance or spend-limit error. This covers OpenAI's `insufficient_quota` and `*_spend_limit_exceeded`, Anthropic's `enforced_spend_limit_reached` and `billing_error`, OpenRouter's `payment_required`, Z.ai code 1113, DeepSeek and Kimi balance errors. Retries require an account change. | no |
| `ContentFilter` | The provider declined the request under its content policy (OpenRouter `content_policy_violation` / `refusal`). The credential is fine. | no |
| `ContextLength` | Context overflow reported by the `context_length_exceeded` and `context_window` kinds or the documented messages of OpenAI, Anthropic ("prompt is too long"), Gemini, DeepSeek and Ollama, or Z.ai's "Prompt too long". | no |
| `InvalidRequest` | Malformed requests, unknown models and resources (400, 404, 413, 422 and their kinds). | no |
| `Network`, `Timeout`, `Interrupted` | Connection failure, a timeout (HTTP 408, `timeout_error`), or a stream that ended before its terminal frame. Z.ai's `network_error` finish reason is a network failure. | yes |

Kinds are read from the `code`, `type`, `status`, `error_type`, `metadata.error_type`
and `details.error_code` fields of an error envelope, in lower case. Billing and
content-policy kinds are checked before the statuses they share (429 with rate
limits, 403 with authentication), and context overflow before the generic
invalid-request bucket. An error inside a successful HTTP stream, or next to
partial content (OpenRouter's `finish_reason: "error"`), fails the turn.
The caller discards text streamed before the error.

## Provider extensions

- **Chat Completions.** `reasoning_content` (DeepSeek, Kimi, GLM, xAI) and
  `reasoning` (Groq, OpenRouter) are displayable reasoning. OpenRouter's
  `reasoning_details` are merged per block and replayed verbatim. Providers
  flagged by the catalog replay `reasoning_content` on assistant tool turns.
  Usage accepts OpenAI's `prompt_tokens_details`, DeepSeek's
  `prompt_cache_hit_tokens`, Kimi's legacy top-level `cached_tokens`, and Groq's
  `x_groq.usage`. `prompt_tokens` stays the full input. Mistral reasoning
  models answer with typed content chunks (`thinking` and `text`), in both
  collected and streamed replies. Structured refusals (`refusal`) are visible
  text. Tool calls of a non-function type (web search, code interpreter, MCP)
  run at the provider. A streamed call without an
  `index` is call zero.
- **Responses.** Events that omit `output_index` are resolved through `item_id`.
  `response.function_call_arguments.done` completes a call whose item is missing
  from the terminal response. `response.failed`, the plain `error` event and
  incomplete responses (token limit, content filter) are terminal.
- **Anthropic Messages.** `server_tool_use` and `*_tool_result` blocks (web
  search) can stream argument fragments. The decoder only emits client calls
  for `tool_use` blocks. `refusal` and `model_context_window_exceeded` are stop reasons.
  Usage totals are the sum of uncached input, cache writes and cache reads.
- **Gemini.** Parallel function calls carry their own thought signatures.
  `LANGUAGE` and image safety reasons are content-filter stops. A malformed
  or unexpected call is a protocol failure. A missing thought signature is an
  invalid request.
- **Ollama.** Each complete tool call published in its own record without an
  index is a separate call. Indexed fragments merge by index.

Anthropic cache breakpoints come from catalog capability and cache options.
The default marks the last system block and the last tool definition.
`CachePolicy.system_prefix` can limit the stable system blocks, and
`conversation_prefix` can mark the last cacheable content block in the stable
conversation prefix. The conversation count excludes system messages. These
are prefix lengths, with zero disabling the corresponding breakpoint. The PHP
runtime merged the catalog's `cache_control` at the top level of the request,
where it has no effect. The PHP fixture is
`tests/conformance/ai/php-parity/cache-policy.json` and the Rust tests assert
the corrected positions in the `expected_fix` entries. Rust also checks cache
capability on the selected provider and model, which keeps Anthropic's marker
off other endpoints that share its wire format.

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
cargo test -p opencompany-ai --locked --test live_glm glm_ -- --ignored --test-threads=1 --skip record_glm_tool_conversations
```

The `conformance` tests replay one golden transcript and JSON reply per format.
The `budget` tests exercise admission and settlement. The `cases` tests replay
`tests/conformance/ai/<format>/cases/` and the shared HTTP retry matrix.
The `php_parity` tests use cost and cache-policy fixtures recorded by
`tests/Feature/Conformance/AiParityConformanceTest.php`. The fixture layout and
the sources of every recorded shape are documented in
`tests/conformance/ai/README.md`.

The last command requires `GLM_API_KEY` and accepts `GLM_URL` when it matches the
catalog coding endpoint. The tests exercise nonstream chat, streamed reasoning,
and a tool call followed by its result. The coding endpoint is used for chat.
Z.ai exposes embeddings on its separately billed general API. With
`GLM_RECORD_DIR` set, the ignored `record_glm_tool_conversations` test captures
two tool conversations through a local recording proxy for new fixtures.
