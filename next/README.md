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
