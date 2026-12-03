#!/usr/bin/env bash
# Record the schema from the PHP application on a disposable, freshly provisioned
# database. Run from the repository root with its PHP dependencies installed.
set -euo pipefail

: "${DB_HOST:?Set DB_HOST for the fixture database}"
: "${DB_PORT:?Set DB_PORT for the fixture database}"
: "${DB_USERNAME:?Set DB_USERNAME for the fixture database}"
: "${DB_DATABASE:?Set DB_DATABASE for the fixture database}"
[[ "$DB_DATABASE" == *_test ]] || { echo "Use a disposable database ending in _test." >&2; exit 1; }

[[ ! -e bootstrap/cache/config.php ]] || { echo "Clear the PHP config cache before recording." >&2; exit 1; }
export DB_URL= DB_CONNECTION=pgsql APP_ENV=local
export PGHOST="$DB_HOST" PGPORT="$DB_PORT" PGUSER="$DB_USERNAME"
export PGPASSWORD="${DB_PASSWORD:-}" PGDATABASE="$DB_DATABASE"

target=next/apps/avok
relation_count=$(psql -XAt -v ON_ERROR_STOP=1 -c "SELECT count(*) FROM pg_class WHERE relnamespace = 'public'::regnamespace")
[[ "$relation_count" == 0 ]] || { echo "Use a fresh fixture database." >&2; exit 1; }

php artisan migrate --force --no-interaction
pg_dump --schema-only --no-owner --no-privileges |
    sed '/^\\restrict /d; /^\\unrestrict /d' | awk 'NF { printf "%s%s\n", blank, $0; blank = "" } !NF { blank = blank "\n" }' > "$target/tests/fixtures/php-schema.sql"
psql -XAt -v ON_ERROR_STOP=1 -F $'\t' -c 'SELECT id, migration, batch FROM public.migrations ORDER BY id' \
    > "$target/tests/fixtures/php-history.tsv"
psql -XAt -v ON_ERROR_STOP=1 -F $'\t' -f "$target/database/baseline/catalog.sql" \
    > "$target/database/baseline/php-catalog.tsv"
pg_dump --schema-only --no-owner --no-privileges \
    --exclude-table=public.migrations --exclude-table=public.migrations_id_seq |
    sed '/^\\restrict /d; /^\\unrestrict /d; /^SET /d; /^SELECT pg_catalog.set_config/d' \
    > "$target/database/baseline/initial.sql"
