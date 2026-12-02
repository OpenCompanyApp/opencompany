# AI transport conformance fixtures

Each format has a streaming body, the equivalent JSON reply, and the expected
normalized public stream and aggregate response. The Rust tests replay them
through a local HTTP server with fragmented transfer encoding. Fixture prompts,
tools, signatures, and generation IDs are synthetic except for the scrubbed
GLM captures below.

- `chat/` uses the Chat Completions chunk shapes and OpenRouter's usage and
  reasoning extensions. The terminal usage chunk follows the finish reason.
  [OpenAI Chat Completions](https://developers.openai.com/api/reference/resources/chat/completions) · [OpenRouter reasoning](https://openrouter.ai/docs/guides/best-practices/reasoning-tokens)
- `responses/` uses the Responses event schema and Laravel AI's Codex request
  behavior. It tests multi-part text, encrypted reasoning, and function arguments.
  [Responses SSE reference](https://developers.openai.com/api/reference/resources/responses/streaming-events)
- `anthropic/` uses Anthropic's Messages SSE event sequence. The retained
  thinking signature and redacted block precede the tool call.
  [Claude message streaming](https://platform.claude.com/docs/en/build-with-claude/streaming)
- `gemini/` uses generateContent, including signatures on text and tool calls.
  [Generate content](https://ai.google.dev/api/generate-content) · [Thought signatures](https://ai.google.dev/gemini-api/docs/thought-signatures)
- `ollama/` uses native chat NDJSON with thinking, a tool call, and a final
  token count record. The fragmented-call case adapts Laravel AI's tests for
  partial argument strings and fallback call IDs. [Ollama chat](https://docs.ollama.com/api/chat) · [Laravel AI 0.6.8 streaming tests](https://github.com/laravel/ai/blob/b457ea4c0ec0fb1bca5504666332b653f7648d7e/tests/Feature/Providers/Ollama/StreamingTest.php)

The two `chat/glm-*.sse` files were captured from the Z.ai coding endpoint
using the catalog's default request model. Z.ai reported `glm-5.3` in the
response. The captures use a fixed arithmetic prompt and a synthetic weather
tool. Request and call IDs were replaced and envelope fields unrelated to the
test were removed. The accompanying JSON files assert the normalized
aggregate turns. [Z.ai coding endpoint](https://docs.z.ai/devpack/quick-start)
