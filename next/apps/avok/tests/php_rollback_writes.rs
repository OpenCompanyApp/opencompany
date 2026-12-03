//! Exercise rollback writes after adopting the PHP fixture without launching PHP.

#[path = "support/php_schema.rs"]
mod php_schema;
mod support;

use std::time::Duration;

use app::{
    domains::events::{Actor, ActorType, EventAudience, EventEnvelope, EventLog},
    models::workspace_scope::WorkspaceScope,
};
use laravel::db::sqlx::{self, PgConnection, PgPool};
use support::ScratchDatabase;
use uuid::Uuid;

const WORKSPACE: Uuid = Uuid::from_u128(1);
const PHP_EVENT: &str = "
    INSERT INTO public.workspace_events
        (id, workspace_id, type, source, source_ref, subject, actor_type, actor_id,
         occurred_at, recorded_at, idempotency_key, payload, causality_id, parent_event_id, depth, run_id)
    VALUES ($1, $2, 'rollback.recorded', 'php', NULL, NULL, 'human', 'owner',
        '2026-12-03 02:00:00', '2026-12-03 02:00:00', $3, '{\"private\":true}',
        gen_random_uuid(), NULL, 0, NULL)
    RETURNING position";

/// Match EventLog::record's Eloquent insert, including its private payload.
async fn append_php(connection: &mut PgConnection, key: &str) -> i64 {
    sqlx::query_scalar(PHP_EVENT)
        .bind(Uuid::new_v4())
        .bind(WORKSPACE)
        .bind(key)
        .fetch_one(connection)
        .await
        .unwrap()
}

fn avok_event() -> EventEnvelope {
    EventEnvelope::new(
        "task.updated".parse().unwrap(),
        "tasks".parse().unwrap(),
        Actor {
            kind: ActorType::System,
            id: None,
        },
        EventAudience::Workspace,
    )
}

/// Both writers wait for the other writer's transaction. An aborted PHP
/// insert rolls back both the entry and the reserved position.
async fn check_interleaved_events(db: &ScratchDatabase) {
    let scope = WorkspaceScope::new(WORKSPACE);
    let avok = db.connection();
    let log = EventLog::default();
    let mut php = db.pool.begin().await.unwrap();
    assert_eq!(append_php(&mut php, "php-first").await, 1);

    let mut avok_tx = avok.begin().await.unwrap();
    {
        let rust_waiting = log.append(&scope, avok_event(), &mut avok_tx);
        tokio::pin!(rust_waiting);
        assert!(
            tokio::time::timeout(Duration::from_millis(100), &mut rust_waiting)
                .await
                .is_err()
        );
        php.commit().await.unwrap();
        assert_eq!(rust_waiting.await.unwrap().cursor.position(), 2);
    }

    let mut php = db.pool.begin().await.unwrap();
    {
        let php_waiting = append_php(&mut php, "php-after-avok");
        tokio::pin!(php_waiting);
        assert!(
            tokio::time::timeout(Duration::from_millis(100), &mut php_waiting)
                .await
                .is_err()
        );
        avok_tx.commit().await.unwrap();
        assert_eq!(php_waiting.await, 3);
    }
    php.rollback().await.unwrap();
    let mut php = db.pool.acquire().await.unwrap();
    assert_eq!(append_php(&mut php, "php-committed").await, 3);

    let rows = sqlx::query_as::<_, (i64, bool)>(
        "SELECT position, (audience IS NULL AND route IS NULL AND public_payload IS NULL)
         FROM public.workspace_events WHERE workspace_id = $1 ORDER BY position",
    )
    .bind(WORKSPACE)
    .fetch_all(&db.pool)
    .await
    .unwrap();
    assert_eq!(rows, vec![(1, true), (2, false), (3, true)]);
    assert!(check(&db.pool, "SELECT position = 3 AND retention_floor = 0 FROM workspace_event_logs WHERE workspace_id = '00000000-0000-0000-0000-000000000001'").await);
}

async fn check(pool: &PgPool, sql: &'static str) -> bool {
    sqlx::query_scalar(sql).fetch_one(pool).await.unwrap()
}

/// Execute PHP-shaped inserts and updates against the adopted database.
async fn write(pool: &PgPool, sql: &'static str) {
    sqlx::raw_sql(sql).execute(pool).await.unwrap();
}

#[tokio::test]
async fn php_can_write_after_avok_adopts_its_database() {
    ScratchDatabase::run(|db| async move {
        php_schema::load_php(&db.pool).await;
        let output = db.migrate();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );

        write(
            &db.pool,
            "INSERT INTO workspaces (id, name, slug) VALUES
            ('00000000-0000-0000-0000-000000000001', 'Owner', 'rollback'),
            ('00000000-0000-0000-0000-000000000002', 'Other', 'other');
         INSERT INTO users (id, name, type, workspace_id) VALUES
            ('owner', 'Owner', 'human', NULL),
            ('agent', 'Agent', 'agent', '00000000-0000-0000-0000-000000000001');",
        )
        .await;

        check_interleaved_events(&db).await;
        check_chat_writes(&db.pool).await;
        check_run_writes(&db.pool).await;
        check_content_writes(&db.pool).await;
        check_settings_writes(&db.pool).await;
    })
    .await;
}

/// Chat writes and cursor timestamps retain the PHP column lists and values.
async fn check_chat_writes(pool: &PgPool) {
    write(pool, r#"
        INSERT INTO channels (id, name, type, workspace_id, created_at, updated_at)
            VALUES ('chat', 'DM', 'dm', '00000000-0000-0000-0000-000000000001', now(), now());
        INSERT INTO channel_members (id, channel_id, user_id, joined_at)
            VALUES (gen_random_uuid(), 'chat', 'owner', '2026-12-03 02:00:00');
        INSERT INTO direct_messages (id, channel_id, user1_id, user2_id, workspace_id, participant_key)
            VALUES ('dm', 'chat', 'owner', 'agent', '00000000-0000-0000-0000-000000000001', 'agent:owner');
        INSERT INTO messages (id, channel_id, author_id, content, "timestamp", created_at, updated_at)
            VALUES ('parent', 'chat', 'owner', 'hello', '2026-12-03 02:00:00', '2026-12-03 02:00:00', now());
        INSERT INTO messages (id, channel_id, author_id, content, reply_to_id, "timestamp")
            VALUES ('reply', 'chat', 'agent', 'hello back', 'parent', '2026-12-03 02:00:01');
        UPDATE messages SET content = 'edited', updated_at = '2026-12-03 02:00:02' WHERE id = 'reply';
        UPDATE channels SET last_message_at = '2026-12-03 02:00:01' WHERE id = 'chat';
        UPDATE direct_messages SET last_message_at = '2026-12-03 02:00:01' WHERE id = 'dm';
        UPDATE channel_members SET last_read_at = '2026-12-03 02:00:02' WHERE channel_id = 'chat' AND user_id = 'owner';
    "#).await;
    assert!(check(pool, r#"SELECT messages.workspace_id = channels.workspace_id
        AND messages.created_at = messages."timestamp" AND messages.content = 'edited'
        AND messages.reply_to_id = 'parent'
        AND channels.last_message_at = messages."timestamp"
        AND channel_members.last_read_at = messages.updated_at
        AND direct_messages.last_message_at = channels.last_message_at
        FROM messages JOIN channels ON channels.id = messages.channel_id
        JOIN channel_members ON channel_members.channel_id = channels.id
        JOIN direct_messages ON direct_messages.channel_id = channels.id WHERE messages.id = 'reply'"#).await);
}

/// Task replication copies Avok's extra column. Cancellation via PHP fences
/// a lease left by a stopped Avok worker before the old CHECK is evaluated.
async fn check_run_writes(pool: &PgPool) {
    write(pool, "
        INSERT INTO tasks (id, workspace_id, title, requester_id, agent_id, created_at, updated_at)
            VALUES ('00000000-0000-0000-0000-000000000010', '00000000-0000-0000-0000-000000000001',
                'Task', 'owner', 'agent', '2026-12-03 02:00:00', now());
        INSERT INTO agent_runs (id, workspace_id, task_id, agent_id, kind, status, created_at, updated_at)
            VALUES ('00000000-0000-0000-0000-000000000011', '00000000-0000-0000-0000-000000000001',
                '00000000-0000-0000-0000-000000000010', 'agent', 'assigned_task', 'queued', now(), now());
        UPDATE agent_runs SET status = 'running', heartbeat_at = now(), updated_at = now();
        -- Arrange a run acquired by Avok before switching images.
        UPDATE agent_runs SET lease_token = gen_random_uuid(), lease_until_epoch = 10000000000;
        UPDATE agent_runs SET heartbeat_at = now(), updated_at = now();
    ").await;
    assert!(
        check(
            pool,
            "SELECT lease_token IS NOT NULL AND lease_until_epoch IS NOT NULL
        AND NOT resume_attempt FROM agent_runs"
        )
        .await
    );
    write(pool, "
        UPDATE agent_runs SET status = 'cancelled', cancel_requested_at = now(), updated_at = now();
        INSERT INTO tasks (id, workspace_id, title, requester_id, agent_id, status,
            routine_history_at, created_at, updated_at)
            SELECT '00000000-0000-0000-0000-000000000012', workspace_id, title, requester_id, agent_id,
                'pending', routine_history_at, '2026-12-03 02:01:00', '2026-12-03 02:01:00'
            FROM tasks WHERE id = '00000000-0000-0000-0000-000000000010';
    ").await;
    assert!(
        check(
            pool,
            "SELECT status = 'cancelled' AND lease_token IS NULL
        AND lease_until_epoch IS NULL FROM agent_runs"
        )
        .await
    );
    assert!(
        check(
            pool,
            "SELECT routine_history_at = '2026-12-03 02:01:00'
        FROM tasks WHERE id = '00000000-0000-0000-0000-000000000012'"
        )
        .await
    );
    write(
        pool,
        "UPDATE tasks SET created_at = NULL WHERE id = '00000000-0000-0000-0000-000000000012'",
    )
    .await;
    assert!(
        check(
            pool,
            "SELECT routine_history_at = '1970-01-01' FROM tasks
        WHERE id = '00000000-0000-0000-0000-000000000012'"
        )
        .await
    );
}

/// PHP scopes hierarchy, version, and index writes through the same parents.
/// Its revision changes must invalidate an Avok token even within one second.
async fn check_content_writes(pool: &PgPool) {
    write(pool, "
        INSERT INTO documents (id, workspace_id, title, content, author_id, is_folder, revision)
            VALUES ('folder', '00000000-0000-0000-0000-000000000001', 'Folder', '', 'owner', true, gen_random_uuid());
        INSERT INTO documents (id, workspace_id, title, content, author_id, parent_id, revision)
            VALUES ('doc', '00000000-0000-0000-0000-000000000001', 'Document', 'old', 'owner', 'folder', gen_random_uuid());
        UPDATE documents SET content_token = repeat('a', 64) WHERE id = 'doc';
        UPDATE documents SET content = 'new', revision = '00000000-0000-0000-0000-000000000015',
            updated_at = '2026-12-03 02:00:00' WHERE id = 'doc';
        INSERT INTO document_comments (id, document_id, author_id, content, parent_id)
            VALUES ('comment', 'doc', 'owner', 'note', NULL), ('comment-reply', 'doc', 'agent', 'reply', 'comment');
        INSERT INTO document_attachments (id, document_id, filename, original_name, mime_type, size, url, uploaded_by_id)
            VALUES ('attachment', 'doc', 'note.txt', 'note.txt', 'text/plain', 3, 'documents/note.txt', 'owner');
        INSERT INTO workspace_files (id, workspace_id, name, owner_id, is_folder)
            VALUES ('file-folder', '00000000-0000-0000-0000-000000000001', 'Folder', 'owner', true);
        INSERT INTO workspace_files (id, workspace_id, name, owner_id, parent_id)
            VALUES ('file', '00000000-0000-0000-0000-000000000001', 'File', 'owner', 'file-folder');
    ").await;
    // PDO sends workspace UUIDs as strings, including for the version column
    // whose database type changed from varchar to UUID.
    sqlx::query("INSERT INTO workspace_file_versions
        (id, workspace_id, workspace_file_id, version_number, name, content, content_hash, author_id)
        VALUES (gen_random_uuid(), $1::uuid, 'file', 1, 'File', 'old', 'hash', 'owner')")
        .bind(WORKSPACE.to_string())
        .execute(pool).await.unwrap();
    assert!(
        check(
            pool,
            "SELECT content_token = encode(sha256(uuid_send(revision)), 'hex')
        AND content = 'new' AND parent_id = 'folder' FROM documents WHERE id = 'doc'"
        )
        .await
    );
    assert!(
        check(
            pool,
            "SELECT file_id IS NULL FROM document_attachments WHERE id = 'attachment'"
        )
        .await
    );
    assert!(check(pool, "SELECT NOT chat_attachment_only AND NOT document_attachment_only AND purge_started_at IS NULL
        AND parent_id = 'file-folder' AND v.workspace_id = f.workspace_id
        FROM workspace_files f JOIN workspace_file_versions v ON v.workspace_file_id = f.id").await);

    write(pool, "
        SELECT public.prepare_memory_vector(2);
        INSERT INTO document_chunks
            (id, workspace_id, document_id, content, content_hash, embedding, collection, chunk_index)
            VALUES (gen_random_uuid(), '00000000-0000-0000-0000-000000000001', 'doc', 'new', 'hash', '[1,2,3]', 'general', 0);
        INSERT INTO embedding_cache (id, workspace_id, provider, model, embedding)
            VALUES ('cache', '00000000-0000-0000-0000-000000000001', 'test', 'model', '[1,2,3]'),
                   ('other-key', '00000000-0000-0000-0000-000000000002', 'test', 'model', '[1,2]');
        UPDATE embedding_cache SET embedding = '[3,2,1]' WHERE id = 'cache';
    ").await;
    assert!(
        check(
            pool,
            "SELECT vector_dims(embedding) = 3 AND source_fingerprint IS NULL
        AND embedding_space IS NULL AND search_vector IS NOT NULL
        AND to_regclass('document_chunks_vector_2_idx') IS NOT NULL FROM document_chunks"
        )
        .await
    );
    assert!(
        check(
            pool,
            "SELECT embedding::text = '[3,2,1]' FROM embedding_cache WHERE id = 'cache'"
        )
        .await
    );
}

/// Shared settings, notifications and connector persistence rely on existing
/// constraints, defaults, and generated fields absent from PHP insert lists.
async fn check_settings_writes(pool: &PgPool) {
    write(pool, "
        UPDATE users SET current_task = 'task', sleeping_reason = 'reason', status = 'paused' WHERE id = 'agent';
        INSERT INTO vfs_idempotency_keys (id, workspace_id, agent_id, idempotency_key, operation, path, expires_at)
            VALUES (gen_random_uuid(), '00000000-0000-0000-0000-000000000001', 'agent', 'retry', 'write', '/doc', now());
        UPDATE vfs_idempotency_keys SET result = '{\"success\":true}' WHERE agent_id = 'agent';
        INSERT INTO policy_grants (id, workspace_id, agent_id, tool_slug, scope, exact_call)
            VALUES (gen_random_uuid(), '00000000-0000-0000-0000-000000000001', 'agent', 'vfs_write', 'always', repeat('a', 64));
        INSERT INTO approval_requests (id, workspace_id, requester_id, title, description, type, status, expires_at)
            VALUES ('approval', '00000000-0000-0000-0000-000000000001', 'agent', 'Purge', 'Purge', 'purge', 'pending', now());
        UPDATE approval_requests SET status = 'expired' WHERE id = 'approval';
        INSERT INTO data_tables (id, workspace_id, name, created_by)
            VALUES (gen_random_uuid(), '00000000-0000-0000-0000-000000000001', 'Table', 'owner');
        INSERT INTO routines (id, workspace_id, name, cron_expression)
            VALUES ('routine', '00000000-0000-0000-0000-000000000001', 'Routine', '* * * * *');
        UPDATE routines SET deleted_at = now(), purge_approval_id = 'approval' WHERE id = 'routine';
        UPDATE data_tables SET deleted_at = now(), purge_approval_id = 'approval';
        UPDATE workspace_files SET deleted_at = now(), purge_approval_id = 'approval' WHERE id = 'file';
        INSERT INTO list_templates (id, workspace_id, name, default_title, created_by_id)
            VALUES ('template', '00000000-0000-0000-0000-000000000001', 'Template', 'Title', 'owner');
        UPDATE list_templates SET usage_count = usage_count + 1 WHERE id = 'template';
        INSERT INTO notifications (id, workspace_id, user_id, type, title, message, created_at, updated_at)
            VALUES ('notice', '00000000-0000-0000-0000-000000000001', 'owner', 'message', 'New', 'New',
                '2026-12-03 02:00:00', '2026-12-03 02:00:00');
        UPDATE notifications SET is_read = true, updated_at = now() WHERE id = 'notice';
        INSERT INTO mcp_servers (id, workspace_id, name, slug, url)
            VALUES ('server', '00000000-0000-0000-0000-000000000001', 'Server', 'server', 'https://example.test/mcp');
        UPDATE mcp_servers SET enabled = true WHERE id = 'server';
        INSERT INTO connections (id, workspace_id, kind, name, ownership)
            VALUES (gen_random_uuid(), '00000000-0000-0000-0000-000000000001', 'storage', 'Storage', 'shared');
    ").await;
    assert!(
        check(
            pool,
            "SELECT inbox_at = created_at AND is_read FROM notifications"
        )
        .await
    );
    assert!(check(pool, "SELECT usage_count = 1 FROM list_templates").await);
    assert!(
        check(
            pool,
            "SELECT enabled AND tool_pins = '{}'::jsonb AND NOT oauth_configured
        AND trust_revision IS NOT NULL FROM mcp_servers"
        )
        .await
    );
    assert!(check(pool, "SELECT mcp_server_id IS NULL FROM connections").await);
    check_telegram_writes(pool).await;
}

/// PHP Telegram delivery rows continue to carry the legacy timestamp and state.
async fn check_telegram_writes(pool: &PgPool) {
    write(pool, "
        INSERT INTO integration_settings (id, workspace_id, integration_id, config)
            VALUES ('telegram', '00000000-0000-0000-0000-000000000001', 'telegram', 'fixture');
        INSERT INTO telegram_conversations (id, workspace_id, integration_setting_id, channel_id, chat_id)
            VALUES ('00000000-0000-0000-0000-000000000020', '00000000-0000-0000-0000-000000000001',
                'telegram', 'chat', '1');
        INSERT INTO telegram_update_receipts (id, workspace_id, integration_setting_id, update_id,
            payload_hash, payload, received_at)
            VALUES (gen_random_uuid(), '00000000-0000-0000-0000-000000000001',
                'telegram', '1', 'hash', '{}', now());
        INSERT INTO telegram_message_mappings (id, workspace_id, integration_setting_id, telegram_conversation_id,
            message_id, channel_id, chat_id, telegram_message_id)
            VALUES (gen_random_uuid(), '00000000-0000-0000-0000-000000000001', 'telegram',
                '00000000-0000-0000-0000-000000000020', 'parent', 'chat', '1', '2');
        INSERT INTO telegram_deliveries (id, workspace_id, integration_setting_id, chat_id, created_at, updated_at)
            VALUES (gen_random_uuid(), '00000000-0000-0000-0000-000000000001',
                'telegram', '1', '2026-12-03 02:00:00', now());
        UPDATE telegram_deliveries SET status = 'sent', sent_at = '2026-12-03 02:00:01' WHERE chat_id = '1';
    ").await;
    assert!(
        check(
            pool,
            "SELECT delivery_history_at = created_at AND avok_key IS NULL
        AND available_at IS NULL AND status = 'sent' FROM telegram_deliveries"
        )
        .await
    );
    assert!(
        check(
            pool,
            "SELECT media_attempts = 0 AND media_state IS NULL FROM telegram_message_mappings"
        )
        .await
    );
    assert!(
        check(
            pool,
            "SELECT avok_event IS NULL AND available_at IS NULL FROM telegram_update_receipts"
        )
        .await
    );
}

/// PHP's single responder columns remain writable, and cannot settle an
/// Avok quorum prematurely. The SPA's PHP trash migration can precede adoption.
#[tokio::test]
async fn php_approval_writes_work_after_adopting_the_spa_trash_schema() {
    ScratchDatabase::run(|db| async move {
        php_schema::load_php(&db.pool).await;
        write(&db.pool, "
            ALTER TABLE approval_requests DROP CONSTRAINT approval_requests_type_check;
            ALTER TABLE approval_requests ADD CONSTRAINT approval_requests_type_check
                CHECK (type IN ('budget', 'action', 'spawn', 'access', 'purge', 'trash'));
            INSERT INTO migrations (migration, batch) VALUES ('2026_12_03_180000_add_governed_trash_approvals', 4);
            INSERT INTO workspaces (id, name, slug)
                VALUES ('00000000-0000-0000-0000-000000000001', 'Owner', 'rollback');
            INSERT INTO users (id, name, type) VALUES ('owner', 'Owner', 'human'), ('requester', 'Requester', 'human');
            INSERT INTO approval_requests (id, workspace_id, requester_id, title, description, type)
                VALUES ('before', '00000000-0000-0000-0000-000000000001', 'requester', 'Trash', 'Trash', 'trash');
        ").await;
        let output = db.migrate();
        assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
        write(&db.pool, "
            INSERT INTO approval_requests (id, workspace_id, requester_id, title, description, type)
                VALUES ('after', '00000000-0000-0000-0000-000000000001', 'requester', 'Trash', 'Trash', 'trash');
            UPDATE approval_requests SET status='approved', responded_by_id='owner', responded_at=now()
                WHERE id IN ('before', 'after');
            INSERT INTO approval_requests (id, workspace_id, requester_id, title, description, type, required_approvals)
                VALUES ('quorum', '00000000-0000-0000-0000-000000000001', 'requester', 'Purge', 'Purge', 'purge', 2);
        ").await;
        assert!(check(&db.pool, "SELECT count(*) = 2 FROM approval_requests
            WHERE type='trash' AND status='approved' AND required_approvals=1").await);
        let bypass = sqlx::query("UPDATE approval_requests
            SET status='approved', responded_by_id='owner', responded_at=now() WHERE id='quorum'")
            .execute(&db.pool).await.unwrap_err();
        assert_eq!(bypass.as_database_error().unwrap().code().as_deref(), Some("23514"));
    }).await;
}
