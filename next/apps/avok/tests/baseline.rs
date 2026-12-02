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

/// Both install paths leave the same pin column, validated check and runtime index.
async fn assert_approval_pin_schema(pool: &PgPool) {
    assert!(
        scalar::<bool>(
            pool,
            "SELECT format_type(a.atttypid, a.atttypmod) = 'character varying(64)'
                 AND NOT a.attnotnull AND NOT a.atthasdef AND c.convalidated
                 AND to_regclass('public.approval_requests_runtime_slot_idx') IS NOT NULL
             FROM pg_attribute a
             JOIN pg_constraint c ON c.conrelid = a.attrelid
             WHERE a.attrelid = 'public.policy_grants'::regclass
                 AND a.attname = 'exact_call'
                 AND c.conname = 'policy_grants_exact_call_check'"
        )
        .await
    );
}

// A fresh or adopted schema must use UUID ownership and a validated composite
// FK. A version can follow only a file in its own workspace.
async fn assert_scoped_file_versions(pool: &PgPool) {
    assert!(
        scalar::<bool>(
            pool,
            "SELECT a.atttypid = 'uuid'::regtype AND c.convalidated AND c.confdeltype = 'c'
         FROM pg_attribute a
         JOIN pg_constraint c ON c.conrelid = a.attrelid
         WHERE a.attrelid = 'public.workspace_file_versions'::regclass
             AND a.attname = 'workspace_id'
             AND c.conname = 'workspace_file_versions_scoped_file_foreign'"
        )
        .await
    );

    sqlx::raw_sql(
        "INSERT INTO public.workspaces (id, name, slug) VALUES
            ('22345678-0000-0000-0000-000000000001', 'Owner', 'version-owner'),
            ('22345678-0000-0000-0000-000000000002', 'Other', 'version-other');
         INSERT INTO public.users (id, name, type) VALUES ('version-author', 'Author', 'human');
         INSERT INTO public.workspace_files (id, name, workspace_id, owner_id)
            VALUES ('version-file', 'File', '22345678-0000-0000-0000-000000000001', 'version-author');"
    ).execute(pool).await.unwrap();

    let insert = |workspace: &'static str| {
        sqlx::query("INSERT INTO public.workspace_file_versions
              (id, workspace_id, workspace_file_id, version_number, name, content, content_hash)
             VALUES ('22345678-0000-0000-0000-000000000003', $1::uuid, 'version-file', 1, 'File', 'bytes', 'hash')")
            .bind(workspace)
    };
    let error = insert("22345678-0000-0000-0000-000000000002")
        .execute(pool)
        .await
        .unwrap_err();
    assert_eq!(
        error
            .as_database_error()
            .and_then(|error| error.constraint()),
        Some("workspace_file_versions_scoped_file_foreign")
    );
    insert("22345678-0000-0000-0000-000000000001")
        .execute(pool)
        .await
        .unwrap();
    sqlx::query("DELETE FROM public.workspace_files WHERE id = 'version-file'")
        .execute(pool)
        .await
        .unwrap();
    assert!(scalar::<bool>(pool,
        "SELECT NOT EXISTS (SELECT 1 FROM public.workspace_file_versions WHERE workspace_file_id = 'version-file')").await);
}

#[tokio::test]
async fn empty_installs_full_schema_and_records_one_baseline() {
    ScratchDatabase::run(|db| async move {
        assert_success(db.migrate());
        assert_success(db.migrate());
        assert_eq!(baseline_count(&db.pool).await, 1);
        assert_approval_pin_schema(&db.pool).await;
        assert_scoped_file_versions(&db.pool).await;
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
        // The adopted grant already carries a PHP-issued pin. Only Avok adds
        // the runtime slot index when the database changes hands.
        assert!(
            scalar::<bool>(
                &db.pool,
                "SELECT to_regclass('public.approval_requests_runtime_slot_idx') IS NULL"
            )
            .await
        );
        // PHP chat used both direct storage paths and references into Files.
        // The forward migration imports the former and reuses the latter.
        // The posted message owns the channel even when a staging value survives.
        sqlx::raw_sql(
            r#"
            INSERT INTO public.workspaces (id, name, slug)
                VALUES ('12345678-0000-0000-0000-000000000001', 'Historical', 'historical');
            INSERT INTO public.users (id, name, type) VALUES ('old-human', 'Ada', 'human');
            INSERT INTO public.users (id, name, type, workspace_id)
                VALUES ('old-agent', 'Agent', 'agent', '12345678-0000-0000-0000-000000000001');
            INSERT INTO public.policy_grants (id, workspace_id, agent_id, tool_slug, scope, exact_call)
                VALUES ('12345678-0000-0000-0000-000000000002', '12345678-0000-0000-0000-000000000001',
                        'old-agent', 'old_tool', 'always', repeat('a', 64));
            INSERT INTO public.channels (id, name, workspace_id)
                VALUES ('old-chat', 'Old chat', '12345678-0000-0000-0000-000000000001'),
                       ('staging-chat', 'Staging chat', '12345678-0000-0000-0000-000000000001');
            INSERT INTO public.messages (id, content, author_id, channel_id, "timestamp")
                VALUES ('old-message', 'Notes', 'old-human', 'old-chat', '2026-12-01 10:37:30');
            INSERT INTO public.workspace_files (id, name, workspace_id, owner_id)
                VALUES ('old-file', 'Existing', '12345678-0000-0000-0000-000000000001', 'old-human');
            INSERT INTO public.workspace_file_versions
                (id, workspace_id, workspace_file_id, version_number, name, content, content_hash)
                VALUES ('12345678-0000-0000-0000-000000000008',
                        'invalid-legacy-owner', 'old-file', 1, 'Existing', 'old contents', 'old-hash');
            INSERT INTO public.message_attachments
                (id, message_id, filename, original_name, mime_type, size, url, uploaded_by_id)
            VALUES
                ('legacy-upload', 'old-message', 'old.txt', 'Old notes.txt', 'text/plain', 42,
                    '/storage/12345678-0000-0000-0000-000000000001/message-attachments/old.txt', 'old-human'),
                ('file-link', 'old-message', 'file.txt', 'Existing', 'text/plain', 0,
                    '/api/files/old-file/download', 'old-human'),
                ('unsupported-link', 'old-message', 'bad.txt', 'Bad', 'text/plain', 0,
                    '/other/location/bad.txt', 'old-human');
            UPDATE public.message_attachments
                SET channel_id = 'staging-chat' WHERE id = 'legacy-upload';
            "#,
        )
        .execute(&db.pool)
        .await
        .unwrap();
        let original_table =
            scalar::<i64>(&db.pool, "SELECT 'public.sessions'::regclass::oid::bigint").await;
        assert_success(db.migrate());
        assert_eq!(
            scalar::<i64>(&db.pool, "SELECT 'public.sessions'::regclass::oid::bigint").await,
            original_table
        );
        assert_eq!(baseline_count(&db.pool).await, 1);
        assert_approval_pin_schema(&db.pool).await;
        assert_eq!(
            scalar::<String>(&db.pool, "SELECT exact_call FROM public.policy_grants WHERE agent_id = 'old-agent'").await,
            "a".repeat(64)
        );
        assert_scoped_file_versions(&db.pool).await;
        assert!(scalar::<bool>(
            &db.pool,
            "SELECT EXISTS (
                SELECT 1 FROM public.chat_attachments a JOIN public.workspace_files f ON f.id = a.file_id
                WHERE a.id = 'legacy-upload' AND a.message_id = 'old-message' AND a.channel_id = 'old-chat'
                    AND f.chat_attachment_only AND f.storage_disk = 'public'
            )",
        ).await);
        assert_eq!(scalar::<String>(
            &db.pool,
            "SELECT file_id FROM public.chat_attachments WHERE id = 'file-link'",
        ).await, "old-file");
        assert_eq!(scalar::<i64>(
            &db.pool,
            "SELECT count(*) FROM public.chat_attachments WHERE id = 'unsupported-link'",
        ).await, 0);

        // A non-UUID legacy owner is repaired from the file without dropping the version.
        assert!(scalar::<bool>(&db.pool,
            "SELECT workspace_id = '12345678-0000-0000-0000-000000000001'::uuid
                    AND content = 'old contents' AND content_hash = 'old-hash'
             FROM public.workspace_file_versions WHERE id = '12345678-0000-0000-0000-000000000008'").await);

        // Existing runtime writers can still insert a scoped message using
        // the channel and legacy timestamp columns after the forward migration.
        sqlx::raw_sql(
            r#"INSERT INTO public.messages (id, content, author_id, channel_id, "timestamp")
                VALUES ('legacy-write', 'New note', 'old-human', 'old-chat', '2026-12-01 10:37:31')"#,
        )
        .execute(&db.pool)
        .await
        .unwrap();
        assert!(scalar::<bool>(
            &db.pool,
            r#"SELECT workspace_id = '12345678-0000-0000-0000-000000000001'
                AND created_at = "timestamp" FROM public.messages WHERE id = 'legacy-write'"#,
        ).await);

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
