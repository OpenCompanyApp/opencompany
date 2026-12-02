# OpenCompany Current State

Status: Current implementation inventory.
Verified: implementation inventory 2026-11-02; authorization section 2026-11-23. `main` is the only line: on 2026-11-02 the run control
plane, VFS hardening (phases 1–3), mruby Code Mode and the 2026-11 audit fixes landed on `main`, and
all feature branches were merged and deleted (the pre-landing `main` is tagged `archive/main-2026-10-28`,
retired QuickJS is tagged `archive/quickjs`). New work branches from `main`.

This document is the compact product/engineering source of truth. It describes the current checkout, including uncommitted work. It does not claim that a feature is committed to `main`, deployed, configured for every workspace, or live-verified with every external provider.

## Snapshot

| Surface | Current count |
|---|---:|
| Eloquent model files | 57 |
| Database migrations | 113 |
| API controllers | 54 |
| Laravel routes | about 377 total / 269 API (local route list) |
| Vue pages | 40 |
| Vue components | 153 |
| Top-level queue jobs | 11 |
| Test files | 151: 121 Feature, 15 Unit, 14 Browser, 1 opt-in live eval |
| AI providers in the generated catalog | 22 |
| Integration catalog snapshot | 591 integrations / about 41,000 tool definitions |

All migrations run cleanly on the in-memory SQLite test database. The local
development database was empty at verification time, so no claim is made about
an applied local schema; `2026_11_02_000001` adds `workspace_id` to automation
rules and approval requests with a backfill.

## Capability matrix

| Area | Current implementation | Important boundary |
|---|---|---|
| Workspace collaboration | Multi-workspace humans and agents, channels, DMs, messages, threads, reactions, attachments, tasks, lists, tables, calendar, documents, and files; realtime (Reverb) events for chat, tasks, agent status and approvals use private channels authorized by workspace membership (agents by their own workspace) | Channel and message access is decided centrally (`channel.read`/`channel.post`): public channels are open to members, private channels and DMs need membership (no admin override), external bridges need membership or admin; lists use the same rule as a query. Tasks, lists, tables, calendar and files have workspace scoping and the viewer write guard but no per-resource ACL yet |
| Agent execution | Durable `Task` plus `AgentRunRecord`, semantic attempts, heartbeat, pause/cancel, stale-run reconciliation, per-agent serialization, guarded tool ledger, and correlated response delivery; an agent cannot terminate the task its own run is executing | One physical queue gives no workload-class latency isolation; run events still live in task JSON, not an append-only event table |
| Multi-agent work | Peer agents as isolated tools; direct subagent calls create peer-owned child task/run records under the per-agent lock; the dependency orchestrator passes upstream outputs to dependents, skips dependents of failed steps and rejects cycles; durable delegation depth/cycle guard on `contact_agent` and subagents using the workspace causality chain; contacting a peer outside the manager chain needs approval by default | Dependency plans remain sequential; no concurrent branch scheduler, full child-run UI, handoff schema, or parent verification of child results |
| AI providers | App-owned provider/model catalog (also owns legacy alias upgrades and context windows), Laravel AI transport, Codex device OAuth, embeddings, prompt-cache policy, one configurable request timeout, and an OpenAI-compatible AI Gateway with per-key rate limits | No automatic cross-provider failover; AI Gateway chat streaming is not implemented. Gateway keys carry operation and model scopes, always expire (default 90, max 365 days), are bound to their creator and revoked rather than deleted; no UI for editing scopes yet |
| Memory | Durable memory files, indexing, embedding cache, pgvector, PostgreSQL full-text search, weighted retrieval, reranking (degrades to hybrid order when Ollama is absent), compaction, and pre-compaction memory flush | Dream consolidation, temporal decay, deduplication across extracted memory logs, and vector-optional writes remain planned; the pgvector CI job is not yet a required check |
| VFS | Permission-aware projections over agents, approvals, routines, channels, docs, files, lists, tables, tasks, tools, and workspace state; Unix-like command specs, pagination, budgets, approvals, and operation events; reachable from Code Mode as `app.vfs.*` | No `/skills`, `/artifacts` or `/memory` mount; not mounted into agent computers (no computers yet) |
| Code Mode | mruby is the only scripting runtime (`code_exec`, `code_*` docs tools, pinned `bowerbird-ruby-engine` v0.1.0-rc.1 run as an OS-contained subprocess); source admission, per-callback permission re-checks, write receipts, targeted repair hints; live GLM 5.1 evals pass 6/6 (`docs/testing/mruby-glm-evals-2026-11-02.md`) | Engine is a release candidate; Lua and QuickJS are removed; legacy Lua automations are disabled until rewritten in Ruby |
| Routines | Automations are replaced by Routines (agent and script kinds, plus app-owned built-ins such as the Telegram digest): `routines:tick` records one `routine.triggered` event per schedule slot and dispatches once per slot with the event's causality chain on the task and run; manual runs start their own chain; notify policies (always, on failure, only when the output changed); instruction/script version counter; durable run control (script runs get exactly one semantic attempt and a source receipt); agent tools and the `/routines` API. A trigger grants no extra permissions | Schedule-only: event, webhook and poll triggers, heartbeats, endpoint routines and multi-step graphs are not built; `mode` is stored but not enforced; `if_new` compares an output hash, not a checkpoint; built-in routines have no run record |
| Integrations and connections | The per-vendor integration package system is deleted. External tools come from remote MCP servers (SSRF guard, no redirects, pinned IPs, response cap, operator allowlist; isolated per workspace). App-owned settings remain for AI providers, Telegram, chat adapters and web search/fetch providers. Baseline Connections model: personal or shared connections, vault-encrypted secrets, per-agent read/act grants, and a per-call credential broker | No deep connectors (Drive, Gmail, Calendar) or generic connectors (rebuilt MCP client, API manifests, inbound webhooks, skills) yet; no Connections UI or OAuth broker; MCP is still registered at boot and filtered per workspace. OpenCompany is not a hosted MCP server |
| Event log | Append-only workspace event log with the standard envelope (type, source, subject, actor, idempotency key, untrusted payload) and causality chain/depth; tasks and runs carry causality; delegation records `agent.delegated` events and uses the shared depth limit (`EVENTS_MAX_DEPTH`) | Few producers yet; no activity feed, trigger matching, dead-letter queue, retention or migration of the older per-feature event tables |
| External chat | Telegram has the deepest app-owned runtime: durable receipts/delivery, operations, commands, topics/lanes, approvals, Mini App, media, and digests; messages from non-members are labelled as untrusted content for agents | Slack, Discord, Teams, and other adapters are not Telegram-equivalent product surfaces; Telegram approval cards still show buttons to users who cannot approve (the server refuses) |
| Documents | Hierarchy, versions, comments, attachments, content search, semantic search, and publish fields; delete moves a document (and a folder's subtree) to trash and out of search, restore brings back that cascade, purge is separate; optimistic concurrency for document edits (the API and VFS share a persisted revision token that advances on format and metadata changes as well as content edits; a stale v1 precondition gets 412 with the current document) | Document sharing rows are enforced for humans across list, show, search, create, edit, move, trash, comments, versions and attachments (no admin override); attachments use private storage and authorized downloads; public sharing, publish controls, starring, templates, and bulk operations are incomplete. **Storage format is mixed:** the web editor saves HTML (`content_format = html`) while agents and the VFS read and write Markdown, so one document can hold either; the format decision belongs to the work-apps UI design |
| Workspace trash | Files, table definitions and routine definitions move to trash from HTTP and agent tools. The file API and VFS share trash batches, and table rows, views and columns survive a restore. Trashed routines leave the scheduler and restore without replaying missed ticks. The versioned API and SPA list and restore workspace trash. Personal purge is immediate. Team and Company purge returns a Work approval that replays as the original requester after a human decision. Each transition records a workspace event, and completed purge is recorded in the authorization ledger. The daily sweep purges Personal trash after 30 days and flags expired Team and Company trash for review | Company still uses one approver. Moving a live item to trash in Company returns `403 approval_required` through direct HTTP |
| Approvals and governance | Agent/tool approval wrapping, Telegram/Mini App/chat/in-app response paths, workspace-owned approval records, `approver` role (admins and approvers resolve; no self-approval; agents never resolve, and an agent-supplied amount can no longer waive approval), atomic resolution, full permission-chain re-check before execution, VFS replay context. Governance by reversibility: every built-in tool has an action class (`ActionClassifier`; MCP and unclassified tools are `external_send`); the workspace preset (`personal`/`team`/`company`, derived from membership when unset, admin-settable via `PATCH /api/v1/workspaces/{workspace}/settings` and audited) picks the default gate per class; reversible edits auto-apply, external, structural and governance actions ask, purges ask in Team; scoped exact-match exceptions (once, run, task, until, always; `always` never covers purge, exposure or structural). Work v1 decides native pinned cards with an optional scope and UTC expiry. It commits the decision, exact-call grant and audit together. PHP tool callers that only know the slug ignore call-pinned grants. Legacy and workspace trash cards accept one-time decisions. Trigger-started runs always ask for external actions, an install-level floor list is always denied. On-behalf-of: runs persist their human principal (requester, routine owner, inherited through delegation); a removed principal denies everything and only an admin principal can drive governance or exposure actions; approvals carry the principal and replay re-checks it. Agent edits to documents, table rows and list items are recorded per run and `POST /api/v1/workspaces/{workspace}/agent-runs/{run}/revert` undoes them unless a human changed the value since | No approver policies, two-approver or admin-approver routing (those gates are plain approval), slider, learned or batched approvals, Governance UI or grants UI; proposals are approvals, not change-set review; bulk-edit thresholds and per-recipient exceptions are not modelled; the core floor (money transfers, credential changes) has no tools to cover yet and self-grant changes are refused inside the tool; on-behalf-of is workspace-level until Spaces exist; taint is not tracked per run |
| Cost visibility | `llm_usage_events`, task token metrics, cache tokens, catalog estimates, OpenRouter reconciliation, and token analytics | No cumulative budget enforcement, lane/workflow budgets, ROI model, or complete LLM FinOps UI |
| Observability | Laravel logs/Telescope, health/debug surfaces, usage ledgers, Telegram operations, run records, queue heartbeat, and VFS operation events | No unified metrics/tracing/alerting platform, Sentry integration, operational SLOs, or full runbooks |
| Deployment | Self-hosted Laravel application in Docker (pinned PHP and mruby engine); migrations squashed on 2026-11-02 into a schema baseline (`database/schema/`, loaded by `artisan migrate` on a fresh database; fresh PostgreSQL installs work again); no phone-home: no telemetry SDKs, no update checks or remote flags, every outbound call site is an allowlisted user- or admin-configured destination, and boot plus every scheduled task make no HTTP request (`tests/Feature/DataSovereignty/NoPhoneHomeTest.php`); archive-ready schema (string IDs on every archived table, content-hashed files, append-only events, versions and change records; `.ocarchive` exporter not built); named rate limits, env-configured trusted proxies, allowlisted Telescope; prepared for a prospective AGPL-3.0-only release with Apache-2.0 only where a path notice says so (today `resources/code-docs/`); historical artifacts retain their shipped BSL or FSL terms | Agent computers, managed cloud, regional residency, Helm, air-gapped packaging, corresponding-source automation, and uptime SLA are strategy, not current code; AGPL publication awaits counsel review |

## HTTP API and authentication

The standalone Vue client in `clients/web` serves all browser screens at `/`.
Workspace deep links use slugs, and bookmarks under the former `/next/` mount
redirect permanently. The browser uses the beta `/api/v1` contract and typed
realtime adapter. The checked-in OpenAPI 3.1 bundle and
[API v1 conventions](architecture/api-v1-conventions.md) define the client
contract. PHP feature tests check route drift and response shapes.

The browser uses same-origin Sanctum session cookies and `X-XSRF-TOKEN`.
Versioned workspace requests resolve the path workspace ID through membership.
Reset and invite mail open the SPA, and signed verification mail completes via
a server route before returning to the SPA. The unversioned application API
has been retired. External webhook receivers, the OpenAI-compatible AI Gateway,
calendar feeds and saved Telegram file links still use their server endpoints.
Device sessions and native bearer authentication are tracked in GIN-1754.

Chat reaction POST ensures one reaction per actor, message, and emoji. An optional idempotency
key replays the original response, and only a committed insertion emits a realtime update.
Chat response cancellation conceals malformed, missing, and out-of-scope
task IDs with 404. Telegram Mini App v1 details and commands resolve exact target IDs in
the signed workspace. Legacy Telegram links still accept their documented prefix shortcuts.

## Authorization

Since 2026-11-23 (GIN-1197) one decision service answers "may X do Y to Z":
`App\Domain\Authorization\Engine\PolicyEngine` is pure (facts in, allow, deny or
approval_required with a stable reason code and trace out); `AuthorizationService` loads the facts,
records security-relevant decisions and maps denials to 404 (cannot see) or 403. Fixed roles: owner
(`workspaces.owner_id`), admin, approver, member and viewer (read-only, enforced for every
state-changing API request). The agent tool gate, agent-to-agent delegation, approval resolution and
agent channel access decide there too, with the on-behalf-of intersection. The rules are pinned by
language-neutral conformance vectors in `tests/conformance/authorization` (run by
`tests/Unit/Authorization/ConformanceVectorsTest.php`), which a later Rust governance crate must
also pass.

Closed on 2026-11-23 with tests (`tests/Feature/Authorization`):

1. Channel membership for channel and message reads and writes, DMs, search, the VFS channel mount
   and `list_channels` (GIN-1198, GIN-1146).
2. Document sharing rows enforced across CRUD, sub-resources and search (GIN-1199).
3. Agent management: create, edit, identity, delete, grants and manager changes are explicit
   capabilities; only admins change grants or managers (GIN-1201).
4. AI Gateway key scopes, required expiry, owner binding and revocation (GIN-1203).
5. Settings danger actions are separate commands with their own capability (data-erasing commands
   are owner-only) and an audit entry; the shared log tail needs a platform operator
   (`PLATFORM_OPERATOR_EMAILS`) (GIN-1149).
6. An append-only, per-workspace hash-chained authorization ledger with redaction and an
   `audit.read` API (GIN-1204).

Closed on 2026-11-02 with tests: workspace scoping of list automation rules (API and agent tools),
direct-message participant validation, the approver role and no-self-approval rule, and
workspace-owned approvals reachable without a channel. Work tasks and approvals linked
to channels inherit `channel.read` in lists, details, relationships, mutations, counts,
activity and search. VFS and task tools use the same scope, including on-behalf-of
access. Work broadcasts tell clients to refresh through the authorized API.

The v1 replay contract keeps task and approval channel authorization on every creation attempt,
including replay. Retryable creates and commands declare `Idempotency-Key` in OpenAPI. Receipts
preserve status and stable headers, fingerprint uploaded bytes and are scoped to actor, workspace,
method and path. Telegram recovery uses a queued operation and a database claim before delivery.

Still open: no members-settings UI for roles (API only); agent document access still uses the VFS
document rules (`AuthorizesVfsDocuments`), not the engine; agent identity and memory documents
are readable by every member; lists, tables, calendar and files have no per-resource ACL
beyond workspace scope; ledger retention pruning is not built; Spaces (pillar 5) replace channel
membership and sharing rows later.

Document and message uploads use dedicated private storage. Existing upload blobs and pointers move in the attachment migration. Signed attachment URLs recheck current issuer access at redemption, and avatar URLs remain public. The Chat and Work API trace projections redact recognized credentials. Workspace S3 and SFTP disks apply egress validation at connection time, with an operator-only private destination allowlist.

## Explicitly not current features

The following are present only as plans, research, or strategy:

- OpenCompany-hosted MCP server and OpenCompany Connect.
- First-class Artifacts/Lab, artifact endpoints, custom domains, and publishing workflow.
- Reusable OpenCompany skills and a skill marketplace.
- General plugin runtime with replaceable memory/sandbox/browser slots.
- Embedded Playwright browser sessions with human takeover.
- Visual workflow programming.
- SSO/SAML, SCIM, custom enterprise roles, compliance reports, SIEM export, and data-residency controls.
- Managed multi-region cloud and a 99.9% SLA.
- Official JavaScript/Python SDKs and device registry.
- Automatic organization-wide learning and autonomous 24/7 work without a trigger, schedule, or queued run.

## Verification boundary

This snapshot used the local checkout, route inventory, application boot, migrations, and focused code/test evidence. External provider credentials, production deployment state, provider uptime, managed hosting, and every adapter's live behavior require separate verification.

Verification on 2026-11-02: the full backend suite passes in parallel against the
real pinned mruby engine (1,011 passed, 9 skipped, 0 failed), PHPStan
level 6 passes against a checked-in baseline, the Vue typecheck and production build
pass, and the live GLM Code Mode evals pass 6/6. The PostgreSQL/pgvector CI job and the
production-image job are defined but have not yet run on GitHub.
