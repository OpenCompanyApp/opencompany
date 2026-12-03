# OpenCompany Rust workspace

- `apps/avok` is the Laravel application. `crates/*` are framework-free libraries. Keep the
  workspace on Rust 1.99, edition 2024, and AGPL-3.0-only. Inherit the workspace package fields and
  lints. Pin Laravel for Rust and its directly imported core crate exactly to 0.1.4 in the workspace.
  Framework upgrades get a dedicated PR, an UPGRADE.md review and the full suite. Keep one reqwest
  0.13 and one sqlx 0.9. The framework enables `serde_json/arbitrary_precision` throughout the graph.
  Test JSON parsing crates with their normal features and with that feature.
- `src/app.rs` assembles the application. Put HTTP adapters in `src/http/handlers`, middleware in
  `src/http/middleware`, domain services in `src/domains`, persistence in `src/models`, typed config
  in `src/config`, and commands and schedules in `src/console`. The SPA lives in `clients/web`.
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
  from generated model methods. Keep global access in `models/global_tables.rs`,
  with a reason and a fixed operation for each reviewed table. Migrations and test fixture setup
  may use raw SQL. Copy the two-workspace test pattern in `tests/workspace_scope.rs` for new repositories.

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
  `database/baseline/initial.sql`, DDL cleaned from a fresh PHP migration run. Its independent
  schema-only dump and historical rows live under `tests/fixtures`. The recording commands are
  there too. Keep this baseline frozen after release. Never add a Laravel auto-load dump in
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
  permission to install pgvector and pg_trgm in the test databases. Fixtures in Rust CI require
  PostgreSQL only. No PHP process runs in the Rust job.

## Local on rz

- Run development processes with `dev`. The repository's root registration runs PHP. Give Avok
  a separate local `dev` project, database such as `avok_<checkout>`, and its own assigned proxy port.
  Use an empty database with pgvector available on the server. Let `avok migrate --force` install
  the required extensions and tables.
- Build from `next/` with `CARGO_TARGET_DIR=$HOME/.cache/oc-next-target CARGO_BUILD_JOBS=4`.
  Prefix builds and checks with `nice -n 10`, run one Cargo command at a time, and leave the shared
  target cache intact. Run `cargo fmt --all --check`,
  `cargo clippy --workspace --all-targets --locked -- -D warnings`, and
  `cargo test --workspace --locked`. Tests read process `DATABASE_URL` first, then the app's
  `.env.testing` or `.env`.
- For the sidecar registration, set `stack = "rust"` and `serve = "proxy"`. Point its `run` and
  `migrate` at the built binary with `serve` and `migrate --force`. In `[env]` map
  `APP_URL = "$URL"`, `DATABASE_URL = "$DB_URL"`, `SERVER_HOST = "127.0.0.1"` and
  `SERVER_PORT = "$PORT"`. Add `queue:work` and `schedule:work` as separate `[processes]`
  entries, then use `dev up` and `dev run --bg`. Set `SPA_DIST_DIR` to the absolute
  `public/next` build path during the rollout. At cutover the default is `public/`.
- Shared PHP env names include `APP_KEY`, `VAULT_KEY`, `DB_*`, `SESSION_*`, `CACHE_STORE`,
  `QUEUE_CONNECTION`, `MAIL_FROM_*`, and `TRUSTED_PROXIES`. Add exact hostnames in
  `TRUSTED_HOSTS` or HTTP origins in `ARTIFACT_ORIGIN` and `FORM_ORIGIN`. The Rust mailer
  uses the log driver. Runtime table names are fixed to prevent collisions at cutover.
- In production supervise `avok serve`, the desired number of `avok queue:work` processes, and one
  `avok schedule:work` process. Laravel for Rust 0.1.4 exposes the native commands but keeps
  their loops internal. Its scheduler command also starts `schedule:run` subprocesses. Keeping
  those native commands preserves queue restart, retries, and shutdown behavior.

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

During the rollback window, the `allocate_php_workspace_event_position` insert trigger
fills a missing position using the same workspace counter row that `EventLog` locks.
PHP rows keep their private payload and no trusted stream audience. Avok still
supplies its own position and audience. Remove the fallback trigger in a reviewed
forward migration after the rollback window closes.

Keep SSE connections and their command POSTs on the same Avok process. Replicas use the
same PostgreSQL event log. To forward volatile updates between processes, configure
`REALTIME_PEERS` with comma-separated internal HTTPS origins and provision the same separate
`REALTIME_PEER_KEY` on those peers. Restrict the forwarding route to the private network.

## Worker and test stacks

- Laravel Rust 0.1.4 builds its own Tokio runtime inside `Application::run`. Avok starts with
  a `RUST_MIN_STACK` floor of 8 MiB before the framework starts its workers. The binary applies
  the same floor to HTTP, queue and scheduler commands and preserves higher operator settings.
  On Unix it uses process replacement so supervisors retain their normal signal handling.
- `next/.cargo/config.toml` and Rust CI set `RUST_MIN_STACK=8388608` for test threads. Framework
  request and database wrappers can copy large future states in debug builds. Continue boxing
  large futures at the source, particularly when passing storage work into a transaction.
