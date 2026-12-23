# OpenCompany repository guide

`AGENTS.md` is canonical. `CLAUDE.md` contains only `@AGENTS.md`.

## Product Direction

- `docs/PRODUCT_DIRECTION.md` is the locked product direction (final, accepted 2026-11-02) and the top documentation authority for what OpenCompany is becoming: "Grok Bot for companies", a messenger-first app with named AI teammates, optional per-agent computers via a `ComputerProvider` contract, the VFS as the governed path to company data, governance as the moat, built-in Tables/Issues/Docs, connections/events/routines (pillar 9, see `docs/planning/connections-events-routines.md`), AGPL self-host plus hosted Cloud, and mruby as the only Code Mode runtime. `docs/ROADMAP.md` must follow it; `docs/CURRENT_STATE.md` still owns implementation truth.
- The product must work fully without an agent computer; never make a computer a hard requirement. A computer never bypasses the VFS for company data.
- API-first: the standalone web client reads and writes through the versioned API and realtime adapters.
- UI structure is locked (`docs/planning/ui-structure-and-agent-editing.md`, accepted): the new client is a Vue 3 + Reka UI single-page app with a token design system, one left rail, Home as the attention page (not "Inbox"), three panes, and flat Spaces. Core primitives are fixed (Threads, Issues, Tables/Records, Docs, Files, Artifacts, Routines, Agents, People); every Space has six tools. Artifacts (Pages and interactive HTML on the MCP Apps bridge, served from a separate cookie-less user-content origin, with mruby `endpoint` logic) are the only code-bearing primitive and never own storage (`docs/planning/artifacts-and-forms.md`). Forms are a view on any Table and submit only through the one governed pipeline. Add-on apps are manifests built only from the primitives and never own storage. Agents edit structured data through change sets (review, apply, revert this run; human edits win).
- The visual style is accepted (`docs/planning/ui-structure-and-agent-editing.md`, section 7; reference mockup `docs/ui/mockups/avok-table-2026-12.html`): quiet and minimal, hairlines instead of cards, colour only for agent changes, selection, status and what needs the user, one main button per view, no emoji as icons. Follow it in both the web and the desktop client.
- Native clients (`docs/planning/native-client.md`, accepted 2026-12-22): the desktop app is a native Rune app, not Electron, and the Vue SPA stays the complete browser client. All native clients share one Rust client core with no UI code. The server stays authoritative; clients hold a disposable cache, and approvals, sends, purges, spend and exposure changes never wait in an offline queue.
- Governance is one policy engine with Personal, Team and Company presets (pillar 5). Presets set defaults only and are never paywalled. Gate actions by reversibility, not by "write": reversible change sets auto-apply, delete goes to a 30-day trash, and purge, external sends, spend and exposure follow the preset table. Always-on invariants (hard-deny floor, on-behalf-of access intersection, an agent never approves, triggers are never consent, audit log) are never relaxed by a preset. Access is Space-level only (no per-doc ACLs); agents join Spaces like teammates. The autonomy slider only writes scoped grants; behaviour modes (autonomous/supervised/strict) are deleted, so do not build on them.
- The Rust `oc` CLI (client and connected-host daemon) is planned for a separate Apache-2.0 repository, `opencompany-cli` (`docs/planning/oc-cli-and-hosts.md`). It uses only the public versioned API and the realtime stream, so never add CLI-only or private endpoints; every capability it needs must be in the OpenAPI spec. Connected hosts connect outbound only and are governed like any other computer: host approval is `exposure_widening`, capabilities are granted per agent, and host tokens are scoped and rotated.
- Data sovereignty (pillar 11, `docs/planning/data-sovereignty.md`) is a product invariant. Every new primitive or app record must be exportable through object downloads and the round-trippable `.ocarchive`, which gets a CI round-trip test when it is built. Self-hosted installs send no telemetry and have no remotely flippable flags or egress switches. Never add phone-home code. Agents can never change backup or mirror destinations or export credentials.
- Do not add per-app integration packages, a visual flow builder, or new Automations; use connections, routines, triggers and the workspace event log.

## Rust workspace

- `apps/avok` is the Laravel application. `crates/*` are framework-free libraries. Use the toolchain pinned in `rust-toolchain.toml`, Rust 1.99 as the minimum, edition 2024, and AGPL-3.0-only. Inherit the workspace package fields and
  lints. Pin Laravel for Rust and its directly imported core crate exactly to 0.5.0 in the workspace.
  Framework upgrades get a dedicated PR, a review of the guide in the crate's `docs/upgrade.md` and
  the full suite. Keep one reqwest 0.13, one rustls 0.23 and one tokio-postgres 0.7, the driver
  inside the framework, and no sqlx. A dependency that two or more crates use goes in
  `[workspace.dependencies]`, and each crate adds the features it needs. Say in the manifest why a
  dependency stays on an older major version. `apps/avok` enables `serde_json/arbitrary_precision` for the
  application graph, and exact decimals in the API depend on it. Test JSON parsing crates with
  their normal features and with that feature.
- `src/app.rs` assembles the application and `src/services.rs` registers its services. Put HTTP
  adapters in `src/http/handlers`, middleware in `src/http/middleware`, domain services in
  `src/domains` and persistence in `src/models`. Routes outside the API go in `src/routes/web.rs`.
  Give each framework section its own `#[config::section]` file in `src/config` and each command its
  own file in `src/console`; the schedule is in `src/console/mod.rs`. The SPA lives in `clients/web`.
  Document module ownership, public contracts, non-trivial functions, and invariants in rustdoc.
  Propagate input-dependent failures and keep secrets out of errors and logs.

## API and workspace scope

- Start from `api/openapi/areas/<area>.yaml` and the API v1 conventions. Each spec area owns its
  `src/routes/api_v1/<area>.rs` and `src/http/handlers/api_v1/<area>/` files. Add one module and one
  entry in the route registry. Use the shared error envelope, cursor metadata, string IDs and
  snake_case wire names. Use `/api/v1/workspaces/{workspace}/...` with the workspace ID from the
  path, authorized before the handler builds a scope.
- Put persistence for each area in `src/models/<area>/`. Area repositories accept an authorized
  `&WorkspaceScope` and return rows or domain results. Handlers and domains call those repositories.
  Keep query builders and persistence execution inside `models/`.
- Declare ownership on the ORM model. Use `ScopedModel<Owner = Direct>` with `WorkspaceOwned` for a
  direct workspace column. For a child, use `ScopedModel<Owner = Through<Parent>>` with
  `OwnedThrough<Parent>` and the non-null foreign key to a directly owned parent's primary key.
  The child predicate uses an owner-filtered parent subquery. The foreign key must exist in the schema.
- `scope.query::<M>()` exposes scoped reads, filtering and pagination. Use scoped `find`, `create`,
  `update` and `delete` for record operations. Scope inserts supply the owner and an explicit key.
  Child inserts lock the matching parent in the insert transaction. Changes cannot assign the key
  or owner. These repository writes skip ORM lifecycle hooks. Domain services own side effects,
  write policy and trash behavior.
- `tests/scope_boundary.rs` permits ORM declarations and typed query expressions in model modules.
  It rejects native constructors, raw drivers, raw SQL and unscoped relation loads in area code.
  Call `WorkspaceScope::create`, `WorkspaceScope::update` and `WorkspaceScope::delete` using
  associated-function syntax in repositories so the audit can distinguish the scope helpers
  from generated model methods. Keep global access in `models/global_tables/`,
  with a reason and a fixed operation for each reviewed table. Migrations and test fixture setup
  may use raw SQL. Copy the two-workspace test pattern in `tests/workspace_scope.rs` for new repositories.
- Laravel repeats a query once when the connection drops outside a transaction, writes included.
  Run a write there only when a second execution has the same effect: an insert with an explicit
  key, a plain set by key, or a delete. Put counters, claims and inserts with a generated key in a
  transaction, which is never repeated.
- Laravel sends String, JSON, vector and ULID parameters without a type, so PostgreSQL infers it.
  Add a cast such as `$1::text` where raw SQL gives no hint, for example in `jsonb_build_object`
  or a lone `$1 IS NULL`.

In `models/workspaces/`, a disk declares its owner through the generated typed column.

```rust
impl ScopedModel for WorkspaceDisk {
    type Owner = Direct;
}
impl WorkspaceOwned for WorkspaceDisk {
    const WORKSPACE: Column<Self, Uuid> = Self::workspace_id;
}
let disk = scope.find::<WorkspaceDisk>(disk_id).await?;
```

In `models/tables/`, a saved view declares ownership through its table.

```rust
impl ScopedModel for DataTableView {
    type Owner = Through<DataTable>;
}
impl OwnedThrough<DataTable> for DataTableView {
    const PARENT_KEY: Column<Self, Uuid> = Self::table_id;
}
let views = scope.query::<DataTableView>()
    .filter(DataTableView::table_id.eq(table_id))
    .get().await?;
```

## Schema and tests

- Use forward-only migrations in `apps/avok/database/migrations`. The first migration uses
  `database/baseline/initial.sql`, DDL cleaned from a fresh PHP migration run. An independent
  schema-only dump and historical migration rows live under `apps/avok/tests/fixtures`. Keep this baseline frozen after release. Never add a Laravel auto-load dump in
  `database/schema`.
- On a fresh database the baseline installs the full schema. On a PHP database it checks the
  catalog and exact migration-name set, then adds Rust's `web_*` runtime tables and history row
  in the same transaction. PHP's history IDs and batches retain their original values. PostgreSQL's
  extension versions and table ownership can vary by installation. Never point PHP and Avok
  migration commands at the same live database during development.
- Use `#[laravel::test]` for application tests. `app::testing::create` enables parallel database
  copies, rollback per test, and sync queues. Use the scratch database helper in `tests/support`
  for real commits, queue visibility across connections, and migration fixtures. Every checkout
  needs its own PostgreSQL base ending in `_test`. Use a PostgreSQL role with CREATEDB and
  permission to install pgvector and pg_trgm in the test databases. The database tests in CI use PostgreSQL with pgvector.

## Local development

- Use `dev wt up` for a new worktree and `dev up` to initialize the root registration.
  `dev run --bg` starts Avok, the queue worker and the scheduler. Use `dev url` to find the
  checkout's URL. The SPA build publishes to `public/` and Avok serves it there by default.
- Run Cargo from the repository root. Give every checkout its own target folder. Cargo recognizes
  workspace crates by their path inside the workspace, so two checkouts that share a
  `CARGO_TARGET_DIR` reuse each other's compiled code and test the wrong version. On a shared dev
  box prefix heavy commands with `nice -n 10` and run one Cargo command at a time. Put Ruby and
  Rake on PATH and run `bash scripts/prepare-ruby-engine.sh` before the first build.
- CI runs `cargo fmt --all --check`, `cargo clippy --workspace --all-targets --locked -- -D warnings`
  and `cargo test --workspace --all-targets --locked --no-fail-fast`. Tests read the process `DATABASE_URL`
  first, then `.env.testing` and `.env` in `apps/avok`. Use a separate test database ending in
  `_test` and serialize database-heavy runs on a shared dev box.
- In production supervise `avok serve`, the desired number of `avok queue:work` processes, and one
  `avok schedule:work` process. The native worker commands handle queue restart, retries and
  shutdown. The scheduler launches `schedule:run` subprocesses. See
  [Self-hosting Avok](README.md#self-hosting-avok).

## Skills

Load the matching skill from `.agents/skills/` before you work on one of these areas:

- `writing-laravel-rust-apps`: finds the framework docs for the installed version. Read them before
  you use an API; never guess it from Laravel PHP.
- `database-and-models`, `validation-and-input`, `auth-and-authorization`, `queues-and-workflows`
  and `testing-laravel-rust-apps`: the framework's own way of working in these areas.
- `upgrading-laravel-rust`: for a framework upgrade.
- `video` and `mobile-pdf`: a product video, or a narrow PDF for a phone.

The Laravel skills are unchanged copies from the [official starter](https://github.com/laravel/rust).
Update them together with the framework and don't edit them. Avok differs from the starter, and this
file wins where they disagree:

| The starter | Avok |
|---|---|
| Handlers and actions query models directly | Area repositories in `src/models` take a `WorkspaceScope` |
| `#[policy]` structs | One policy engine in `crates/authz` |
| `src/actions` | Domain services in `src/domains` |
| Routes and typed bodies come first | The OpenAPI contract comes first |
| Inertia and React pages | A separate Vue client that uses only the API |
| Sparse comments | Rustdoc for ownership, contracts and invariants |
| `mimalloc` allocator | The system allocator, because the file sandbox limits memory and system calls |

## Workspace events and realtime

Append with `EventLog` in the same workspace transaction as the domain change. Use
`append_current` for scoped repositories that already entered a Laravel transaction.
`AppendedEvent::inserted` is true for a new event and false for a retry that returns the original ID and cursor.
Add a namespaced event type with an explicit governing `EventAudience`, preserved on deletion. Generic
`workspace.event` subscriptions select that exact type. For a specialized feed, stamp its
`EventRoute` from trusted record IDs and extend the route mapping in `domains/events/replay.rs`
when adding a new route. Keep raw inputs and secrets in the private payload and put only safe
invalidation references or bounded summaries in `public_payload`. Publish typing, display-safe
reply previews and presence through `Gateway` after the relevant authorization check.

Position allocation belongs to `EventLog` under the workspace counter lock. Every stored event
requires a positive position unique within its workspace. Historical PHP rows keep their private
payload and have no trusted stream audience.

Keep SSE connections and their command POSTs on the same Avok process. Replicas use the
same PostgreSQL event log. To forward volatile updates between processes, configure
`REALTIME_PEERS` with comma-separated internal HTTPS origins and provision the same separate
`REALTIME_PEER_KEY` on those peers. Restrict the forwarding route to the private network.

## Worker and test stacks

- Laravel for Rust builds its own Tokio runtime inside `Application::run` and has no setting for
  the worker stack. Avok starts with a `RUST_MIN_STACK` floor of 8 MiB before the framework starts
  its workers. The binary applies the same floor to HTTP, queue and scheduler commands and
  preserves higher operator settings. On Unix it uses process replacement so supervisors retain
  their normal signal handling. The floor is still needed with 0.5.0: debug builds of the calendar
  feed requests overflow the default 2 MiB stack.
- `.cargo/config.toml` and Rust CI set `RUST_MIN_STACK=8388608` for test threads. Framework
  request and database wrappers can copy large future states in debug builds. Continue boxing
  large futures at the source, particularly when passing storage work into a transaction.

## Runtime ownership

- The application owns the agent loop, identity prompt assembly, run control and tool policy in
  `apps/avok/src/domains/runtime`. Resolve the prompt from identity files and agent configuration.
- The provider and model catalogs, wire formats, prompt caching, embeddings, and usage and cost
  accounting are app-owned. Keep catalog data and capability lists out of handlers and tools.
  Codex OAuth, credentials, and the OpenAI-compatible gateway stay in Avok.
- Deep connectors belong in Avok's domains. Generic reach uses the Rust MCP client, API manifests,
  SKILL.md skills and inbound webhooks. Explain the ownership in connector code so it stays
  app-local. The archived integration package repository is read-only.
- The [Bowerbird boundary](docs/planning/bowerbird-boundary.md) keeps business automation in
  OpenCompany and software delivery in Bowerbird. Use only the ComputerProvider driver, the deep
  connection, the shared mruby engine and the shared CLI crates across that boundary.

## Commenting style

- Use rustdoc on modules, important types and non-trivial functions. Explain ownership, contracts,
  failure behavior, side effects, workspace scope and secret handling.
- Document the invariants immediately before code that enforces permission order, workspace scope,
  approvals, provider or model resolution, MCP normalization, queue failure handling or external
  mutations. In tests, explain the scenario or regression being protected.

## UI

- Shared UI components live in `clients/web/src/components/shared/`.
- Add an area under `clients/web/src/areas/<area>/`. Export named Vue Router child routes and navigation entries from its `index.ts`. See [the web client README](clients/web/README.md#add-an-area).
- Prefer wrapper components over native elements when equivalents already exist.
- Dark mode exists and should not be broken.

## Routing

- Vue Router owns UI paths. The SPA is served at `/` and workspace navigation uses the slug from the current user's memberships.
- The API uses workspace IDs. Generate the TypeScript client from `api/openapi/` and use the shared API client instead of building paths in components. Run `npm run api:bundle` and `npm run api:types --workspace @opencompany/web` after a coordinated contract change.
- Avok serves the built entry for browser deep links. Signed email and Telegram links, calendar feeds, webhook receivers, the AI Gateway and the realtime stream use dedicated server routes.

## Working Notes

- Prefer `rg` and `rg --files` for search.
- Keep edits targeted. Do not revert unrelated user changes.
- Never commit automatically. Only create commits when the user explicitly asks for a commit.
- Run only the tests that directly matter for the change during local work; CI/CD is responsible for full suite coverage unless the user explicitly asks for a full local run.
- `docs/` is public: what works today in `docs/architecture/`, accepted designs in `docs/planning/`, how-to in `docs/guides/`. Keep audits, investigations and internal strategy out of this repository.

## Docs

- Repo rules and local setup: `AGENTS.md`
- Docs index: `docs/INDEX.md`
- Agent runtime: `docs/architecture/agent-runtime.md`

## Licensing

- The complete self-hosted application is licensed under `AGPL-3.0-only`. Historical releases retain the BSL or FSL terms actually shipped.
- Public protocols, schemas, SDKs, integration/provider kits, examples, and templates should use
  Apache-2.0 only when their path notices explicitly establish that boundary.
- Separate Cloud operations may remain proprietary, but they must not privately fork, patch, copy,
  or replace functionality required by the complete AGPL self-hosted application.
- Contributions default to inbound equals outbound with DCO certification. Do not infer copyright
  assignment or proprietary relicensing authority from a pull request.
- `CLAUDE.md` contains only `@AGENTS.md`.

## Browser Automation

Use `playwright-cli` from the shell for all browser work; never use the Playwright MCP server. The CLI is more token-efficient and keeps concurrent agents isolated, while MCP's shared browser profile can cause lock conflicts and lost login state.

Always use the named session `-s=browser`. Open it persistently with `playwright-cli -s=browser open <url> --persistent`; add `--headed` only when the user must see or interact with the browser.

Load `.auth/state.json` with `playwright-cli -s=browser state-load .auth/state.json` when that file is available. If login is required or the saved state has expired, open the session headed, ask the user to log in manually, then save the refreshed state with `playwright-cli -s=browser state-save .auth/state.json`. Treat this file as a secret and ensure it is gitignored.

Use `playwright-cli -s=browser snapshot` and its element refs for interactions. Reuse refs until navigation or a major page update makes them stale; then take a fresh snapshot. Use CSS or role selectors only when refs are unavailable.

Inspect failures with `playwright-cli -s=browser console`, `requests`, `screenshot`, or `run-code`. Close only your session with `playwright-cli -s=browser close`; never use `kill-all` or `close-all` unless the user confirms that no other agents are running.

If `playwright-cli` is unavailable, try `npx --no-install playwright-cli` first. If that is unavailable too, install it globally with `npm install -g @playwright/cli@latest`.

Follow any project-specific target URL, sign-in, and live-verification requirements documented elsewhere in this file.
