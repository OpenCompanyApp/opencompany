# AI transport conformance fixtures

Language-neutral inputs for `crates/ai` (`opencompany-ai`). The Rust tests
replay them through a local HTTP server that fragments every body into 17-byte
chunks, so framing, credentials, error classification and request encoding are
exercised together. Prompt text, tools, signatures and IDs are synthetic unless a
file says it was recorded live.

| Path | Consumed by | Contents |
|---|---|---|
| `<format>/stream.txt`, `response.json`, `expected.json` | `tests/conformance.rs` | One golden transcript and the equivalent JSON reply per format, with the exact normalized event stream and aggregate reply. |
| `<format>/cases/*.json` | `tests/cases.rs` | Table-driven cases: parallel and fragmented tool calls, keep-alives, every stop reason, mid-stream and HTTP errors, usage, provider extensions and request encoding. |
| `chat/glm-reasoning.*`, `chat/glm-tool.*` | `tests/conformance.rs` | Earlier Z.ai captures of streamed reasoning and a single tool call. |
| `chat/cases/glm-live-*.json` with sidecar `.sse` files | `tests/cases.rs` | Two live Z.ai turns with parallel tool calls and seven live turns with reasoning and tool-result replay. |
| `http-retry.json` | `tests/cases.rs` | The 429, 529 and 503 responses with seconds and HTTP-date retry headers replayed against all five formats. |
| `php-parity/costs.json` | `tests/php_parity.rs` | Recorded by PHP: `CostCalculator` estimates over the whole catalog. |
| `php-parity/cache-policy.json` | `tests/php_parity.rs` | Recorded by PHP: `PromptCachePolicy` and `CachingTextGateway` decoration, plus the Anthropic wire body Laravel AI sends. |

Formats: `chat` (OpenAI-compatible Chat Completions), `responses` (OpenAI
Responses, ChatGPT backend), `anthropic` (Messages), `gemini` (generateContent),
`ollama` (native chat NDJSON).

## Case files

A case file is one case, or a `cases` array whose siblings are defaults merged
into every entry (an entry's own key wins). Only the expectations that are
present are checked, so a case can pin one behaviour without transcribing every
event. Each case carries an `about` note naming the shape it protects and its
source.

```jsonc
{
  "about": "where the shapes come from",
  "provider": "openrouter",            // catalog id or alias (required)
  "model": "optional model id",        // default: test-model
  "call": "stream",                    // stream (default) | generate | conversation
  "base": "/proxy/v1",                 // optional path under the fixture endpoint
  "turn": {                            // ChatRequest as JSON; default: one user message
    "messages": [], "tools": [], "options": {}
  },
  "reply": {
    "status": "200 OK",                // default 200 OK
    "content_type": "text/event-stream", // default per format
    "headers": "Retry-After: 6\r\n",   // raw header lines
    "lines": [ { "id": "..." }, ": keep-alive", "data: [DONE]" ]
  },
  "expect": {
    "events": [],                      // exact normalized transcript
    "before_error": [],                // events emitted before the failure
    "response": {},                    // exact collected reply
    "stop": "tool_calls",              // terminal reason only
    "error": { "kind": "rate_limited", "retry_after": { "seconds": 6 } },
    "request": {},                     // exact JSON body sent
    "request_path": "POST /messages",
    "request_headers": ["x-api-key: local-test"]
  }
}
```

- **Reply bodies.** `reply.lines` lists stream frames: an object becomes a
  `data:` frame (a bare NDJSON row for Ollama) and a string is written verbatim,
  which is how comments, `[DONE]` and blank rows are expressed. `reply.body` is
  a raw string (exact CRLF or BOM framing), a JSON value (error envelopes), or
  `reply.file` names a sidecar wire capture relative to the format directory.
- **Errors.** `expect.error` is a kind, or an object with `kind`, optional
  `status` and optional `retry_after` of `{"seconds": 6}`, `{"millis": 1200}` or
  `{"http_date": "Thu, 01 Jan 2043 00:00:00 GMT"}`. Kinds: `rate_limited`,
  `overloaded`, `auth`, `insufficient_credits`, `content_filter`,
  `context_length`, `invalid_request`, `network`, `timeout`, `interrupted`,
  `protocol`, `http`. An absolute HTTP-date is checked against the wait that
  remains from now (within two seconds); a past date expects no wait.
- **Conversations.** `call: "conversation"` replays `turns`, each with its own
  `reply` and `expect`. After a turn the harness appends the collected assistant
  reply, the turn's `results` (tool results as `ToolResult` JSON) and optional
  `user` text. With `"stream": true` every turn streams and `events` apply.
  Per-turn `request` bodies prove that reasoning, signatures and tool calls are
  replayed exactly.

## Recording

The PHP recording instructions here apply to the [pre-cutover revision](https://github.com/OpenCompanyApp/opencompany/blob/3575b2ee0bbcf6a053485eb453b3512977b1e7b6/README.md).

- **PHP parity**: `RECORD_AI_PARITY=1 vendor/bin/phpunit tests/Feature/Conformance/AiParityConformanceTest.php`
  rewrites `php-parity/*.json`. Without the variable the same test verifies the
  committed bytes, so a PHP change that moves the ledger or cache contract fails.
  The cost matrix covers every registration name (canonical IDs and aliases),
  every listed model plus unknown IDs, and usage vectors with cache reads, cache
  writes and rounding ties. The cache fixture records the provider options for
  every registration name, the instructions and options each provider's gateway
  receives for ten turns (system prompt bags, sampling options, tools, a long
  history, call-level overrides), and the Anthropic request body Laravel AI
  builds for them. The `expected_fix` entries pin effective Anthropic block
  markers because PHP writes the same option at the request root. Rust gates
  these markers on the catalog's provider and model capability.
- **GLM live**: with `GLM_API_KEY`, `GLM_URL` and `GLM_RECORD_DIR` set,
  `cargo test -p opencompany-ai --locked --test live_glm record_glm_tool_conversations -- --ignored --test-threads=1`
  drives two tool conversations through the crate against the Z.ai coding
  endpoint via a local recording proxy and writes the raw requests, responses
  and decoded turns. The captures are reviewed, scrubbed of IDs and timestamps,
  and assembled into `chat/cases/glm-live-*.json` and their SSE sidecars. Z.ai
  reported `glm-5.3` on all nine captured turns. `GLM_API_KEY` was the only
  provider credential available for this recording.

## Sources per format

- `chat/`: OpenAI chat chunk shapes and error codes
  ([API reference](https://developers.openai.com/api/reference/resources/chat/completions),
  [error guide](https://platform.openai.com/docs/guides/error-codes));
  OpenRouter mid-stream errors, typed error codes, keep-alive comments, the final
  usage chunk, `X-Generation-Id` and `reasoning_details`
  ([errors](https://openrouter.ai/docs/api-reference/errors-and-debugging),
  [streaming](https://openrouter.ai/docs/api/reference/streaming),
  [reasoning tokens](https://openrouter.ai/docs/guides/best-practices/reasoning-tokens));
  DeepSeek `reasoning_content`, cache hits and error types
  ([error codes](https://api-docs.deepseek.com/quick_start/error_codes));
  Kimi usage and reasoning
  ([chat API](https://platform.moonshot.ai/docs/api/chat));
  Z.ai finish reasons, built-in tool calls and business error codes
  ([chat completion](https://docs.z.ai/api-reference/llm/chat-completion),
  [error codes](https://docs.z.ai/api-reference/api-code));
  xAI reasoning, `cost_in_usd_ticks`, server tool calls and refusals
  ([OpenAPI](https://api.x.ai/api-docs/openapi.json));
  Mistral typed thinking chunks
  ([reasoning](https://docs.mistral.ai/inference/conversations/reasoning));
  Groq `reasoning`, `x_groq.usage` and error envelope
  ([errors](https://console.groq.com/docs/errors)). Laravel AI 0.6.8's provider
  gateways and streaming tests supplied the remaining compatible shapes.
- `responses/`: [Responses streaming events](https://developers.openai.com/api/reference/resources/responses/streaming-events)
  and Laravel AI's OpenAI streaming tests.
- `anthropic/`: [Messages streaming](https://platform.claude.com/docs/en/build-with-claude/streaming)
  (tool use, web search, thinking), [stop reasons](https://platform.claude.com/docs/en/build-with-claude/handling-stop-reasons),
  [refusals](https://platform.claude.com/docs/en/build-with-claude/refusals-and-fallback),
  [errors](https://platform.claude.com/docs/en/api/errors),
  [rate limits](https://platform.claude.com/docs/en/api/rate-limits) and
  [prompt caching](https://platform.claude.com/docs/en/build-with-claude/prompt-caching).
- `gemini/`: [generateContent](https://ai.google.dev/api/generate-content)
  (finish and block reason enums, usage metadata, thought signatures) and the
  Google error codes; Laravel AI's Gemini streaming tests.
- `ollama/`: [chat API](https://docs.ollama.com/api/chat) and the error strings
  in `ollama/server/routes.go`; Laravel AI's Ollama streaming tests for
  fragmented arguments and fallback call IDs.

The two `chat/glm-*.sse` files were captured from the Z.ai coding endpoint using
the catalog's default request model; Z.ai reported `glm-5.3` in the response.
They use a fixed arithmetic prompt and a synthetic weather tool. Request and call
IDs were replaced and envelope fields unrelated to the test were removed; the
JSON files assert the normalized aggregate turns.
[Z.ai coding endpoint](https://docs.z.ai/devpack/quick-start)
