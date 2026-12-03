# OpenCompany Current State

Status: Implementation inventory at the Avok cutover (GIN-2889, 2026-12-03).
See [Product Direction](PRODUCT_DIRECTION.md) for product decisions and
[Roadmap](ROADMAP.md) for upcoming work.

## Application and deployment

Avok, in `apps/avok`, is the backend. The root Cargo workspace also contains
framework-free crates for policy, AI, VFS, realtime, channels, memory, networking
and sandboxed document processing. Avok uses Laravel for Rust and PostgreSQL
with pgvector and pg_trgm.

The root Dockerfile packages the Avok binary, the built Vue client and the pinned
mruby guest. Compose runs Avok and PostgreSQL. The Avok container runs migrations
before starting HTTP, queue workers and the scheduler. The standalone SPA is
served at `/` with deep links under `/w/{slug}`. Former `/next/` links redirect to
their new paths with the query string intact. Telegram uses a separate entry
document for its signed Mini App launch.

The baseline supports new installations and verifies the catalog and migration
history before adopting an existing Laravel database. Existing password hashes,
encrypted data and filesystem locations carry over with the original keys.
Avok owns its new session, cache and queue tables. The migration history,
compatibility triggers and old tables remain during the rollback window.
See [Self-hosting Avok](../README.md#self-hosting-avok).

## Capabilities

| Area | Current implementation |
|---|---|
| Identity and API | Same-origin sessions with CSRF, account setup, sign-in, password recovery, email verification, invitations and workspace membership. The beta `/api/v1` contract covers the SPA areas. Workspace URLs in the API take authorized workspace IDs. |
| Collaboration | Workspaces, people, agents, channels, DMs, message history and threads, typing, presence, attachments, reactions, notifications, and Home. The workspace stream uses WebSockets with SSE fallback and cursor replay for durable events. |
| Work objects | Tasks and approvals, lists, tables and records, documents with versions and comments, files, calendar and feeds. Tables, files and routines use workspace trash with restoration and separate purge paths. |
| Governance | Workspace-scoped repositories and a central policy engine with Personal, Team and Company presets. Agent actions pass the on-behalf-of intersection and approval gates. Multi-approver decisions resolve at quorum, or immediately on a rejection. Company requires an approval to trash and two to purge the supported resources. |
| Agent runs | Queued execution, run leases, retry and reconciliation, cancellation, governed calls, usage accounting and streaming replies. OpenCompany owns the provider and model catalog, Codex credentials and OpenAI-compatible gateway. |
| VFS and Code Mode | Governed workspace mounts, a bash-like shell with bounded Unix-style commands, readable documentation and pagination. mruby runs in a sandboxed guest; its callbacks use the guarded VFS overlay. Approved change sets can publish the staged writes. |
| Memory and search | Durable memory indexing and retrieval, with embeddings, pgvector, full-text search, reranking and compaction. |
| Routines and external services | Scheduled and manual runs, mruby routines, Telegram and its Mini App, app-owned integration settings and a guarded MCP client. The event log carries event audiences, idempotency and causality. |
| Self-host and data | The image runs with customer-owned PostgreSQL and storage. Self-host needs no Cloud account and sends no telemetry. Keep database and files backed up together with the original encryption keys. |

The locked designs for flat Spaces and Issues, agent computers, full artifact
and connector surfaces, and round-trippable `.ocarchive` are tracked in the
roadmap. Native clients and connected hosts use the public contract as their
integration boundary.

## Verification

Rust CI checks formatting, Clippy, workspace tests on PostgreSQL and the
self-host image. The SPA workflow checks TypeScript drift, the offline icon
subset, unit tests and the light/dark Playwright suite on Avok with a browser
egress guard. The checked-in [OpenAPI bundle](../api/openapi/dist/openapi.yaml)
and [API v1 conventions](architecture/api-v1-conventions.md) are the contract.
Language-neutral fixtures and Rust integration tests pin behavior and
authorization boundaries. The opt-in Code Mode and VFS scenario catalogs live
with the Avok tests.
