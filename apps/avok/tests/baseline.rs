//! Exercise baseline adoption via the shipped binary and a PHP-produced fixture.

#[path = "support/php_schema.rs"]
mod php_schema;
mod support;

use std::{collections::BTreeSet, process::Output};

use laravel::db::{AssertSqlSafe, Connection, DatabaseError, Decode};
use php_schema::{PHP_HISTORY, load_php};
use support::ScratchDatabase;

const CATALOG: &str = include_str!("../database/baseline/catalog.sql");
const PHP_FRAMEWORK_TABLES: &[&str] = &[
    "cache",
    "cache_locks",
    "failed_jobs",
    "job_batches",
    "jobs",
    "sessions",
    "telescope_entries",
    "telescope_entries_tags",
    "telescope_monitoring",
];
const BASELINE: &str = "2026_12_02_000000_adopt_php_schema";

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
    assert_eq!(baseline_count(&db.connection).await, 0);
    assert!(!scalar::<bool>(&db.connection, "SELECT to_regclass('public.web_sessions') IS NOT NULL").await);
}

async fn scalar<T: Decode>(connection: &Connection, sql: &'static str) -> T {
    connection.query(sql).scalar().await.unwrap().unwrap()
}

/// Count exact historical rows independently of forward Rust migrations.
async fn historical_count(connection: &Connection) -> i64 {
    let last_id = PHP_HISTORY
        .lines()
        .filter_map(|line| line.split('\t').next()?.parse::<i32>().ok())
        .max()
        .unwrap();
    connection
        .query("SELECT count(*) FROM public.migrations WHERE id <= $1")
        .bind(last_id)
        .scalar()
        .await
        .unwrap()
        .unwrap()
}

async fn baseline_count(connection: &Connection) -> i64 {
    connection
        .query("SELECT count(*) FROM public.migrations WHERE migration = $1")
        .bind(BASELINE)
        .scalar()
        .await
        .unwrap()
        .unwrap()
}

/// Both install paths leave the same pin column, validated check and runtime index.
async fn assert_approval_pin_schema(connection: &Connection) {
    assert!(
        scalar::<bool>(
            connection,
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
async fn assert_scoped_file_versions(connection: &Connection) {
    assert!(
        scalar::<bool>(
            connection,
            "SELECT a.atttypid = 'uuid'::regtype AND c.convalidated AND c.confdeltype = 'c'
         FROM pg_attribute a
         JOIN pg_constraint c ON c.conrelid = a.attrelid
         WHERE a.attrelid = 'public.workspace_file_versions'::regclass
             AND a.attname = 'workspace_id'
             AND c.conname = 'workspace_file_versions_scoped_file_foreign'"
        )
        .await
    );

    connection
        .query(
            "INSERT INTO public.workspaces (id, name, slug) VALUES
            ('22345678-0000-0000-0000-000000000001', 'Owner', 'version-owner'),
            ('22345678-0000-0000-0000-000000000002', 'Other', 'version-other');
         INSERT INTO public.users (id, name, type) VALUES ('version-author', 'Author', 'human');
         INSERT INTO public.workspace_files (id, name, workspace_id, owner_id)
            VALUES ('version-file', 'File', '22345678-0000-0000-0000-000000000001', 'version-author');",
        )
        .unprepared()
        .await
        .unwrap();

    let insert = |workspace: &'static str| {
        connection
            .query(
                "INSERT INTO public.workspace_file_versions
              (id, workspace_id, workspace_file_id, version_number, name, content, content_hash)
             VALUES ('22345678-0000-0000-0000-000000000003', $1::uuid, 'version-file', 1, 'File', 'bytes', 'hash')",
            )
            .bind(workspace)
    };
    let error = insert("22345678-0000-0000-0000-000000000002")
        .statement()
        .await
        .unwrap_err();
    assert_eq!(
        error
            .downcast_ref::<DatabaseError>()
            .and_then(DatabaseError::as_server_error)
            .and_then(|error| error.constraint.as_deref()),
        Some("workspace_file_versions_scoped_file_foreign")
    );
    insert("22345678-0000-0000-0000-000000000001")
        .statement()
        .await
        .unwrap();
    connection
        .query("DELETE FROM public.workspace_files WHERE id = 'version-file'")
        .statement()
        .await
        .unwrap();
    assert!(
        scalar::<bool>(
            connection,
            "SELECT NOT EXISTS (SELECT 1 FROM public.workspace_file_versions WHERE workspace_file_id = 'version-file')"
        )
        .await
    );
}

/// Compare object definitions while discounting physical column order. Adoption
/// keeps the original positions of columns PHP or Avok added at different times.
async fn catalog(connection: &Connection) -> BTreeSet<(String, String, String, String)> {
    let rows = connection
        .query(CATALOG)
        .select_as::<(String, String, String, String)>()
        .await
        .unwrap();
    rows.into_iter()
        .map(|(category, namespace, relation, mut definition)| {
            if category == "column" {
                let mut fields: Vec<serde_json::Value> = serde_json::from_str(&definition).unwrap();
                fields.remove(1);
                definition = serde_json::to_string(&fields).unwrap();
            }
            (category, namespace, relation, definition)
        })
        .collect()
}

/// Only retired framework relations and rollback functions disappear.
async fn assert_retired_php_writes(connection: &Connection) {
    for name in PHP_FRAMEWORK_TABLES {
        assert!(
            connection
                .query("SELECT to_regclass($1) IS NULL")
                .bind(format!("public.{name}"))
                .scalar::<bool>()
                .await
                .unwrap()
                .unwrap(),
            "{name} still exists"
        );
    }
    assert!(
        scalar::<bool>(
            connection,
            "
        SELECT to_regprocedure('public.allocate_php_workspace_event_position()') IS NULL
           AND to_regprocedure('public.release_php_run_lease()') IS NULL
           AND to_regprocedure('public.sync_rollback_document_tokens()') IS NULL
           AND to_regprocedure('public.enforce_approval_quorum()') IS NULL
           AND NOT EXISTS (
               SELECT 1 FROM pg_attribute
               WHERE attrelid = 'public.documents'::regclass
                 AND attname = 'revision' AND NOT attisdropped
           )"
        )
        .await
    );
}

#[tokio::test]
async fn empty_installs_full_schema_and_records_one_baseline() {
    ScratchDatabase::run(|db| async move {
        assert_success(db.migrate());
        assert_success(db.migrate());
        assert_eq!(baseline_count(&db.connection).await, 1);
        assert_retired_php_writes(&db.connection).await;
        assert_approval_pin_schema(&db.connection).await;
        assert_scoped_file_versions(&db.connection).await;
        assert!(
            scalar::<bool>(
                &db.connection,
                "SELECT to_regclass('public.workspace_disks') IS NOT NULL"
            )
            .await
        );
        assert!(scalar::<bool>(&db.connection, "SELECT to_regclass('public.web_sessions') IS NOT NULL").await);
        assert_eq!(
            scalar::<i64>(
                &db.connection,
                "SELECT count(*) FROM pg_extension WHERE extname IN ('vector', 'pg_trgm')"
            )
            .await,
            2
        );
    })
    .await;
}

/// Operators and dev tooling often create the baseline's extensions before the
/// first migration, since `vector` needs superuser rights. Such a database is
/// still empty and must receive the full schema instead of a baseline mismatch.
#[tokio::test]
async fn empty_database_with_preinstalled_extensions_installs_full_schema() {
    ScratchDatabase::run(|db| async move {
        db.connection
            .query("CREATE EXTENSION vector; CREATE EXTENSION pg_trgm;")
            .unprepared()
            .await
            .unwrap();
        assert_success(db.migrate());
        assert_eq!(baseline_count(&db.connection).await, 1);
        assert!(scalar::<bool>(&db.connection, "SELECT to_regclass('public.web_sessions') IS NOT NULL").await);
    })
    .await;
}

/// An operator installs the extensions as superuser and hands the database to an
/// ordinary role. That role can neither create `vector` nor comment on extensions
/// it does not own, and its first migration must still install the full schema.
#[tokio::test]
async fn ordinary_role_installs_schema_beside_extensions_it_does_not_own() {
    ScratchDatabase::run(|db| async move {
        let role = format!("avok_role_{}", uuid::Uuid::new_v4().simple());
        // The identifier and password are wholly generated from a fixed prefix and hex.
        let setup = format!(
            "CREATE EXTENSION vector; CREATE EXTENSION pg_trgm;
             CREATE ROLE {role} LOGIN PASSWORD '{role}';
             DO $$ BEGIN EXECUTE format('ALTER DATABASE %I OWNER TO {role}', current_database()); END $$;"
        );
        db.connection.query(AssertSqlSafe(setup)).unprepared().await.unwrap();

        let migrated = db.migrate_as(&role, &role);
        let extensions_kept = scalar::<i64>(
            &db.connection,
            "SELECT count(*) FROM pg_extension e JOIN pg_roles r ON r.oid = e.extowner
             WHERE e.extname IN ('vector', 'pg_trgm') AND r.rolname = current_user",
        )
        .await;

        // Roles are cluster-wide, so remove this one before any assertion can panic.
        let cleanup = format!("REASSIGN OWNED BY {role} TO CURRENT_USER; DROP ROLE {role};");
        db.connection.query(AssertSqlSafe(cleanup)).unprepared().await.unwrap();

        assert_success(migrated);
        assert_eq!(extensions_kept, 2);
        assert_eq!(baseline_count(&db.connection).await, 1);
    })
    .await;
}

#[tokio::test]
async fn exact_php_schema_is_adopted_without_replacing_business_tables_or_history() {
    ScratchDatabase::run(|db| async move {
        load_php(&db.connection).await;
        // The adopted grant already carries a PHP-issued pin. Only Avok adds
        // the runtime slot index when the database changes hands.
        assert!(
            scalar::<bool>(
                &db.connection,
                "SELECT to_regclass('public.approval_requests_runtime_slot_idx') IS NULL"
            )
            .await
        );
        // PHP chat used both direct storage paths and references into Files.
        // The forward migration imports the former and reuses the latter.
        // The posted message owns the channel even when a staging value survives.
        db.connection
            .query(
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
            INSERT INTO public.approval_requests
                (id, workspace_id, requester_id, title, description, type, status, responded_by_id)
            VALUES ('old-trash', '12345678-0000-0000-0000-000000000001', 'old-agent',
                    'Trash', 'Old decision', 'trash', 'approved', 'old-human');
            INSERT INTO public.work_request_replays (scope_hash, payload_hash, body, expires_at)
                VALUES (repeat('b', 64), repeat('c', 64), '{"id":"old-task"}', '2030-01-01');
            UPDATE public.workspace_files SET purge_approval_id = 'old-missing-approval'
                WHERE id = 'old-file';
            UPDATE public.workspaces SET owner_id = 'old-human';
            "#,
            )
            .unprepared()
            .await
            .unwrap();
        let original_table = scalar::<i64>(&db.connection, "SELECT 'public.messages'::regclass::oid::bigint").await;
        assert_success(db.migrate());
        assert_eq!(
            scalar::<i64>(&db.connection, "SELECT 'public.messages'::regclass::oid::bigint").await,
            original_table
        );
        assert_eq!(baseline_count(&db.connection).await, 1);
        assert_retired_php_writes(&db.connection).await;
        assert_approval_pin_schema(&db.connection).await;
        assert_eq!(
            scalar::<String>(
                &db.connection,
                "SELECT exact_call FROM public.policy_grants WHERE agent_id = 'old-agent'"
            )
            .await,
            "a".repeat(64)
        );
        assert_scoped_file_versions(&db.connection).await;
        // Agents of an adopted workspace get a folder to write in as well.
        assert!(
            scalar::<bool>(
                &db.connection,
                "SELECT d.is_folder AND d.title = 'Shared' AND d.author_id = 'old-human' AND d.parent_id IS NULL
             FROM public.workspaces w JOIN public.documents d ON d.id = w.shared_document_folder_id",
            )
            .await
        );
        assert!(
            scalar::<bool>(
                &db.connection,
                "SELECT EXISTS (
                SELECT 1 FROM public.chat_attachments a JOIN public.workspace_files f ON f.id = a.file_id
                WHERE a.id = 'legacy-upload' AND a.message_id = 'old-message' AND a.channel_id = 'old-chat'
                    AND f.chat_attachment_only AND f.storage_disk = 'public'
            )",
            )
            .await
        );
        assert_eq!(
            scalar::<String>(
                &db.connection,
                "SELECT file_id FROM public.chat_attachments WHERE id = 'file-link'",
            )
            .await,
            "old-file"
        );
        assert_eq!(
            scalar::<i64>(
                &db.connection,
                "SELECT count(*) FROM public.chat_attachments WHERE id = 'unsupported-link'",
            )
            .await,
            0
        );

        // Preserve unimported uploads, prior decisions and replay receipts.
        // Old dangling purge links keep their original historical values.
        assert!(
            scalar::<bool>(
                &db.connection,
                "
            SELECT EXISTS (SELECT 1 FROM public.message_attachments WHERE id = 'unsupported-link')
               AND EXISTS (SELECT 1 FROM public.approval_requests WHERE id = 'old-trash'
                            AND type = 'trash' AND status = 'approved' AND responded_by_id = 'old-human')
               AND EXISTS (SELECT 1 FROM public.work_request_replays
                            WHERE scope_hash = repeat('b', 64) AND body::jsonb->>'id' = 'old-task')
               AND EXISTS (SELECT 1 FROM public.workspace_files WHERE id = 'old-file'
                            AND purge_approval_id = 'old-missing-approval')
        "
            )
            .await
        );

        let error = db
            .connection
            .query(
                "UPDATE public.workspace_files
            SET purge_approval_id = 'new-missing-approval' WHERE id = 'old-file'",
            )
            .statement()
            .await
            .unwrap_err();
        assert_eq!(
            error
                .downcast_ref::<DatabaseError>()
                .and_then(DatabaseError::as_server_error)
                .and_then(|error| error.constraint.as_deref()),
            Some("workspace_files_purge_approval_id_fkey")
        );

        // A non-UUID legacy owner is repaired from the file without dropping the version.
        assert!(
            scalar::<bool>(
                &db.connection,
                "SELECT workspace_id = '12345678-0000-0000-0000-000000000001'::uuid
                    AND content = 'old contents' AND content_hash = 'old-hash'
             FROM public.workspace_file_versions WHERE id = '12345678-0000-0000-0000-000000000008'"
            )
            .await
        );

        // Existing runtime writers can still insert a scoped message using
        // the channel and legacy timestamp columns after the forward migration.
        db.connection
            .query(
                r#"INSERT INTO public.messages (id, content, author_id, channel_id, "timestamp")
                VALUES ('legacy-write', 'New note', 'old-human', 'old-chat', '2026-12-01 10:37:31')"#,
            )
            .unprepared()
            .await
            .unwrap();
        assert!(
            scalar::<bool>(
                &db.connection,
                r#"SELECT workspace_id = '12345678-0000-0000-0000-000000000001'
                AND created_at = "timestamp" FROM public.messages WHERE id = 'legacy-write'"#,
            )
            .await
        );

        // Routine cursors still derive from Avok's write timestamp, including
        // the sentinel for undated imports.
        db.connection
            .query(
                "INSERT INTO public.tasks (id, workspace_id, title, requester_id, created_at)
             VALUES ('12345678-0000-0000-0000-000000000010',
                     '12345678-0000-0000-0000-000000000001', 'Routine history',
                     'old-human', '2026-12-01 10:37:30')",
            )
            .unprepared()
            .await
            .unwrap();
        assert!(
            scalar::<bool>(
                &db.connection,
                "
            SELECT routine_history_at = '2026-12-01 10:37:30' FROM public.tasks"
            )
            .await
        );
        db.connection
            .query("UPDATE public.tasks SET created_at = NULL")
            .statement()
            .await
            .unwrap();
        assert!(
            scalar::<bool>(
                &db.connection,
                "
            SELECT routine_history_at = '1970-01-01' FROM public.tasks"
            )
            .await
        );

        let adopted = catalog(&db.connection).await;
        ScratchDatabase::run(move |fresh| async move {
            assert_success(fresh.migrate());
            let installed = catalog(&fresh.connection).await;
            assert_eq!(
                (
                    adopted.difference(&installed).collect::<Vec<_>>(),
                    installed.difference(&adopted).collect::<Vec<_>>(),
                ),
                (vec![], vec![]),
                "fresh and adopted catalogs differ"
            );
        })
        .await;

        assert_eq!(
            historical_count(&db.connection).await,
            PHP_HISTORY.lines().count() as i64
        );
        assert!(scalar::<bool>(&db.connection, "SELECT to_regclass('public.web_jobs') IS NOT NULL").await);
    })
    .await;
}

#[tokio::test]
async fn partial_schema_is_refused() {
    ScratchDatabase::run(|db| async move {
        db.connection
            .query("CREATE TABLE public.workspaces (id uuid PRIMARY KEY)")
            .unprepared()
            .await
            .unwrap();
        assert_refused(&db).await;
    })
    .await;
}

#[tokio::test]
async fn unknown_migration_is_refused() {
    ScratchDatabase::run(|db| async move {
        load_php(&db.connection).await;
        db.connection
            .query("INSERT INTO public.migrations (migration, batch) VALUES ('unknown_migration', 99)")
            .unprepared()
            .await
            .unwrap();
        assert_refused(&db).await;
    })
    .await;
}

#[tokio::test]
async fn missing_trigram_index_is_refused() {
    ScratchDatabase::run(|db| async move {
        load_php(&db.connection).await;
        db.connection
            .query("DROP INDEX public.data_table_rows_data_text_trgm_idx")
            .unprepared()
            .await
            .unwrap();
        assert_refused(&db).await;
    })
    .await;
}
