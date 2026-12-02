# OpenCompany on Laravel for Rust: rewrite plan

Status: **Accepted by the owner, 2026-12-02, with the changes in [Owner decisions](#owner-decisions-2026-12-02).**
Execution has started. Linear: GIN-2747 (this plan), the epic below, updating GIN-2057 (target
stack, 2026-11-09).

This page records what OpenCompany is today, how each part maps to
[Laravel for Rust](https://laravel.com/rust/docs), how the rewrite is done, in what order, with what
effort, and what can go wrong. The direction-doc edits that follow from it are listed in
[Docs to change](#docs-to-change-after-approval).

## Owner decisions (2026-12-02)

Rutger read the proposal and decided:

| # | Decision | Effect on this plan |
|---|---|---|
| 1 | **Big bang: rewrite everything at once; all PHP goes.** | No milestone waits on another app's production window, and nothing is kept in PHP. R0–R7 run now, as parallel as their dependencies allow. The cutover deletes every PHP file, Composer and the PHP CI |
| 2 | **"A perfect rewrite, taking the future into account."** | Port behaviour exactly where it is right; where the [Product Direction](../PRODUCT_DIRECTION.md) already decided a new shape (Spaces, Issues instead of Lists, change sets, one Files store, the event log, routines), build the new shape directly instead of porting the old one |
| 3 | **CI on GitHub-hosted runners, not Jog.** The repository is public, so GitHub Actions minutes are free | All workflows use `ubuntu-24.04`, with actions pinned by SHA and `Swatinem/rust-cache` |
| 4 | **Test a lot, including visual checks and live runs with the GLM key** | Playwright visual checks of the SPA against the Rust backend; live provider tests with the existing GLM (Z.ai) key, opt-in in CI through an env var, always run before merging AI-runtime work |
| 5 | **Chat adapters (Slack, Teams, Discord, Google Chat and others) are built by us, in a modular system** | Replaces "Chatogrator adapters not ported": a framework-free `crates/channels` with one adapter trait, Telegram as the first adapter and the others as separate modules (see [Channel adapters](#channel-adapters)) |
| 6 | **Workers:** Codex `gpt-6.2-sol`, plus `omp` with GLM 5.4, checked for quality | See [Execution](#execution) |

The rest of this page has been updated to match. Where it still says "pause" or "wait", the
decision above wins.

## Summary

**Recommendation: go, as a contract-first rewrite with one cutover, not a route-by-route strangler
in production.**

- **Where:** a new Cargo workspace in `next/` in this repository. The PHP app keeps running beside it
  until the cutover, then `next/` moves to the root and the PHP code is deleted.
- **The seam:** the spec-first `/api/v1` OpenAPI document and the realtime stream protocol. Neither
  exists yet, so writing them is the first milestone. They are shared with the Vue SPA work
  (GIN-1757) and the `oc` CLI, so all three move at once against one contract.
- **Why not a strangler in production:** OpenCompany has no users and no production traffic to
  protect, which is the strangler's main benefit. Its costs are real here: Laravel for Rust cannot
  share sessions or queue jobs with PHP Laravel (checked in its source), and the agent run control
  plane touches every domain, so running both stacks on one database means building bridges that are
  thrown away. GIN-2057's discipline stays: language-neutral conformance vectors and contract tests
  are the oracle, and the PHP app is the reference until cutover.
- **PHP freezes now:** fixes and security only. New backend features (the MCP client rebuild, Drive,
  routines from chat, artifacts) are built in Rust, not twice.
- **Effort:** about **100 to 135 agent sessions** (the tier without a computer added about six to
  R4). With four to six sessions in parallel, that is roughly **7 to 10 weeks** of calendar time,
  including review and CI waits. The range is wide: the VFS shell and the agent runtime are the
  uncertain parts.
- **Phase 1 product work:** the backend part pauses for the length of the rewrite; the SPA and the
  `oc` CLI continue against the spec, so the pause costs less than it looks.
- **Top risks:** a framework that is three days old (0.x, pinned to `=0.1.4`); the AI runtime has no
  Rust equivalent of `laravel/ai`, so we write our own (about 10k lines); the VFS shell (awk, sed and
  jq interpreters) must match byte for byte, except the audited defects marked `expected_fix`
  (GIN-2798); momentum on the product while the port runs.
- **Go now** for everything (owner decision 1). The cutover (R7) happens when the parity gates are
  green and the SPA covers daily use.

## What OpenCompany is today

Measured on `main` at `c3f99e8` (2026-11-23). Line counts include comments and blank lines; the code
is comment-heavy by policy.

| Area | Size |
|---|---|
| `app/` PHP | 756 files, 118,877 lines |
| Tests (PHP) | 211 files, 48,756 lines, 1,331 test methods (PHPUnit-style classes run by Pest) |
| Conformance vectors | 197 authorization cases in `tests/conformance/authorization/*.json` |
| `resources/js` | 325 files, 82,281 lines, all Inertia; about 17k of them generated Wayfinder sources |
| Routes | 363: 257 under `api/` (no `/api/v1` yet), 30 Inertia pages, 44 Telescope, Breeze auth |
| Database | PostgreSQL 18 + pgvector; squashed baseline `database/schema/pgsql-schema.sql` (5,085 lines, about 82 tables) plus 12 later migrations |
| Queue | Database driver, one `default` queue, 12 job classes, no Horizon, no Redis |
| Realtime | Reverb (Pusher protocol), 8 channels, 9 broadcast events; no SSE event stream yet |
| Runtime | FrankenPHP + Octane, supervisord running web, Reverb, queue workers and scheduler in one image |
| Composer packages | 12 runtime: `laravel/framework`, `laravel/ai`, `bowerbird/ruby-engine`, `inertia-laravel`, `octane`, `reverb`, `sanctum`, `telescope`, `tinker`, `wayfinder`, `opencompany/chatogrator`, `pgvector/pgvector` |

### By domain

| Area | Lines | What it does | Complexity |
|---|---:|---|---|
| `Domain/Vfs` | 32,175 | The agent-facing virtual filesystem: a safe Unix-like shell (lexer, pipes, paging) with its own `awk`, `sed`, `jq`, `diff` and `printf` engines (15.2k), mounts over every workspace object (14.5k), schema and guide generation, audit sink | **High:** largest area, security-critical, behaviour must match exactly except the vectors marked `expected_fix` (GIN-2798) |
| `app/Agents` (tools and runtime) | 21,773 | `OpenCompanyAgent`, 153 tool classes in 17 families, `ToolRegistry`, run objects, subagent orchestration | **High:** every tool is written against `laravel/ai`'s tool contract |
| `Domain/Chat` (Telegram) | 10,634 | App-owned Telegram runtime: webhook pipeline (one 5,146-line class), receipts and idempotency, cards, notifications, digest, Mini App verifier | **High:** external I/O, idempotency, one oversized class |
| `app/Services` | 13,625 | Older service layer: Telegram service, approval execution, files, mruby sandbox, memory (chunking, embeddings, hybrid search, reranking, compaction), MCP client, Chatogrator bridge, model catalogs | **Med-High** |
| `Http/Controllers/Api` | 9,710 | 49 JSON controllers plus the AI Gateway | **Med:** becomes `/api/v1` handlers |
| `app/Models` | 6,653 | 68 Eloquent models | **Med** |
| `Domain/Authorization` | 3,525 | Pure policy engine (1,166 lines), facts loader, hash-chained decision ledger, agent permissions, on-behalf-of | **High but specified:** 197 vectors exist |
| `Domain/Web` | 3,489 | Web search and fetch adapters (Brave, Tavily, Perplexity, Jina, Firecrawl, SearXNG, others), SSRF guard | **Med** |
| `app/Console` | 2,437 | 19 commands (routine tick, run reconciliation, Telegram, web, VFS tooling) | **Low** |
| `Domain/Ai` + `app/Ai` | 2,860 | App-owned provider catalog (22 providers), Codex OAuth, AI Gateway, embeddings, usage and cost ledger, prompt-cache policy | **High:** leans on `laravel/ai` for the wire formats |
| `Domain/AgentRuntime` | 1,672 | Chat turns, task execution, idempotent tool executor, delegation guard, retry classifier | **High:** concurrency and idempotency |
| `app/Jobs` | 1,475 | 12 jobs (agent respond, task, routines, compaction, indexing, Telegram media and approvals, OpenRouter reconcile, MCP refresh) | **Med** |
| `Domain/Routines` | 1,353 | Routines, cron and time zones, script routines, built-ins | **Med** |
| `Domain/CodeMode` | 1,239 | Bridge from mruby `app.*` calls to host tools | **Med-High** |
| Smaller domains | 2,904 | Agents, Integrations, Work, Calendar (recurrence, ICS), Settings, Events (event log), Collaboration, Connections (vault, credential broker), Knowledge, Governance (`RunReverter`) | **Low** to **Med**; Events and Connections are foundational |
| Other (`Events`, `Listeners`, `Middleware`, `Providers`, `Support`) | about 2,300 | Broadcast events, chat mirroring, workspace middleware | **Low** |

Three areas (VFS, agent tools, Telegram) are about 65% of `app/`.

### Not built yet, so nothing to port

`/api/v1` and its OpenAPI document, the SSE/WebSocket event stream (GIN-1755), personal access
tokens, host tokens and the user device flow, an MCP server, deep connectors (Drive, OneDrive, mail,
calendar), the new SPA, and 2FA. The rewrite builds these once, in Rust.

## Laravel for Rust in one page

Crate `laravel-rust` 0.1.4 (library `laravel`), MIT, edition 2024, Rust 1.99 or newer, on Axum 0.8,
Tokio, sqlx 0.9 and MiniJinja (not Tera). 22 sub-crates, about 197k lines plus about 108k lines of
tests, 69 bundled guides. First release 2026-11-29; 0.1.0 to 0.1.4 shipped within three days. Read
from the crate sources in `~/.cargo/registry/src/*/laravel-rust-*0.1.4/`.

| Has (checked in source) | Missing (with upstream issue) |
|---|---|
| Routing, middleware (any Tower layer), CORS, CSRF, rate limiting, signed URLs, uploads | OpenAPI generation, API resources |
| Typed ORM over sqlx: models, relations, scopes, events, transactions as savepoints, raw sqlx always available | Global scopes and soft-delete behaviour ([#451](https://github.com/laravel/rust-framework/issues/451)), composite keys (#499) |
| pgvector columns, HNSW, similarity queries; jsonb | tsvector, arrays and native enums in the typed layer (raw sqlx works) |
| Forward-only Rust migrations; same `migrations` table as PHP; PHP rows are ignored | |
| Session auth, bcrypt that verifies PHP `$2y$` hashes, password reset, email verification, social login, custom request guards | Sanctum or PATs, token-or-session on one route (#463), OAuth server, 2FA (#505, not planned), Argon2 (#452) |
| Encryption that reads PHP `encryptString` payloads and `encrypted` casts; PHP-compatible encrypted cookies | Sessions shared with PHP (payload is JSON, auth key differs) |
| Queue: database, Redis, SQS; retries, backoff, chains, batches, failed jobs, debounce | Unique jobs; PHP-to-Rust job dispatch (#424) |
| Scheduler, durable workflows, in-process tasks, events and listeners | |
| Broadcasting over the Pusher protocol | A production WebSocket server: the built-in Reverb is for local development |
| SSE responses (`EventStream`, keep-alive, disconnect detection); `into_router()` to merge raw Axum routers | WebSocket handler API (Axum's `ws` can be enabled by the app) |
| Mail (Resend, SES, log), notifications, storage (local, S3), cache (memory, database, Redis), feature flags, search (database + pgvector, Meilisearch, Typesense) | SMTP (#500), database notification channel, localization (#485) |
| Test harness: parallel PostgreSQL copies, HTTP test client, fakes for queue, mail, events, HTTP, storage | Telescope, Horizon, tinker |

Two traps that shape the plan:

- **`serde_json/arbitrary_precision` is forced on the whole dependency graph** (#461, open). Every
  crate that parses JSON from LLM providers, MCP servers or Telegram is built with it. Our own JSON
  handling must be tested under the app's feature set, not in isolation.
- **Exact pins.** Every sub-crate pins `=0.1.4`. Third-party packages (Spatie's ports) pin `=0.1.0`
  and need vendoring with a one-line change. Ginger's first Laravel for Rust ports pin the framework
  exactly and raise it only in a dedicated pull request; we do the same.

Lessons from Ginger's first two Laravel for Rust ports, in general terms:

- Never commit a schema dump: `migrate` loads it into a database whose `migrations` table is empty,
  which breaks a database that already has its tables. Take over the schema with a baseline
  migration that verifies before it records.
- `refresh_database` drops and rebuilds numbered copies of the test database. On a shared server,
  give every checkout its own base name ending in `_test`.
- Each test runs in a rolled-back transaction: sequences keep counting, a queue worker can't see the
  rows, and commit-time checks need a scratch database.
- Validate `DATABASE_URL` before sqlx parses it: sqlx logs unknown parameters with their values, and
  sqlx-postgres 0.9.0 connects as `anonymous` when the URL names no user.
- An unset `APP_ENV` means production, and production answers only `APP_URL`'s host (400 otherwise),
  which matters for health checks and the separate artifact and form origins.
- Delete the skeleton's shared `build-dir` from `.cargo/config.toml`; worktrees build concurrently.

## How each area maps

Legend: **Native** = a Laravel for Rust module does it. **Crate** = an external Rust crate.
**Hand** = we write it. **Gap** = missing and needs a decision.

| OpenCompany area | Laravel for Rust | Approach | Notes |
|---|---|---|---|
| HTTP API (`api/*` → `/api/v1`) | Routing, validation structs, middleware, rate limiting | Native + Hand | Handlers are written against the OpenAPI document, not ported controller by controller |
| OpenAPI document | None | Hand (spec-first) | The YAML is the source of truth; Rust request and response types are checked against it in CI (see [Contract and tests](#contract-and-tests)) |
| Eloquent models (68) | ORM models over sqlx | Native | No global scopes: workspace scoping becomes an explicit `WorkspaceScope` query helper plus a CI check that no workspace table is queried without it |
| Migrations and schema | Forward-only migrations, same `migrations` table | Native | One baseline migration adopts the current schema (see [Data and schema](#data-and-schema)) |
| Queue and jobs (12) | Database queue, retries, backoff, chains | Native + Hand | No unique jobs: uniqueness and "one run per agent" move into the run control plane's own leases in `agent_runs`, which already exist |
| Schedule (7 entries) | Scheduler | Native | |
| Cache, rate limiters | Database cache, `Throttle` | Native | New cache tables; PHP's stay for rollback |
| Sessions, CSRF | Database sessions, CSRF | Native | New `web_sessions` table; sessions don't cross from PHP |
| Encryption (vault, encrypted casts, VFS cursors) | Encrypter compatible with PHP | Native | Every current use is `encryptString` or an `encrypted`/`encrypted:array` cast, which Rust reads. Existing vault secrets, Codex tokens and tool replay payloads carry over. R0 checks that a second encrypter can be built from `VAULT_KEY`, and decrypts a fixture of each kind |
| Passwords | bcrypt, verifies `$2y$` | Native | Existing accounts keep their passwords |
| Session login, password reset, email verification | Auth module | Native | Mail needs SMTP for self-hosters (see gaps) |
| PATs, host tokens, device flow, OAuth + PKCE for native apps | Custom request guard | Hand + Crate | One composite guard resolves cookie session, personal token or host token (works around #463). Device flow (RFC 8628) and PKCE are small, written against the `oauth2` crate's types |
| Authorization engine, ledger | None | Hand, framework-free crate | Must pass the 197 vectors unchanged (see [Governance](#governance-carried-by-the-vectors)) |
| Event log, causality | Events module for in-process listeners | Hand | Small (149 PHP lines), foundational |
| Realtime stream (GIN-1755) | SSE `EventStream`; Pusher broadcasting not used | Hand | Our own protocol with cursors and resume, over SSE and WebSocket in the same binary (see [Realtime](#realtime)) |
| AI runtime (`laravel/ai` replacement) | None | Hand + Crate | The biggest gap (see [AI runtime](#ai-runtime)) |
| Agent tools (153) and tool loop | None | Hand | A Rust `Tool` trait and our own loop |
| Run control plane | Queue + database | Hand | Port as designed in `agent-run-queue-control-plane.md` |
| Memory and search | pgvector, raw SQL | Native + Hand | HNSW and `<=>` through the framework; tsvector trigger and trigram indexes stay in migration SQL |
| VFS | None | Hand, framework-free crate for the shell | See [VFS](#vfs) |
| Code Mode (mruby) | None | Crate (our engine) | See [mruby](#mruby) |
| MCP client (rebuild) | None | Crate (`rmcp`) | See [MCP](#mcp) |
| Telegram and Mini App | HTTP client | Hand | See [Telegram](#telegram) |
| Chatogrator adapters (Slack, Discord, Teams, Google Chat, GitHub, Linear) | None | Hand, our own modules | Owner decision 5: rebuilt as adapters in `crates/channels` (see [Channel adapters](#channel-adapters)); the vendored package goes |
| Web search and fetch | HTTP client | Hand | Small adapters; the SSRF guard becomes one shared Rust client (see MCP) |
| Codex OAuth | None | Hand | See [Codex OAuth](#codex-oauth) |
| AI Gateway (OpenAI-compatible server) | Routing | Hand | Reuses the AI crate's wire types; adds streaming, which PHP lacks |
| Files and storage | Storage (local, S3) | Native | S3 works natively, which PHP never installed |
| Mail | Resend, SES, log | Gap | Self-hosters need SMTP: write a `lettre`-based transport (small) or wait for #500 |
| Notifications | Mail channel | Hand | Database and push notifications are ours anyway (event log, Web Push) |
| Calendar, ICS | None | Hand | Small; `icalendar` or `rrule` crates can help with recurrence |
| Chart and SVG rendering (`rsvg-convert`, server-side Mermaid) | None | Crate (`resvg`) | Mermaid moves client-side per the direction, so no Node at runtime |
| Telescope | None | Dropped | Replaced by structured JSON logs and OpenTelemetry (a framework feature) |
| Inertia pages (37) | `inertia-laravel-rust` | **Not ported** | Inertia is frozen; the SPA replaces it. The Telegram Mini App becomes an SPA route |
| Breeze auth pages | None | Not ported | The SPA owns sign-in screens |
| 2FA | Gap (#505 not planned) | Hand, after cutover | TOTP with `totp-rs`, WebAuthn later; not in PHP today either |
| Localization | Gap (#485) | Not needed yet | The SPA owns UI strings; server strings are few |

### AI runtime

`laravel/ai` is load-bearing: 210 files use it. It owns the tool contract, the tool loop, the
provider wire formats and the streaming events. OpenCompany already owns the catalog, credentials,
Codex auth, prompt-cache policy, usage and cost ledger, so the Rust side replaces only what the
package did.

Provider catalog today: 22 providers in five chat wire formats plus Cohere rerank.

| Wire format | Providers |
|---|---|
| OpenAI Chat Completions (compatible) | 15: OpenAI, DeepSeek, Groq, Mistral, xAI, OpenRouter, Perplexity, Z (two), Kimi (two), MiMo (two), StepFun, Alibaba |
| Anthropic Messages | Anthropic, MiniMax (two) |
| Gemini | Gemini |
| Ollama | Ollama |
| OpenAI Responses (ChatGPT backend) | Codex |
| Rerank | Cohere |

There is no official Rust SDK from Anthropic or OpenAI. Community crates exist: `async-openai`
(generated from OpenAI's spec, covers Chat Completions and Responses), `genai` (native OpenAI,
Responses, Anthropic and Gemini protocols, with Anthropic `cache_control` and cached-token usage) and
`rig` (an agent framework with its own loop).

**Recommendation: hand-write thin wire-format clients in a framework-free `crates/ai`,** on
`reqwest` 0.13 plus `sse-stream`, using `async-openai`'s types for the OpenAI formats and keeping the
catalog as data. Reasons:

- We need exact control over Anthropic `cache_control` placement, reasoning and thinking blocks
  (including signed thinking replayed across tool turns), usage fields per provider (cache read and
  write tokens) and OpenRouter generation IDs. A multi-provider crate would also bring its own
  model-to-provider routing, which duplicates our catalog.
- `rig`'s agent loop can't host our approvals, change sets and per-call permission re-checks, so it
  would be bypassed anyway. `genai` is the best reference for provider edge cases and a useful
  cross-check in tests, not a runtime dependency.
- Five formats is a bounded job: one request builder, one stream decoder into one normalised event
  enum (`TextDelta`, `ToolCallDelta`, `ReasoningDelta`, `Usage`, `Stop`), and recorded fixtures per
  format.
- The catalog stays data: `generated/providers.php` is exported once to JSON or TOML and compiled
  in, so no provider ID or capability is hardcoded in Rust (an AGENTS.md rule).

Parts of `crates/ai`, with rough size:

| Part | Rust lines (estimate) |
|---|---:|
| Normalised message, tool and event types; JSON Schema for tools | 1,000 |
| Five chat wire formats with streaming, tool calls, reasoning, prompt-cache hints | 3,500 |
| Embeddings (OpenAI-compatible, Gemini, Ollama) and rerank (Cohere) | 600 |
| Usage normalisation and cost from catalog prices | 500 |
| Tool loop: model → tool calls → results, max steps, cancellation and heartbeat hooks, resume | 1,200 |
| Recorded SSE fixtures and tests | 3,000 |

The tool loop lives in the app, not in `crates/ai`, because each tool call passes the run guard, the
idempotent pre-call claim, approval wrapping and the untrusted-output wrapper. Those are ports of
existing PHP classes (`RunGuardedTool`, `IdempotentToolExecutor`, `ApprovalWrappedTool`,
`UntrustedOutputTool`).

The **AI Gateway** reuses the same `async-openai` types as a server and gains chat streaming, which
PHP lacks.

### MCP

The current client is app-owned PHP (Streamable HTTP, JSON-RPC, SSE or JSON responses, per-request
SSRF policy, hourly tool refresh). The direction already planned a rebuild (on `laravel/mcp`) with
pinned tool definitions and OAuth 2.1.

- **Client: the official Rust SDK `rmcp`** (3.12, November 2026). It implements MCP 2026-07-28,
  the version the direction names, with Streamable HTTP and stdio transports and an OAuth 2.1 client
  (PKCE, protected-resource discovery, CIMD and dynamic client registration, which is the
  direction's registration order). The rebuild happens once, in Rust, instead of on `laravel/mcp`
  first. Pinned tool definitions and re-approval on change are ours, on top.
- **Gap:** `rmcp` does not ship the legacy HTTP+SSE transport (2024-11-05). If old SSE-only servers
  must keep working, a small transport of our own covers it (about 200 lines).
- **SSRF:** all outbound HTTP for MCP, OAuth, web fetch and connectors goes through one `reqwest`
  client: a custom resolver (`hickory-resolver`) that drops every non-global address (loopback,
  private, CGNAT, link-local and cloud metadata, ULA, mapped and embedded IPv4), IP-literal URLs
  refused before sending, no proxy, no redirects (or each hop re-validated), only http and https, and
  a streamed response cap. `rmcp` and the `oauth2` crate both accept this client. It replaces
  `McpUrlPolicy` and `WebRequestGuard` with one implementation of about 150 lines.
- **stdio MCP** stays off the server: it runs on connected hosts through `oc host`, as the direction
  says.
- **Server** (Phase 5, "OpenCompany as an MCP server"): `rmcp`'s server side, mounted as an Axum
  route. Not part of the rewrite.

### mruby

Today the PHP adapter starts the `bowerbird-ruby-engine` binary with `proc_open`, then talks to it
over a length-framed pipe; host capabilities are PHP closures called during guest execution.

The engine is Rust (about 1,200 lines) plus a C guest (about 530 lines) around mruby 4.0.0. It is a
binary only, and its isolation **relies on being a separate process**: `RLIMIT_AS` and `RLIMIT_CPU`,
seccomp on Linux, Seatbelt on macOS, a parent-death signal, and a supervisor watchdog.

**Recommendation: link the engine's supervisor and protocol in-process; keep the guest out of
process.**

- Add a library target to `bowerbird-ruby-engine` (in its own repository, owned by the Bowerbird
  track) that exposes the supervisor, framing and protocol types. OpenCompany links it and calls
  host capabilities as async Rust callbacks instead of PHP closures.
- The guest still runs as a fresh, sandboxed child process. Running mruby inside the server process
  would lose the memory limit, CPU limit, crash isolation and seccomp that make Code Mode safe; a
  guest crash or runaway allocation would take the whole server down.
- **One binary:** the OpenCompany binary can carry the guest too, and re-execute itself as
  `avok ruby-guest` with the same isolation. Self-hosters then ship one file instead of two. This
  needs the engine's C guest built into our binary through its `build.rs`; it is a nice-to-have,
  not a blocker.
- **Later, a spike:** mruby compiled to WebAssembly under `wasmtime`, with fuel or epoch limits for
  CPU and `StoreLimits` for memory. That would run in-process with stronger isolation than linking
  mruby's C code directly, and with lower start-up cost than a process. A young open-source project
  (`kobako`) already runs mruby this way. Gate it on the Code Mode evals and the engine's fuzz
  corpus; it belongs to the shared engine, not to the rewrite.
- The existing Rust mruby bindings (`artichoke`, `mruby-sys`, `mrusty`) are archived or dead, so
  there is nothing to adopt instead of our own engine.
- The engine's Apache-2.0 licence is compatible with the AGPL application.

### pgvector and search

| Today | Rust |
|---|---|
| `document_chunks.embedding` and `embedding_cache.embedding` (`vector`, untyped dimension), HNSW index created at runtime, cosine `<=>` | The framework's pgvector support plus the `pgvector` crate's sqlx types; the runtime `ALTER TABLE … TYPE vector(n)` and HNSW creation stay as raw SQL |
| `tsvector` column maintained by a plpgsql trigger, GIN index | Unchanged in the baseline migration; queries through raw sqlx |
| 11 trigram (`pg_trgm`) GIN indexes for VFS and object search | Unchanged; raw sqlx |
| Hybrid ranking: vector + full text + Cohere or LLM rerank | Port of `RerankingService` and `DocumentIndexingService`; rerank through `crates/ai` |
| SQLite test database | **Dropped.** Tests run only on PostgreSQL with pgvector, through the framework's parallel copies |

The framework's Scout-like search module is not needed: our search is SQL we already own.

### Realtime

The direction already separated the stream protocol from Reverb (cursors and resume, filtered by
what the subscriber may read). That fits Laravel for Rust well, because its production WebSocket
story is weak (Reverb is local-only).

- **Write path:** a domain change appends to `workspace_events` (queue-before-ack), then
  `pg_notify`s the workspace channel.
- **Fan-out:** each server process holds one `sqlx::PgListener`, keeps subscriber registries in
  memory, filters each event through the authorization engine for each subscriber, and pushes it.
- **Transports:** SSE through the framework's `EventStream`, and WebSocket through Axum's `ws`
  merged with `into_router()`. Both carry the same envelope. Resume uses the event log position as
  the cursor and backfills through the events API.
- **Ephemeral side channels** (text deltas, typing, presence) go through the same connections but
  are not persisted, as the API doc allows.
- **No Reverb, no Pusher, no `laravel-echo`.** The SPA uses a small client for our protocol (or the
  shared Rust client core through the generated TypeScript client). The Inertia pages that use Echo
  keep running on PHP until cutover and are not ported, so no Pusher-compatible server is needed.
  (If one ever is, `sockudo` is a maintained Pusher-compatible server in Rust that could run as a
  sidecar.)
- NOTIFY payloads are capped at 8,000 bytes and are lost while a listener reconnects, so the
  notification carries only the event ID, and the cursor backfill covers the gap.
- Works on one node out of the box; several nodes share LISTEN/NOTIFY, so self-hosting needs nothing
  extra. Roughly 1,000 lines.

### Auth

| Need | Plan |
|---|---|
| Web SPA sign-in | First-party cookie session (framework sessions, `web_sessions`), CSRF on writes |
| Existing passwords | Framework bcrypt verifies PHP `$2y$` hashes; no reset needed |
| Personal access tokens (`oc`, scripts, `oc mcp serve`) | Random 32-byte secret with a type prefix, stored as SHA-256, scoped, expiring, listable, revocable |
| Host tokens (`oc host`) | Same table, separate type; scoped to the host's approved capabilities; rotated; can never act as a user or approve |
| Device flow (`oc login`) | RFC 8628 endpoints written by hand: device code, user code page in the SPA, polling with `slow_down` |
| OAuth 2.1 + PKCE for desktop and mobile | Authorization code with PKCE, short-lived access tokens, rotating refresh tokens, per-device sessions |
| Composite guard | One request guard resolves session, PAT or host token into a `Principal`, because the framework can't combine guards on one route (#463) |
| AI Gateway keys | Port as they are (bearer, scoped, expiring, revocable) |
| 2FA | After cutover: TOTP (`totp-rs`), then WebAuthn (`webauthn-rs`) |

Effective permission stays "user capability ∩ token scope", decided by the authorization engine.

### Codex OAuth

`CodexOAuthService` runs OpenAI's device-auth flow against `auth.openai.com`, stores tokens in
`codex_tokens` (encrypted, readable from Rust), refreshes them, reads JWT claims, and calls the
ChatGPT backend's Responses endpoint. The device endpoints are non-standard
(`/api/accounts/deviceauth/usercode` and `/token`), so the `oauth2` crate's device flow doesn't fit;
it is a port of about 300 lines on `reqwest` plus the Responses wire format from `crates/ai`.
OpenAI's Codex CLI is Rust and Apache-2.0, and its `codex-login` crate implements the same flow, but
it is unpublished and tied to a dozen internal crates, so we read it for reference rather than depend
on it.

### Telegram

10.6k lines of domain code plus a 1,000-line service. Port by hand, with `frankenstein` (Bot API
10.5, typed structs, reqwest 0.13, no dispatcher framework) for the API types and client. `teloxide`
is avoided: no release in 16 months, and it pulls reqwest 0.12 and sqlx 0.8. The 5,146-line
`TelegramWebhookPipeline` is split by stage (verify, receipt, batch, route, deliver) during the
port; its behaviour is pinned first by recorded webhook fixtures (update JSON in, expected Bot API
calls out) that the PHP app produces. Mini App `initData` verification is an HMAC-SHA256 check
(`hmac`, `sha2`).

### Channel adapters

Owner decision 5. Today Telegram is app-owned PHP and the other platforms come through the vendored
Chatogrator package (12.4k lines). The rewrite replaces both with one modular system:

- **`crates/channels` (framework-free):** an `Adapter` trait with three parts.
  - Inbound: verify the request (signature, secret token or JWT, per platform), parse it into
    normalised events (message, edit, reaction, command, button action, member change), and give an
    idempotency key.
  - Outbound: send, edit and delete messages, typing indicators, files, and **approval cards** with
    buttons, rendered from one platform-neutral card model with graceful fallback to text.
  - Capabilities: what the platform supports (threads, edits, buttons, streaming drafts, files),
    so the core never branches on platform names.
- **Adapters as modules,** each behind a Cargo feature: Telegram first (with the Mini App), then Slack,
  Discord, Microsoft Teams and Google Chat; GitHub and Linear as event sources. Each adapter has
  recorded webhook fixtures and request snapshots, and a live test behind an env var.
- **The app side** owns what the platform must not: linking platform users to workspace members,
  routing to agents and threads, untrusted-content labels for non-members, delivery receipts and
  retries through the queue, and approval answers through the same policy engine as the web.
- External channels become **connections** that produce **events** (pillar 9), so routines can
  trigger on them.

### VFS

32k lines and the most behaviour-sensitive part: agents and evals depend on exact output.

- **`crates/vfs-shell` (framework-free):** lexer, pipes, redirections, paging cursors, budgets, and
  the `awk`, `sed`, `jq`, `diff` and `printf` engines. Port by hand from the PHP parsers. An existing
  Rust jq (`jaq`) is tempting, but output must match the PHP engine exactly, except the vectors
  marked `expected_fix`, so we only adopt it if it passes the golden cases unchanged. The parser and
  executor are built for the full bash-like grammar from the start (GIN-2799, see
  [Tier without a computer](#tier-without-a-computer)), not for PHP's smaller grammar.
- **Golden cases first:** before porting, turn the 24 VFS feature test files (11.2k lines) into
  language-neutral cases (`command + fixture → stdout, stderr, exit code, events`) that the PHP app
  produces and both implementations run, as the authorization vectors do. Rust output must match PHP
  exactly, **except vectors marked `expected_fix`** (GIN-2798): those encode defects found in the
  [2026-11 VFS audit](../architecture/vfs-agent-friendliness-audit-2026-11.md) (truncated-read
  write-back, exception-only exit codes, newlines not separating commands, multi-argument `rm`, and
  others), and Rust produces the fixed output recorded in the vector instead of porting the bug.
- **Mounts in the app:** the 13 built-in mounts call the same domain services as the API, through the
  authorization engine and the on-behalf-of intersection. The mount registry stays the extension
  point for connector, skill and app mounts.
- **Tool schemas:** snapshot every tool's JSON schema and guide text from PHP; the Rust tools must
  emit the same, because prompts and evals depend on them.

### Tier without a computer

Owner decision, 2026-12-02 (epic GIN-2797). Design: [computerless-tier.md](computerless-tier.md).

Agents without a computer get VFS plus mruby Code Mode as their full workspace, and the rewrite builds
the pieces that make that real: the shell grows to a full bash-like grammar so the VFS emulates a
computer as fully as we can in Rust, and every write still lands as one governed change set through a
copy-on-write overlay.

| Piece | Ticket | Where | When |
|---|---|---|---|
| `expected_fix` exemptions in the golden cases | GIN-2798 | `tests/conformance/vfs-shell/` | Now, before the shell port reaches those paths |
| Full shell grammar (variables, control flow, functions, substitution, heredocs) | GIN-2799 | `crates/vfs-shell` | R4 |
| Copy-on-write overlay, one change set per run | GIN-2800 | app (VFS) | Starts in R4; committing into change sets lands with R5 |
| Text projections for PDF, Office files and images | GIN-2801 | `crates/doc-worker` (sandboxed child process) | R4 |
| `sql` and `app.sql` on DataFusion | GIN-2802 | `crates/sql` | After cutover |
| `app.render.*`: Typst PDF, XLSX, charts, DOCX | GIN-2803 | `crates/doc-worker` | After cutover |
| Durable routine steps, `app.state`, `job` profile | GIN-2804 | app (routines) | After cutover |
| Missing mounts (`/issues`, `/connections`, `/artifacts`, `/skills`, `/scratch`, `/repos`) | GIN-2805 | app (VFS) | `/issues` in R5; the rest after cutover |
| Guarded web fetch, optional stateless render sidecar | GIN-2806 | `crates/net`, `crates/web` | Fetch in R6; sidecar after cutover |
| WASI programs over the overlay (spike) | GIN-2807 | spike | After cutover |
| Agent ergonomics: shell session and layout, git-style change sets, `/bin` tools, writable files, `sudo` approvals, process model on routines, `curl` and `mail`, `ruby -e`, familiar utility names | GIN-2808 to GIN-2816 | `crates/vfs-shell`, app | Session state in R4; the rest after cutover |
| Real-life scenario commands: `llm`, audio and vision, parallel batches with batch approval, templating and PDF forms, XLSX editing on IronCalc, connections and events as SQL tables, claims, dry runs and snapshots, Belgian business utilities, redline, `artifact` | GIN-2818 to GIN-2828 | `crates/vfs-shell`, `crates/doc-worker`, `crates/sql`, app | After cutover |

Rules that hold across all of it: no host process execution; parsers of untrusted files never run in
the server process; mruby stays the only Code Mode scripting runtime; SQL runs on DataFusion, not
DuckDB, so self-host stays one binary.

### Governance, carried by the vectors

PR #11 made the authorization engine a pure function (facts in, `allow`, `deny` or
`approval_required` with a stable reason code out) and pinned it with 197 language-neutral cases
(`opencompany.authz.vectors/v1`).

- `crates/authz` is a framework-free port of `PolicyEngine`, `Capabilities`, `ActionClassifier`
  and `PresetGates`. Its test runner reads `tests/conformance/authorization/*.json` unchanged and
  compares `effect` and `reason` only, exactly as the PHP runner does.
- The second PHP check (every action has a vector) is ported too, so a new action can't ship
  without one.
- `policyHash()` and `VERSION` are ported, so the ledger records which rule version decided.
- The facts loader, the hash-chained ledger and `AuthorizationScopes` (query-shaped rules for lists
  and search) live in the app. The PHP test that checks the list queries agree with the engine across
  a matrix of actors is ported as is.
- This is the first milestone that can start, because it needs no framework at all.
- If the Bowerbird Engine later shares this crate (GIN-2056), it moves to an Apache-2.0 path notice
  by owner decision; until then it is AGPL like the rest of the app.

## Strategy

### Full rewrite with one cutover versus a strangler

| | Contract-first rewrite, one cutover (recommended) | Strangler: Rust takes route groups behind `/api/v1` |
|---|---|---|
| Fit with "no users yet" | Good: nothing in production to protect | Its main benefit, safe production migration, is unused |
| Sessions and auth | One system | PHP and Rust sessions are incompatible (JSON vs PHP serialize, different auth key): needs a bridge or tokens everywhere |
| Queue | One system | PHP jobs can't be dispatched to Rust workers (#424); two queues on one database |
| Agent runtime | Ported as a whole | Cuts across every domain: tools touch Tables, Docs, VFS, Telegram, approvals. Splitting it means calls across languages |
| Governance | One engine | Two engines kept equal by the vectors for the whole migration |
| Double work | PHP frozen to fixes; new features built once in Rust | Every new feature lands in whichever side owns the route group, often both |
| Risk at the end | One big switch, but with no users and a rehearsed rollback | Many small switches, each with bridge code |
| Product visible earlier | SPA and `oc` against the spec while the backend is ported | Same |

**Recommendation: the rewrite.** It is what the owner asked for, and on these facts it is also the
cheaper path. The strangler's good parts are kept: the contract is the seam, the vectors and golden
cases are the oracle, the PHP app stays runnable as the reference until cutover, and the Rust app
takes over the same database so a rollback is a redeploy.

### How the SPA work fits

Another session is planning the Vue SPA (GIN-1757). The API contract is the seam:

1. **R0 writes `/api/v1` spec-first**, starting with what the SPA's first screens need (shell,
   chats, Home, run activity, approvals), and the stream protocol. The SPA session and this plan
   review the spec together.
2. **The SPA builds against the spec** with a mock server generated from it until the Rust slice
   exists, then against the Rust backend in development.
3. **PHP does not implement `/api/v1`.** Building it twice would be wasted. This is the one
   coordination point with the SPA plan: if the SPA must ship to users before the Rust backend is
   ready, that changes the order, and the owner decides.
4. **The milestone order below follows the SPA's order**, so it is never blocked for long: humans
   chatting first, then agents answering, then objects.
5. **The cutover needs the SPA at daily-use parity**, because Inertia is not ported.

The generated TypeScript client and the `oc-api` Rust client come from the same document, so the
SPA, `oc` and the contract tests all exercise one contract.

### Where the code lives

**This repository, in `next/`, as its own Cargo workspace.** At the cutover, `next/` moves to the
root and the PHP app is deleted (tagged `archive/php-final` first).

```
next/
  Cargo.toml            workspace; laravel-rust = "=0.1.4"; no shared build-dir
  apps/avok/            the Laravel for Rust app ([lib] name = "app")
    src/routes/ src/http/handlers/ src/http/middleware/ src/models/ src/domains/
    src/config/ src/console/ database/migrations/ tests/
  crates/authz/         policy engine; runs tests/conformance/authorization unchanged
  crates/ai/            wire formats, streaming, embeddings, rerank, usage
  crates/vfs-shell/     lexer, parser and executor for the bash-like grammar, awk, sed, jq, diff,
                        printf, budgets
  crates/net/           SSRF-safe HTTP client
  crates/stream/        event envelope and stream protocol types
  crates/doc-worker/    sandboxed child process: text extraction (R4), rendering (after cutover)
  crates/sql/           DataFusion over permitted Tables and tabular files (after cutover)
  api/openapi.yaml      the /api/v1 contract (also consumed by the SPA and oc)
```

- **Why not in place:** the PHP and Rust layouts both claim `database/migrations`,
  `resources/views` and `public/build`.
- **Why not a new repository:** the docs, vectors, golden cases, issues, licence notices and history
  live here, and the contract tests need both apps side by side. The Avok rename (repository, org,
  binary) stays its own task; it can be timed with the cutover.
- **Framework-free crates** keep domain logic away from framework churn and compile and test fast.
  They are built with the app in CI as well, because of `arbitrary_precision`.
- **Licensing:** everything in `next/` is AGPL-3.0-only, like the app. Candidates for Apache-2.0
  path notices, only by owner decision: `crates/stream` (clients need the protocol) and
  `crates/authz` (if shared with the Bowerbird Engine). The `.ocarchive` spec is already planned as
  Apache-2.0.
- **The `oc` CLI** stays in the separate Apache-2.0 `opencompany-cli` repository. The server never
  depends on `oc` crates and `oc` never depends on server crates: the OpenAPI document and the stream
  protocol are the only shared artifacts. The crates shared with Bowerbird's client track are
  client-side and unaffected.
- **The mruby engine** stays in its own Apache-2.0 repository; we depend on its library target.

## Phased plan

Effort is in agent sessions (one focused session is a few hours). "Parallel" lists work that
different sessions can do at the same time.

| Milestone | Scope | Exit criteria | Sessions | Parallel |
|---|---|---|---:|---|
| **R0 · Contract and skeleton** | `/api/v1` OpenAPI for the SPA's first screens; stream protocol spec; contract test runner; `next/` workspace with the pin; config; baseline migration and its takeover tests; workspace-scope helper and its CI check; CI on Jog; `dev` integration; tool-schema, provider-stream and Telegram fixtures recorded from PHP; VFS golden cases | Spec reviewed with the SPA session; `next/` builds and tests on Jog; baseline adopts a copy of the current schema; fixtures and golden cases committed | 8–10 | Spec · skeleton and CI · fixtures and golden cases |
| **R1 · Platform** | `crates/authz` passing all 197 vectors; ledger; auth (sessions, PATs, host tokens, device flow, composite guard); workspaces, members, invitations, roles; event log; realtime gateway (SSE and WebSocket, cursors, resume); vault and credential broker | Vectors green; a signed-in SPA receives live events; `oc login` works against Rust | 12–16 | authz (can start before R0 ends) · auth · realtime |
| **R2 · Messenger core** | Channels, DMs, threads, messages, reactions, pins, attachments into one Files store, notifications, search, presence and typing, Home feed basics | The SPA runs human-to-human chat on Rust | 8–10 | Channels and messages · files · search and Home |
| **R3 · AI runtime** | `crates/ai` (five formats, streaming, caching, usage and cost, embeddings, rerank); catalog as data; Codex OAuth; AI Gateway with streaming; tool trait and loop; run control plane (runs, leases, heartbeats, reconcile, idempotent executor, approvals wrapping, delegation guard); prompt frame, memory, compaction | An agent answers in a DM with streaming, tool calls and an approval card; recorded fixtures pass for all five formats; Codex sign-in works | 18–24 | crates/ai · run control plane · memory |
| **R4 · VFS, tools and Code Mode** | `crates/vfs-shell` with the full bash-like grammar and persistent session state (GIN-2799, GIN-2808); copy-on-write overlay (GIN-2800); text projections in the sandboxed `crates/doc-worker` (GIN-2801); mounts; 153 tools (many become thin wrappers over VFS and domain services); tool schemas identical to the snapshots; mruby host on the engine's library target | VFS golden cases green (`expected_fix` vectors with the fixed output) plus the new grammar vectors; schema snapshots green; mruby security tests pass; Code Mode and VFS live evals match or beat PHP's results | 28–38 | Shell engines · mounts · tool families · Code Mode |
| **R5 · Work objects and routines** | Tables, Lists folded into Issues, Docs (versions, comments, sharing, optimistic concurrency), calendar and ICS, routines and the scheduler, change records and "revert this run", trash and purge | Ported feature scenarios green; routines tick and run; revert works | 12–16 | Tables · Docs · routines · calendar |
| **R6 · Edges** | Telegram and Mini App; web search and fetch; MCP client on `rmcp` with pinned tool definitions; one SSRF-safe HTTP client; SMTP transport | Telegram fixtures green and a live bot works end to end; MCP servers connect with SSRF tests passing | 10–14 | Telegram · MCP and SSRF · web |
| **R7 · Parity and cutover** | Full contract suite; eval reruns; data takeover rehearsal; Docker image and compose for self-host; docs (`CURRENT_STATE`, README); move `next/` to root, delete PHP | All gates in [Cutover](#cutover) green | 5–8 | Image and self-host · docs · rehearsal |
| **Total** | | | **101–136** | |

At four to six sessions in parallel, plus review, CI and the owner's reading time, that is about
**7 to 10 weeks**. The critical path is R0 → R1 → R3 → R4 → R7; R2, R5 and R6 fill the parallel
lanes. Estimates are relative to Ginger's first Laravel for Rust ports and are uncertain by a
factor of about 1.5 either way.

### After cutover: the rest of the tier without a computer

These build on the Rust backend once it is live, and are not cutover gates: `sql` on DataFusion
(GIN-2802), `app.render.*` (GIN-2803), durable routine steps and `app.state` (GIN-2804), the mounts
other than `/issues` (GIN-2805), the render sidecar (GIN-2806), the WASI spike (GIN-2807) and the agent
ergonomics layer apart from session state (GIN-2809 to GIN-2816) and the real-life scenario commands
(GIN-2818 to GIN-2828). Order and scope are in
[computerless-tier.md](computerless-tier.md#order-of-work).

### What is deliberately left out

- Inertia pages, Breeze screens, Telescope, Wayfinder: replaced or dropped.
- The vendored Chatogrator package: replaced by our own adapters in `crates/channels`.
- SQLite support: PostgreSQL only.
- Legacy compatibility code, as the nuclear decisions already allow.

## Contract and tests

PHP has no `/api/v1`, so HTTP contract tests can only run against Rust. Behaviour parity comes from
four layers instead:

| Layer | What | Runs against |
|---|---|---|
| 1. Language-neutral vectors | The 197 authorization cases (exist); VFS golden cases (PHP's output, except vectors marked `expected_fix`, GIN-2798) and vectors for the new shell grammar (GIN-2799); tool-schema snapshots; provider stream fixtures; Telegram webhook fixtures | PHP (produces and checks them) and Rust |
| 2. Contract tests | Every `/api/v1` response validated against the OpenAPI document; scenario tests written once against the generated TypeScript client, so the SPA team can reuse them | The Rust binary in CI |
| 3. Ported scenarios | Each domain's pull request maps its PHP test methods (1,331 in total) to Rust tests or to "dropped, because …". Scenarios, not line-by-line ports | Rust (`#[laravel::test]`, PostgreSQL copies) |
| 4. Live evals | The Code Mode GLM evals (6/6 on PHP) and VFS evals | Rust, compared with PHP's last results |

Test harness rules from the earlier ports apply: a per-checkout test database base name ending in
`_test`, scratch databases for commit-time and race tests, and the `sync` queue only in unit tests.

## Data and schema

There are no users, but the schema is good: archive-ready string IDs, content-hashed files,
append-only events. The Rust app keeps the same tables and columns.

- **One baseline migration** with a strict three-way check, as Ginger's earlier ports do:
  - empty database: create the full schema (tests, new installs);
  - exactly the current PHP schema and migration rows (the squashed baseline plus the 12 later
    migrations, with the expected tables, columns, indexes, triggers and extensions): create only
    the new tables and record itself;
  - anything else: refuse before recording anything.
- **New tables beside PHP's:** `web_sessions`, the framework's cache and queue tables, and the token
  table. PHP's `sessions`, `cache`, `jobs`, `failed_jobs` and Telescope tables stay untouched until
  the rollback window closes, then a reviewed migration drops them.
- **No schema dump in `next/`.** The PHP `database/schema/*.sql` files are deleted at cutover.
- **Encrypted data carries over** (see the mapping table). The same `APP_KEY` and `VAULT_KEY` are used.
- **Schema changes during the port** are forward migrations in Rust only; PHP gets none, because
  it is frozen. If a fix in PHP needs a column, it goes into both, which should be rare.
- **The `.ocarchive` round-trip test** (data sovereignty) is planned for Phase 2; building the
  exporter and importer in Rust fits naturally after cutover.

## Deploy and self-host

GIN-2057's end state is "one Rust binary plus Postgres". The rewrite gets there:

| Today | After |
|---|---|
| FrankenPHP image with supervisord: Octane, Reverb, queue workers, scheduler | One binary: `avok serve` runs HTTP, the realtime gateway, N queue workers and the scheduler in one process; `avok queue:work` and `avok schedule:work` remain for larger installs |
| Separate `ruby-engine` binary | The same binary re-executes itself as the sandboxed guest (or the engine binary beside it, at first) |
| Node at runtime for Mermaid and `rsvg-convert` for SVG | Mermaid client-side; `resvg` in-process |
| Compose: app + `pgvector/pgvector:pg18` | Compose: `avok` + `pgvector/pgvector:pg18`; no other service |

`avok serve` running workers and the scheduler in-process is our own command on top of the
framework's queue worker and scheduler; checking that the framework allows it cleanly is an R0 task.
The image is a slim Debian or distroless base with the binary, `public/` (the SPA build) and any
views. Memory and start-up time drop sharply; that is a side benefit, not the reason.

## CI on Jog

Owner decision 3: the repository is public, so CI uses **GitHub-hosted runners** (free for public
repositories), not Jog. This is a deliberate exception to the ginger-dev default for this repository.

- `ubuntu-24.04` for every job; actions pinned by SHA with a version comment;
  `Swatinem/rust-cache` keyed on `Cargo.lock`.
- Jobs: `fmt` and `clippy -D warnings`; `cargo test` with a `pgvector/pgvector` service; the
  vectors and golden cases; contract tests against the built binary; the SPA build; a copy-only
  image built from the CI binary (BuildKit on Jog starts cold, so `cargo build` inside the Dockerfile
  is always slow).
- Expected times for a workspace this size: about 4 to 7 minutes warm, 12 to 18 minutes cold. Today
  it is about 3 minutes. Cost per run rises severalfold, still small in absolute terms.
- Keep the PHP CI green but minimal until cutover (it guards the frozen app and produces the
  fixtures). It is deleted with the PHP code.
- Live provider tests (GLM through Z.ai) and Playwright visual checks run in a separate workflow:
  on demand, nightly, and required before merging AI-runtime or UI-affecting work. Secrets reach it
  only on `main` and on manual dispatch, never on pull requests from forks.

## ROADMAP impact

| Item | Change |
|---|---|
| Phase 0 security and authorization | Continues in PHP only while it protects running code; new rules land as vectors first, then in `crates/authz` |
| Phase 0 nuclear cleanup leftovers | Done by not porting (Lists fold into Issues in R5; behaviour-mode remnants and Telescope are not ported) |
| Phase 0 `oc` groundwork (device flow, token types, OpenAPI) | Built in Rust in R0 and R1 |
| **Phase 1 backend** (routines from chat, MCP rebuild, Drive mount, Artifacts v1, object downloads) | **Pauses during R0–R6.** The MCP rebuild happens in R6 on `rmcp` instead of `laravel/mcp`. Drive and Artifacts v1 are built in Rust after R5, before or after cutover |
| Phase 1 SPA (GIN-1757) | Continues, against the spec |
| Phase 1 `oc` v0 | Continues in `opencompany-cli`, against the spec and the Rust backend |
| GIN-2057 | Its client stack stands. Its backend section ("strangler on Loco/Axum, CRUD last or never") is replaced by this plan |
| Avok rename | Unchanged; can be timed with the cutover |

**Does Phase 1 pause?** Its backend does, for roughly two months; its frontend and CLI do not. The
Phase 1 exit criterion ("a team does a full day's work from chat alone, including Drive files")
moves out by about the length of the rewrite.

## Cutover

Gates, all required (the earlier gate "another Ginger app has finished its production rollback
window" was dropped by owner decision 1):

1. Contract suite, vectors, golden cases and fixtures green on Rust.
2. Code Mode and VFS evals at least as good as PHP's last run.
3. The SPA covers daily use (chat, Home, approvals, runs, the objects that exist today).
4. Takeover rehearsed on a copy of every existing database (owner's dev and demo workspaces):
   Rust takes over, real use for a day, then the PHP image runs on the same copy unchanged.
5. At least one framework pin raise has been done in `next/` (so we know the upgrade path works).

Rollback during the window: redeploy the PHP image; the database is unchanged except for new tables
PHP ignores. After the window, a reviewed PR drops the PHP-only tables.

## Risks

| Risk | Likelihood | Mitigation |
|---|---|---|
| **Framework churn.** 0.x, three days old, five releases in three days; most commits by an AI agent account; APIs may break | High | Exact pin; raise only in its own PR with the full suite; domain logic in framework-free crates; read `UPGRADE.md` each time |
| **Missing modules** (Sanctum, OpenAPI, global scopes, soft deletes, SMTP, production WebSockets, 2FA) | Certain | All planned for above; each is small except the token and OAuth work |
| **`arbitrary_precision` breaks JSON parsing** in our LLM, MCP or Telegram code | Medium | Test all JSON paths under the app's feature set; recorded fixtures per provider; watch #461 |
| **AI ecosystem gaps.** No `laravel/ai` equivalent; provider APIs change often | Medium | Own thin wire formats with recorded fixtures; the catalog stays data |
| **VFS behaviour drift** (awk, sed, jq output differs) | Medium | Golden cases from PHP before porting, with audited defects marked `expected_fix` so bugs are fixed rather than ported (GIN-2798); evals before cutover |
| **Shell grammar growth** (GIN-2799). A bash-like grammar is a large surface: more code to get right, more ways to run away, and a bigger R4 on the critical path | High | Owner decision: worth it. Use a proven parser (`brush-parser`) and keep our own executor; hard budgets on steps, wall time, output, loops and recursion; no host exec; vectors from real bash; review R4 size after the grammar lands and move ergonomics work after cutover if it slips |
| **Workspace scoping without global scopes** (a missed filter is a cross-workspace leak) | Medium | One scope helper, a CI check over all queries on workspace tables, and the authorization feature scenarios ported first |
| **Momentum.** Two months with no new backend features; the product looks still | High | SPA and `oc` keep shipping visible progress; new backend features start in Rust the moment their base exists (Drive after R5) |
| **Scope creep** ("while we're at it") | High | Port behaviour as it is, except where the direction already deletes something; redesigns go to issues |
| **Estimate wrong** | Medium | Review after R1 and after R3: if R3 runs over 1.5×, re-plan before R4 |
| **Spatie-style package pins** (`=0.1.0`) | Low | We need none of them; vendor if one becomes necessary |

## Go or wait

| Milestone | Call | Why |
|---|---|---|
| R0 Contract and skeleton | **Go now** | No production impact; the spec is needed by the SPA and `oc` anyway |
| `crates/authz` | **Go now** | Framework-free, fully specified by the vectors |
| R1 to R6 | **Go now**, as parallel as dependencies allow | Everything needed is in 0.1.4 or small and known; churn is contained by the pin |
| R7 Cutover | **Go when the gates are green** | The five gates above; mainly the SPA's parity |

If the framework stalls (no release in three months, or a breaking change we can't absorb), the
same plan works on plain Axum: the framework-free crates, the contract and the fixtures carry over,
and only the app layer changes.

## Rust crates we would use

Checked on crates.io and GitHub on 2026-12-02. One rule across the list: **one `reqwest` (0.13) and
one `sqlx` (0.9) in the tree.** That rules out crates still on reqwest 0.12 or sqlx 0.8 (`teloxide`,
`reqwest-eventsource`, several Anthropic clients, `sqlxmq`, `underway`).

| Need | Choice | Version | Verdict |
|---|---|---|---|
| Framework | `laravel-rust` | =0.1.4 | Use, pinned exactly |
| LLM wire formats | own `crates/ai` on `reqwest` + `sse-stream` | 0.13 / 0.3 | Port |
| OpenAI request and response types (client and gateway) | `async-openai` (types only) | 0.43 | Use |
| Provider edge cases, cross-check in tests | `genai` | 0.7 | Reference |
| Agent framework | `rig` | 0.47 | Avoid: its loop can't host our governance |
| MCP client (and later server) | `rmcp` (official) | 3.12 | Use |
| mruby | `bowerbird-ruby-engine` library target; later `wasmtime` spike | 0.1 / 51 | Use our engine |
| pgvector | `pgvector` with the `sqlx` feature | 0.4 | Use |
| Full text, trigram | raw sqlx | 0.9 | Use; no `tantivy` (a second store fights backups and `.ocarchive`) |
| Realtime | framework SSE, Axum `ws`, `sqlx::PgListener` | | Port the gateway (about 1k lines) |
| OAuth client (connections, OIDC) | `oauth2`, `openidconnect` with our HTTP client | 5 / 4 | Use |
| OAuth device flow and token server | none maintained (`oxide-auth` is stale) | | Port (three endpoints plus tables) |
| PATs, host tokens | `sha2`, `subtle` | | Port (about 100 lines) |
| Passwords, encryption | framework built-ins (PHP-compatible, tested against PHP fixtures) | | Use |
| 2FA, passkeys, JWT | `totp-rs`, `webauthn-rs`, `jsonwebtoken` | 6 / 0.6 / 12 | Use when in scope |
| Telegram | `frankenstein` | 0.54 | Use; Mini App HMAC ported (about 40 lines) |
| OpenAPI | spec-first YAML (OAS 3.1); `typify` for types; `oas3` + `jsonschema` for contract tests | 0.10 / 0.22 / 0.64 | Use; `utoipa` only for code-first extras |
| SSRF-safe HTTP | `reqwest` + `hickory-resolver` + `ipnet` | 0.13 / 0.26 / 2 | Port the guard (about 150 lines); review `reqwest-ssrf-guard` |
| SVG and charts | `resvg` | | Use |
| Documents: extraction and rendering | `calamine`, a PDF text crate or pdfium, `docx-rs`, `htmd`, `image`, `typst`, `rust_xlsxwriter` | | Use, only inside the sandboxed `crates/doc-worker` (GIN-2801, GIN-2803) |
| SQL over Tables and files | `datafusion` | | Use, after cutover (GIN-2802); not DuckDB |
| Shell grammar | `brush-parser` | | Evaluate for GIN-2799; the executor stays ours |
| Queue fallback | `apalis` with `apalis-postgres` | 1.3 | Only if the framework queue falls short |

## Execution

How the rewrite runs (owner decisions 1 and 6):

- **One orchestrator session** owns the order, reviews and merges every pull request once it is
  green, and keeps Linear current. Each work package is one Linear issue under the epic, one worker,
  one worktree and one pull request.
- **Workers:** Codex `gpt-6.2-sol` for most packages (high or xhigh reasoning for the runtime, VFS
  and authorization). `omp` with GLM 5.4 takes well-bounded packages first; its pull requests get the
  same review, and it gets more work only if its quality holds up.
- **Shared rules for every worker** live in the worker preamble (kept outside the repository with
  the other orchestration briefs) and in `next/AGENTS.md` once R0 lands: the pin, the layout, the
  workspace-scope rule, comment style from `AGENTS.md`, tests first, no PHP changes except fixture
  recording.
- **Waves:**
  1. Framework-free crates and the skeleton, in parallel: `next/` app skeleton and CI, `crates/authz`,
     `crates/ai`, `crates/vfs-shell` with its golden cases, `crates/net` (SSRF-safe client),
     `crates/calendar`, and a library target in the mruby engine.
  2. Once the skeleton is on `main`: auth and workspaces, the realtime stream, messenger core, run
     control plane and tool loop, memory, `crates/channels` with Telegram, MCP, Codex and the AI
     Gateway.
  3. VFS mounts and the 153 tools by family, work objects, routines, the other channel adapters,
     every `/api/v1` area of the SPA spec.
  4. Parity: the SPA's backend-neutral conformance suite and Playwright checks against Rust, live
     evals, the self-host image, then the cutover that deletes PHP.
- **Relationship with the SPA port (GIN-1757):** its `/api/v1` OpenAPI files in `api/openapi/` are the
  contract both backends implement. Its PHP v1 controllers serve as the reference implementation until
  cutover, and its backend-neutral conformance suite runs against Rust too. Realtime: the SPA's
  transport adapter gains the OpenCompany stream (GIN-1755), which the Rust backend serves; the Pusher
  path is not ported.

## Docs to change after approval

Approved on 2026-12-02; these edits follow in their own pull request:

- `docs/PRODUCT_DIRECTION.md`, pillar 4: "Later, a Rust backend gradually replaces PHP … no
  big-bang rewrite" becomes the contract-first rewrite on Laravel for Rust.
- `docs/architecture/technology-decisions.md`: the stack table (`laravel/ai`, Laravel queues and
  Reverb become `crates/ai`, the framework's queue and our own stream gateway).
- `docs/architecture/api-first-client-split.md` §6 "Backend, later".
- `docs/ROADMAP.md`: the Phase 1 backend pause and the R0–R7 track.
- `AGENTS.md`: stack, local commands and conventions for `next/` (at R0).
- `docs/CURRENT_STATE.md`: at cutover.

## Sources

- Laravel for Rust 0.1.4 sources and bundled guides in `~/.cargo/registry/src/*/laravel-rust-*0.1.4/`;
  [docs](https://laravel.com/rust/docs), [framework](https://github.com/laravel/rust-framework),
  [skeleton](https://github.com/laravel/rust); upstream issues cited by number on
  `laravel/rust-framework`.
- This repository at `c3f99e8`: `app/`, `tests/`, `database/schema/`, `config/`, `routes/`,
  `composer.json`, `Dockerfile`, `docker/`, `.github/workflows/ci.yml`.
- `bowerbird-ruby-engine` sources (`src/isolation.rs`, `src/supervisor.rs`, `native/guest.c`).
- [Product Direction](../PRODUCT_DIRECTION.md), [Current State](../CURRENT_STATE.md),
  [Roadmap](../ROADMAP.md), [API-first client split](../architecture/api-first-client-split.md),
  [Technology decisions](../architecture/technology-decisions.md),
  [Governance model](../architecture/governance-model.md),
  [Computer provider contract](../architecture/computer-provider-contract.md),
  [Connections, events and routines](connections-events-routines.md),
  [Data sovereignty](data-sovereignty.md), [`oc` CLI and hosts](oc-cli-and-hosts.md),
  [Bowerbird boundary](bowerbird-boundary.md).
- Linear GIN-2057 (target stack, 2026-11-09).
