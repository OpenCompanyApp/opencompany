# OpenCompany

OpenCompany is a messenger-first workspace for teams and their AI teammates. People and agents work together in chat,
share documents, files and tables, and people approve the actions that matter. You host it yourself, with your own model
keys, and it is open source.

It is under active development and the API can still change. [Current state](docs/CURRENT_STATE.md) says what works today,
the [Roadmap](docs/ROADMAP.md) what comes next, and the [Product direction](docs/PRODUCT_DIRECTION.md) where it goes.

| Path | Contents |
|---|---|
| `apps/avok/` | Avok, the server: API, realtime stream, agent runtime and database migrations |
| `crates/` | Rust libraries without the web framework |
| `clients/web/` | Web client, in Vue |
| `api/openapi/` | API contract |
| `tests/conformance/` | Test cases shared by every implementation |
| `docs/` | [Documentation](docs/INDEX.md) |

## Development

You need the Rust toolchain from `rust-toolchain.toml`, Node.js in the version from `.node-version`, PostgreSQL 18 with
pgvector, Git, Ruby, Rake, jq and a C compiler. Create an empty database, then run from the repository root:

```sh
npm ci
npm run build
bash scripts/prepare-ruby-engine.sh --install
cargo build --locked -p avok

export APP_ENV=local
export APP_URL=http://127.0.0.1:8000
export APP_KEY="base64:$(openssl rand -base64 32)"   # keep it: it encrypts stored secrets
export DATABASE_URL=postgres://USER:PASSWORD@127.0.0.1:5432/opencompany

./target/debug/avok migrate --force
./target/debug/avok serve
```

Run `./target/debug/avok queue:work` and `./target/debug/avok schedule:work` in two more terminals with the same settings;
agents answer only while a queue worker runs. Open `http://127.0.0.1:8000` to create the first owner and workspace. You
can put the settings in a `.env` file instead.

Next: the [testing guide](docs/guides/testing.md), the [web client README](clients/web/README.md) and the
[contribution guide](CONTRIBUTING.md). [AGENTS.md](AGENTS.md) holds the rules of the codebase, for people and coding agents.

## Self-hosting Avok

The deployment is two containers: Avok and PostgreSQL 18 with pgvector. Avok serves the web client and keeps files on a
named volume. It needs no account with us and sends no telemetry. External services, such as a mail or model provider, are
used only when you configure them.

### Install

Use Docker Engine with BuildKit and Docker Compose v2 on Linux amd64 or arm64.
From a checkout of the version you want to run, initialize the environment once:

```sh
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
first owner and workspace. The owner confirms their email address before they can
use it. Without a mail provider, confirm the address on the server instead:

```sh
docker compose exec avok avok accounts:verify-email owner@example.com
```

For remote access, configure your HTTPS reverse proxy,
set `APP_URL` to the external origin, set `SESSION_SECURE_COOKIE=true`, and list
the proxy peers in `TRUSTED_PROXIES`. Preserve the request's host and forwarded
scheme, and allow streaming responses. Keep port 8000 private to the proxy.

Then connect a model provider under Integrations, so agents can answer.

Avok starts as UID 10001. Its launcher runs `avok migrate --force` before starting
`avok serve`, the configured workers and one scheduler. This keeps migration
ordering and the scheduler together in the two-service stack. Tini reaps orphaned
processes, and the launcher forwards shutdown to the process group and waits for
its children. If a service process exits, Compose restarts Avok as a unit.
The image includes the [Ruby engine](docs/guides/ruby-engine.md), checked against a fixed checksum.

CI packages a prebuilt Linux binary with the same Dockerfile. To package your own,
place an executable named `avok` in a directory by itself. Build it for the target
architecture with a glibc version supported by Debian Trixie. From the repository root:

```sh
docker buildx build --load -f Dockerfile -t opencompany/avok:self-host \
  --build-arg AVOK_BINARY=prebuilt \
  --build-context prebuilt=/path/to/binary-directory .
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

With PostgreSQL running and Avok stopped, take the paired backup from the repository root:

```sh
umask 077
docker compose exec -T postgres sh -ec \
  'exec pg_dump -Fc -U "$POSTGRES_USER" -d "$POSTGRES_DB"' > avok.pg.dump
docker compose run --rm --no-deps -T avok \
  tar -C /app/storage -czf - . > avok-storage.tar.gz
```

Check that both commands succeed before continuing. For a backup without an
upgrade, resume service with `docker compose up -d --wait`. There is no export of a
whole workspace yet, so this paired backup is how you recover an installation.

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
| `AVOK_MAIL_MAILER`, `MAIL_FROM_ADDRESS`, `MAIL_FROM_NAME`, `RESEND_API_KEY` | Optional mail delivery. The default `log` driver sends nothing and redacts links, so nobody can reset a password by mail. Creating a second workspace needs a verified address; without mail, use `avok accounts:verify-email` (above). To send mail, select `resend` and configure your verified sender and API key. |
| `AVOK_IMAGE` | Image tag used by Compose. Defaults to `opencompany/avok:self-host`. |

## License

See [LICENSE.md](LICENSE.md) and [LICENSING.md](LICENSING.md) for license boundaries and historical versions. Contributions follow the [contribution guide](CONTRIBUTING.md).
