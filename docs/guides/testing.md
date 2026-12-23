# Testing

CI runs everything on every pull request. Locally, run what your change touches.

## Rust

The tests need PostgreSQL with pgvector and pg_trgm, and a role that may create databases. Set `DATABASE_URL` to a
database whose name ends in `_test`; the tests refuse any other name. They create and remove their own copies.

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --all-targets --locked
cargo test --locked -p avok --test evals      # one test file
```

Tests that start Ruby need the [Ruby engine](ruby-engine.md).

[Conformance fixtures](../../tests/conformance/README.md) pin behavior independently of the language: policy decisions,
shell commands, model protocols, the realtime stream and more. Their README says where each folder comes from and how to
change it.

## Agent scenarios

`apps/avok/tests/evals` holds tasks for an agent, with a check on the resulting data. CI plays recorded steps against
them, without a model. To run them with a real model, which costs money:

```sh
RUN_VFS_LLM_EVALS=1 GLM_URL=… GLM_API_KEY=… \
  cargo test --locked -p avok --test evals vfs_glm -- --ignored --nocapture
```

`GLM_URL` must be an endpoint from the provider catalog. `EVAL_TASKS` and `EVAL_ARMS` select cases by name, separated by
commas. `EVAL_MAX_REQUESTS` limits the number of requests and defaults to 150.

## Web client and API

See the [web client README](../../clients/web/README.md) for type checks, unit tests and browser tests. After a change to
the API contract:

```sh
npm run api:lint
npm run api:bundle
npm run api:types --workspace @opencompany/web
```

Commit the bundle and the generated types with the change.
