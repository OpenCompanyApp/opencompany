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
- Pass `&WorkspaceScope` into every workspace-owned data operation. Match direct ownership by
  `workspace_id`, or scope through the owning relation for child tables. Keep database handles and
  builders private to persistence. `WorkspaceScope` binds a resolved ID. The authorization layer
  must check the caller's access before constructing it.
- `scope_boundary.rs` parses the application source in CI and rejects raw driver and ORM entry
  points outside the private scoped query module. Keep glob imports out of application code so
  they cannot import unscoped helpers. Add new scoped operations inside the boundary and test
  denials across two workspaces. Review any new global-table adapter explicitly in the boundary
  test. Migrations and integration-test fixture setup may use raw SQL.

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
