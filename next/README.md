# OpenCompany on Laravel for Rust

The rewrite of OpenCompany from Laravel (PHP) to [Laravel for Rust](https://laravel.com/rust/docs).
Plan and decisions: [`docs/planning/laravel-rust-rewrite.md`](../docs/planning/laravel-rust-rewrite.md)
(Linear GIN-2747).

At the cutover this folder moves to the repository root and the PHP application is deleted.

| Path | What |
|---|---|
| `apps/avok/` | The Laravel for Rust application (`[lib] name = "app"`) |
| `crates/*` | Framework-free crates: no dependency on `laravel-rust` |

Rules for every change in this folder (expanded in `next/AGENTS.md` once the skeleton lands):

- `laravel-rust` is pinned to `=0.1.4`. Raise the pin only in a dedicated pull request after reading
  the crate's `UPGRADE.md` and running the whole suite.
- Never commit a schema dump (`database/schema/*.sql`) under `next/`.
- Tests run on PostgreSQL with pgvector only. Each checkout uses its own test database base name
  ending in `_test`.
- One `reqwest` (0.13) and one `sqlx` (0.9) in the dependency tree.
- `laravel-rust` forces `serde_json/arbitrary_precision` on the whole graph: test JSON parsing code
  under the app's feature set.

## Routine script runtime

Install Ruby, Rake and jq on the build machine, then run
`bash scripts/prepare-ruby-engine.sh` from `next/` before building Avok. This
provisions the mruby source revision required by the pinned Rust client.
Supply an absolute path to the sandbox executable in `RUBY_ENGINE_BINARY`
and its SHA-256 in `RUBY_ENGINE_SHA256`. For local tests,
`bash scripts/prepare-ruby-engine.sh --binary` builds the matching guest and
prints those two settings.

Script admission records the source and engine digests. A queued invocation
must still match that receipt and uses one semantic attempt on the run
ledger. Developer console invocations have an empty capability set.
Routine scripts can call `app.routine.context()` through the governed Tool
registry. This initial bridge leaves the wider Code Mode catalog to its app
bindings. The routine attempt receipt and callback slots give durable steps
(GIN-2804) a place to declare continuation independently of process restart.
