//! Exercise baseline adoption via the shipped binary and a PHP-produced fixture.

mod support;

use std::process::Output;

use laravel::db::sqlx::{self, PgPool};
use support::ScratchDatabase;

const PHP_SCHEMA: &str = include_str!("fixtures/php-schema.sql");
const PHP_HISTORY: &str = include_str!("fixtures/php-history.tsv");
const BASELINE: &str = "2026_12_02_000000_adopt_php_schema";

async fn load_php(pool: &PgPool) {
    // pg_dump contains session settings. Keep them on the one restore connection.
    let mut connection = pool.acquire().await.unwrap();
    sqlx::raw_sql(PHP_SCHEMA)
        .execute(&mut *connection)
        .await
        .unwrap();
    let mut last_id = 0;
    for line in PHP_HISTORY.lines() {
        let fields: Vec<_> = line.split('\t').collect();
        let id = fields[0].parse::<i32>().unwrap();
        let batch = fields[2].parse::<i32>().unwrap();
        sqlx::query("INSERT INTO public.migrations (id, migration, batch) VALUES ($1, $2, $3)")
            .bind(id)
            .bind(fields[1])
            .bind(batch)
            .execute(&mut *connection)
            .await
            .unwrap();
        last_id = id;
    }
    sqlx::query("SELECT pg_catalog.setval('public.migrations_id_seq', $1)")
        .bind(i64::from(last_id))
        .execute(&mut *connection)
        .await
        .unwrap();
    sqlx::raw_sql("RESET ALL")
        .execute(&mut *connection)
        .await
        .unwrap();
}

fn assert_success(result: Output) {
    assert!(
        result.status.success(),
        "avok migrate failed: {}",
        String::from_utf8_lossy(&result.stderr)
    );
}

async fn assert_refused(db: &ScratchDatabase) {
    let output = db.migrate();
    assert!(!output.status.success());
    assert!(
        String::from_utf8_lossy(&output.stderr)
            .contains("Database does not match the empty or current PHP schema baseline.")
    );
    assert_eq!(baseline_count(&db.pool).await, 0);
    assert!(
        !scalar::<bool>(
            &db.pool,
            "SELECT to_regclass('public.web_sessions') IS NOT NULL"
        )
        .await
    );
}

async fn scalar<T>(pool: &PgPool, sql: &'static str) -> T
where
    T: for<'r> sqlx::Decode<'r, sqlx::Postgres> + sqlx::Type<sqlx::Postgres> + Send + Unpin,
{
    sqlx::query_scalar(sql).fetch_one(pool).await.unwrap()
}

/// Count exact historical rows independently of forward Rust migrations.
async fn historical_count(pool: &PgPool) -> i64 {
    let last_id = PHP_HISTORY
        .lines()
        .filter_map(|line| line.split('\t').next()?.parse::<i32>().ok())
        .max()
        .unwrap();
    sqlx::query_scalar("SELECT count(*) FROM public.migrations WHERE id <= $1")
        .bind(last_id)
        .fetch_one(pool)
        .await
        .unwrap()
}

async fn baseline_count(pool: &PgPool) -> i64 {
    sqlx::query_scalar("SELECT count(*) FROM public.migrations WHERE migration = $1")
        .bind(BASELINE)
        .fetch_one(pool)
        .await
        .unwrap()
}

#[tokio::test]
async fn empty_installs_full_schema_and_records_one_baseline() {
    ScratchDatabase::run(|db| async move {
        assert_success(db.migrate());
        assert_success(db.migrate());
        assert_eq!(baseline_count(&db.pool).await, 1);
        assert!(
            scalar::<bool>(
                &db.pool,
                "SELECT to_regclass('public.workspace_disks') IS NOT NULL"
            )
            .await
        );
        assert!(
            scalar::<bool>(
                &db.pool,
                "SELECT to_regclass('public.web_sessions') IS NOT NULL"
            )
            .await
        );
        assert_eq!(
            scalar::<i64>(
                &db.pool,
                "SELECT count(*) FROM pg_extension WHERE extname IN ('vector', 'pg_trgm')"
            )
            .await,
            2
        );
    })
    .await;
}

#[tokio::test]
async fn exact_php_schema_is_adopted_without_replacing_tables_or_history() {
    ScratchDatabase::run(|db| async move {
        load_php(&db.pool).await;
        let original_table =
            scalar::<i64>(&db.pool, "SELECT 'public.sessions'::regclass::oid::bigint").await;
        assert_success(db.migrate());
        assert_eq!(
            scalar::<i64>(&db.pool, "SELECT 'public.sessions'::regclass::oid::bigint").await,
            original_table
        );
        assert_eq!(baseline_count(&db.pool).await, 1);
        assert_eq!(
            historical_count(&db.pool).await,
            PHP_HISTORY.lines().count() as i64
        );
        assert!(
            scalar::<bool>(
                &db.pool,
                "SELECT to_regclass('public.web_jobs') IS NOT NULL"
            )
            .await
        );
    })
    .await;
}

#[tokio::test]
async fn partial_schema_is_refused() {
    ScratchDatabase::run(|db| async move {
        sqlx::raw_sql("CREATE TABLE public.workspaces (id uuid PRIMARY KEY)")
            .execute(&db.pool)
            .await
            .unwrap();
        assert_refused(&db).await;
    })
    .await;
}

#[tokio::test]
async fn unknown_migration_is_refused() {
    ScratchDatabase::run(|db| async move {
        load_php(&db.pool).await;
        sqlx::raw_sql(
            "INSERT INTO public.migrations (migration, batch) VALUES ('unknown_migration', 99)",
        )
        .execute(&db.pool)
        .await
        .unwrap();
        assert_refused(&db).await;
    })
    .await;
}

#[tokio::test]
async fn missing_trigram_index_is_refused() {
    ScratchDatabase::run(|db| async move {
        load_php(&db.pool).await;
        sqlx::raw_sql("DROP INDEX public.data_table_rows_data_text_trgm_idx")
            .execute(&db.pool)
            .await
            .unwrap();
        assert_refused(&db).await;
    })
    .await;
}
