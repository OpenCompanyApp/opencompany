//! Restore the frozen PHP schema and history through PostgreSQL only.

use laravel::db::Connection;

const PHP_SCHEMA: &str = include_str!("../fixtures/php-schema.sql");
pub const PHP_HISTORY: &str = include_str!("../fixtures/php-history.tsv");

/// Load the PHP fixture and restore its sequence before adoption.
pub async fn load_php(connection: &Connection) {
    // pg_dump contains session settings. Keep them on one physical connection.
    let mut restore = connection.begin().await.unwrap();
    restore.query(PHP_SCHEMA).unprepared().await.unwrap();
    let mut last_id = 0;
    for line in PHP_HISTORY.lines() {
        let fields: Vec<_> = line.split('\t').collect();
        let id = fields[0].parse::<i32>().unwrap();
        let batch = fields[2].parse::<i32>().unwrap();
        restore
            .query("INSERT INTO public.migrations (id, migration, batch) VALUES ($1, $2, $3)")
            .bind(id)
            .bind(fields[1])
            .bind(batch)
            .statement()
            .await
            .unwrap();
        last_id = id;
    }
    restore
        .query("SELECT pg_catalog.setval('public.migrations_id_seq', $1)")
        .bind(i64::from(last_id))
        .statement()
        .await
        .unwrap();
    restore.query("RESET ALL").unprepared().await.unwrap();
    restore.commit().await.unwrap();
}
