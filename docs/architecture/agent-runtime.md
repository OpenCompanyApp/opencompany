# Agent runtime

How OpenCompany runs an agent, survives crashes and retries, and talks to model providers.
The code is in `apps/avok/src/domains/runtime` (orchestration), `apps/avok/src/models/runtime`
(persistence) and `crates/ai` (one model turn over HTTP).

## Records

| Record | Owns |
|---|---|
| `tasks` | The unit of work people see: progress, result, lifecycle |
| `agent_runs` | The durable run: attempts, lease, cancellation, terminal state, who it acts for |
| `agent_tool_executions` | A claim for every tool call, written before the call, with its encrypted result |
| `task_steps` | The tool history shown to people |
| `llm_usage_events` | Tokens, cost and provider of every model turn |
| `jobs`, `failed_jobs` | Queue delivery only |

A task has at most one run, and a queue retry reuses it. The queue payload holds two IDs, the workspace and the
run. It never carries messages, principals or keys, so the worker always reloads and re-authorizes.

## One run

1. A chat message, an assigned task or a routine creates the task and its run in the same transaction as
   the domain change. The queue job is published after that commit.
2. The worker admits the run. It charges one attempt and takes a 60-second lease with a random token. An agent
   has one running run at a time; other runs of that agent wait. Paused, offline, sleeping, cancelled and
   out-of-attempts runs are not admitted.
3. The runtime builds the prompt from the agent's identity files, the conversation and memory. Every source is
   permission-checked, and memory is passed as untrusted data, never as system instructions.
4. Each model turn is stored, encrypted, before any of its tool calls start. The worker renews the lease and
   checks for cancellation every five seconds.
5. Each tool call passes the policy engine (see [Governance](governance-model.md)). A call that needs approval
   parks the run; other calls in the same turn still run.
6. The reply message, its events and the final run state commit together.

| Run kind | Attempts |
|---|---|
| Chat reply, assigned task | 3 |
| Routine that uses an agent | 2 |
| Script routine | 1 |

Only provider failures that are marked retryable, and a reply that could not be committed, are retried. A job may
run for 30 minutes and may wait up to 24 hours for its turn.

## Retries never repeat a side effect

A tool call is identified by its position in the run plus a signature of its arguments.

- If the same call already finished, a retry gets the stored result and the tool does not run again.
- If the earlier call never reported a result, or the retry asks for something else at the same position, the
  call is marked ambiguous and is not repeated.

This is at-most-once, not exactly-once: OpenCompany cannot commit its own database together with a third-party
API. A person decides what to do with an ambiguous call.

## Cancel, pause and recovery

Cancellation and pause are stored on the run. A live worker finishes the tool call it is in, then releases the
agent. A lost worker cannot come back: its lease token no longer matches.

`agent-runs:reconcile` runs every minute. It fails runs whose lease expired and publishes queued runs again
when their queue job was lost.

All jobs use one queue. A full queue delays chat, routines and indexing together; add `queue:work` processes to
get more capacity.

## Limits

| Environment variable | Default | Meaning |
|---|---|---|
| `AGENT_MAX_STEPS` | 40 | Model turns per run |
| `AGENT_MAX_TOOL_CALLS` | 100 | Tool calls per run |
| `AGENT_MAX_OUTPUT_TOKENS` | 4096 | Output tokens per turn, capped by the model |
| `AGENT_MAX_INPUT_BYTES` | 131072 | Prompt size |
| `AGENT_MAX_MEMORY_BYTES` | 16384 | Memory added to the prompt |
| `AI_REQUEST_TIMEOUT` | 300 | Seconds per provider request |

A run that reaches its limit of turns or tool calls gets one more turn without tools, to say what it finished. The
reply ends with a note that names the limit. A run that fails posts a plain explanation in the conversation, and the
server logs the cause.

## Providers and models

`crates/ai/catalog/providers.json` lists the providers with their wire format, sign-in method, default model,
context sizes, capabilities and prices: Anthropic, OpenAI, OpenAI Codex, Google Gemini, DeepSeek, Groq, Mistral,
xAI, OpenRouter, Perplexity, Cohere, Z.ai, Kimi, MiniMax, Mimo, StepFun, Alibaba DashScope and Ollama.

- An agent's model is stored as `provider:model`. A model that is not in the catalog works on a known
  provider and inherits that provider's defaults. Add a catalog entry only for a better label, price or limit.
- Workspace settings hold the credentials, a custom endpoint and an optional list of allowed models. Without
  them the installation's environment variables apply, for example `ANTHROPIC_API_KEY`, and
  `AI_DEFAULT_FOR_AGENTS` picks the default provider. A provider switched off in a workspace does not fall
  back to the installation.
- An installation key is only sent to the installation's own endpoint, never to an endpoint a workspace chose.
  All provider traffic goes through the outbound network policy in `crates/net`, without redirects.
- Ollama needs no key, so nothing shows whether a server is running. Its models are offered once an admin saves
  Ollama in Integrations or the installation sets `OLLAMA_URL`.
- OpenAI Codex signs in with OAuth. The tokens are stored encrypted per workspace.
- A model without streaming support returns its reply in one piece.

The [`opencompany-ai` README](../../crates/ai/README.md) documents the wire formats, retry classes and cost rules.

## AI Gateway

`/api/ai-gateway/v1` offers `models`, `chat/completions` and `embeddings` in the OpenAI format, so other
software can use the workspace's providers. A key belongs to one workspace, expires, and can be limited to
certain operations and models. Calls are written to `llm_usage_events` like agent turns.
