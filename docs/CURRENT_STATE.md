# Current state

What the application does today. The [Product Direction](PRODUCT_DIRECTION.md) says where it goes and the
[Roadmap](ROADMAP.md) says in which order.

OpenCompany is a self-hosted application under active development. There is no hosted Cloud, no desktop or mobile app
and no command-line client yet. The API is in beta and can change.

## Parts

| Part | Where | What |
|---|---|---|
| Server | `apps/avok` | "Avok", written in Rust on Laravel for Rust. It serves the API, the realtime stream and the web client, and runs the queue workers and the scheduler |
| Libraries | `crates` | Policy, AI, VFS shell, SQL, rendering, text extraction, sandbox, MCP, channels, memory, calendar and networking, without the framework |
| Web client | `clients/web` | Vue 3 single-page app |
| API contract | `api/openapi` | OpenAPI for `/api/v1`, and the realtime protocol |
| Storage | PostgreSQL with pgvector | All structured data, search and the queue. Files are on disk or in S3 |

## What works

| Area | Today |
|---|---|
| Accounts | Sign-up, sign-in, password reset, email verification, invitations and several workspaces. Personal access tokens through the API, and device sign-in for apps with an approval page |
| Chat | Direct messages, channels, attachments, reactions, typing and presence, with live updates. Telegram, with a Mini App |
| Agents | Profile, identity files, memory, permissions and a manager. Runs are queued, streamed, retried without repeating a completed change, and can be paused, cancelled or undone ([runtime](architecture/agent-runtime.md)) |
| Work | Tasks, tables, lists, documents with versions and comments, files, and a calendar with feeds |
| Data tools for agents | A governed file system with a shell, SQL, text from PDF and Office files, and PDF, spreadsheet, Word and chart output. Ruby scripts ([VFS and Code Mode](architecture/vfs.md)) |
| Governance | Roles, three presets, approvals, scoped exceptions, two approvers where the Company preset needs them, trash, and an authorization ledger ([what exists](architecture/governance-model.md#what-exists-today)) |
| Routines | Agent and script routines on a schedule or by hand |
| Models | Several providers, local models through Ollama, ChatGPT sign-in for Codex, usage and cost per run, and an OpenAI-compatible gateway with scoped keys |
| Integrations | Remote MCP servers with OAuth and approval of each tool |
| Self-hosting | One container image and PostgreSQL. No account with us and no telemetry ([guide](../README.md#self-hosting-avok)) |

## What is missing

- Home, Spaces, Issues, artifacts, forms and add-on apps.
- Computers for agents, connected hosts, the vault for logins and secure forms.
- Google Drive, mail and calendar connections, webhooks and event triggers.
- Script routines cannot read workspace data. They see only their own context.
- Agents have no web search or web page tool. The settings for providers exist.
- Budgets, the kill switch and the autonomy slider.
- Member roles, the governance preset and access tokens work through the API and have no screen.
- Export of a whole workspace. Tables, files and calendars can be downloaded one by one.

## How it is checked

CI runs formatting, Clippy, the Rust tests on PostgreSQL, a build and start of the container image, the web client's type
checks, unit tests and browser tests, and a check of the API contract. Agent scenarios with a real model are run by hand
([testing](guides/testing.md)).
