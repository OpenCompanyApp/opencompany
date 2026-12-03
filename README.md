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

## Self-hosting Avok

The self-host image is for deployment and CI. For local development, follow
[Local on rz](AGENTS.md#local-on-rz). The deployment uses Avok and PostgreSQL 18 with
pgvector. Avok serves the compiled SPA at `/` and keeps files on a named volume.
The stack runs without an OpenCompany Cloud account and sends no telemetry. External
services, such as a mail provider, require explicit configuration.

### Install

Use Docker Engine with BuildKit and Docker Compose v2 on Linux amd64 or arm64.
From a checkout of the version you want to run, initialize the environment once:

```sh
cd next
(
  set -eC
  umask 077
  app_key=$(openssl rand -base64 32)
  postgres_password=$(openssl rand -hex 32)
  {
    printf 'APP_KEY=base64:%s\nPOSTGRES_PASSWORD=%s\n' "$app_key" "$postgres_password"
    sed '/^APP_KEY=/d; /^POSTGRES_PASSWORD=/d' .env.example
  } > .env
)
docker compose build avok
docker compose up -d --wait
```

Open `http://127.0.0.1:8000` on the Docker host and complete setup to create the
first owner and workspace. For remote access, configure your HTTPS reverse proxy,
set `APP_URL` to the external origin, set `SESSION_SECURE_COOKIE=true`, and list
the proxy peers in `TRUSTED_PROXIES`. Preserve the request's host and forwarded
scheme, and allow streaming responses. Keep port 8000 private to the proxy.

Avok starts as UID 10001. Its launcher runs `avok migrate --force` before starting
`avok serve`, the configured workers and one scheduler. This keeps migration
ordering and the scheduler together in the two-service stack. Tini reaps orphaned
processes, and the launcher forwards shutdown to the process group and waits for
its children. If a service process exits, Compose restarts Avok as a unit.
The image includes the checksum-pinned mruby guest executable for the Rust host
integration.

CI packages a prebuilt Linux binary with the same Dockerfile. To package your own,
place an executable named `avok` in a directory by itself. Build it for the target
architecture with a glibc version supported by Debian Trixie. From `next/`:

```sh
docker buildx build --load -f Dockerfile -t opencompany/avok:self-host \
  --build-arg AVOK_BINARY=prebuilt \
  --build-context prebuilt=/path/to/binary-directory ..
docker compose up -d --no-build --wait
```

### Upgrade and back up

1. Stop Avok with `docker compose stop avok`, then back up PostgreSQL and the
   storage volume together while the app is stopped. Keep the matching `.env`
   in your protected backup store. Retain the original application and vault
   keys, which are required to decrypt existing data.
2. Check out the new version and run `docker compose build avok`.
3. Run `docker compose up -d --wait`. The new Avok container applies pending
   migrations before serving traffic. Use `docker compose logs avok` to inspect
   a failed migration. To roll back across a schema change, restore the matching
   database and storage backup with the previous version.

With PostgreSQL running and Avok stopped, take the paired backup from `next/`:

```sh
umask 077
docker compose exec -T postgres sh -ec \
  'exec pg_dump -Fc -U "$POSTGRES_USER" -d "$POSTGRES_DB"' > avok.pg.dump
docker compose run --rm --no-deps -T avok \
  tar -C /app/storage -czf - . > avok-storage.tar.gz
```

Check that both commands succeed before continuing. For a backup without an
upgrade, resume service with `docker compose up -d --wait`. This Avok version has
no `.ocarchive` exporter. Use the paired backup for instance recovery.

### Environment

| Variable | Setting |
|---|---|
| `APP_KEY` | Required. Stable `base64:` key generated at installation. |
| `POSTGRES_PASSWORD` | Required. Used by PostgreSQL and Avok. Changing it in `.env` does not update an existing PostgreSQL role. |
| `POSTGRES_DB`, `POSTGRES_USER` | Database and role names, both default to `avok`. |
| `APP_URL` | Browser-facing origin. Defaults to `http://127.0.0.1:8000`. Set it to the external origin behind a proxy or when changing the published port. |
| `AVOK_BIND`, `AVOK_PORT` | Host binding and port. Default to `127.0.0.1` and `8000`. |
| `QUEUE_WORKERS` | Number of queue workers from 1 to 999. Defaults to 2. |
| `SESSION_SECURE_COOKIE` | Defaults to `false` for local HTTP. Set to `true` for HTTPS. |
| `TRUSTED_HOSTS` | Comma-separated additional allowed hosts. Compose also trusts the `APP_URL` hostname and the loopback health probe. |
| `TRUSTED_PROXIES` | Comma-separated IPs or CIDRs of your directly connected proxy peers. Empty by default. |
| `VAULT_KEY` | Optional separate encryption key. An unset value uses `APP_KEY`. Preserve a previously configured vault key. |
| `AVOK_MAIL_MAILER`, `MAIL_FROM_ADDRESS`, `MAIL_FROM_NAME`, `RESEND_API_KEY` | Optional mail delivery. The default `log` driver redacts links and sends nothing. To deliver account verification and password reset messages, select `resend` and configure your verified sender and API key. |
| `AVOK_IMAGE` | Image tag used by Compose. Defaults to `opencompany/avok:self-host`. |
