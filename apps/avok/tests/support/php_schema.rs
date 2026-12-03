//! Restore the frozen PHP schema and history through PostgreSQL only.

use laravel::db::sqlx::{self, PgPool};

const PHP_SCHEMA: &str = include_str!("../fixtures/php-schema.sql");
pub const PHP_HISTORY: &str = include_str!("../fixtures/php-history.tsv");

/// Load the PHP fixture on one connection and restore its sequence before adoption.
pub async fn load_php(pool: &PgPool) {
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
