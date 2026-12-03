# Avok post-cutover schema inventory

GIN-2890 inventories every application table declared in
[`database/baseline/initial.sql`](../../apps/avok/database/baseline/initial.sql),
[`database/baseline/runtime.sql`](../../apps/avok/database/baseline/runtime.sql), the
[independent PHP fixture](../../apps/avok/tests/fixtures/php-schema.sql), and the
[forward migrations](../../apps/avok/database/migrations), plus the framework-created
`migrations` repository. The audit checked Avok's ORM table declarations, raw SQL,
framework store settings, and migration-only references. PostgreSQL extension objects
are outside this application inventory.

PHP-era adoption still verifies the original catalog and history before the cleanup
migrations run. The forward migrations also reconcile fresh and adopted schemas. The table drops use PostgreSQL's `RESTRICT` behavior so an
unexpected dependency stops the migration. The baseline regression test compares
object definitions across both paths, allowing for existing column order and
preserving migration history.

## A. Used by Avok

| Owner or use | Tables |
| --- | --- |
| Identity and credentials | `identity_device_grants`, `identity_tokens`, `password_reset_tokens`, `user_external_identities`, `users` |
| Workspace administration | `app_settings`, `workspace_disks`, `workspace_invitations`, `workspace_members`, `workspaces` |
| Agent provisioning and runtime | `agent_creation_receipts`, `agent_permissions`, `agent_runs`, `agent_tool_executions`, `conversation_summaries`, `llm_usage_events`, `task_steps`, `tasks` |
| Reviews and authorization | `approval_decisions`, `approval_requests`, `authorization_ledger_entries`, `policy_grants` |
| Chat | `channel_members`, `channels`, `chat_attachments`, `direct_messages`, `message_reactions`, `messages` |
| Calendar | `calendar_event_attendees`, `calendar_events`, `calendar_feeds` |
| Documents | `document_attachments`, `document_comments`, `document_permissions`, `document_versions`, `documents` |
| Memory index | `document_chunks`, `embedding_cache` |
| Files | `workspace_file_versions`, `workspace_files` |
| Tables and Lists | `data_table_columns`, `data_table_row_versions`, `data_table_rows`, `data_table_views`, `data_tables`, `list_item_collaborators`, `list_item_comments`, `list_items`, `list_statuses`, `list_templates` |
| Events and notifications | `notifications`, `workspace_event_logs`, `workspace_event_retired_namespaces`, `workspace_events` |
| Routines | `routine_script_revisions`, `routines` |
| Integrations and provider credentials | `ai_gateway_api_keys`, `codex_device_attempts`, `codex_tokens`, `connections`, `integration_settings`, `mcp_oauth_attempts`, `mcp_servers`, `vault_secrets` |
| Telegram | `telegram_conversations`, `telegram_deliveries`, `telegram_integration_profiles`, `telegram_interactions`, `telegram_message_mappings`, `telegram_subscriptions`, `telegram_update_receipts` |
| Governed writes and retry state | `api_request_replays`, `change_records`, `vfs_idempotency_keys`, `vfs_shell_sessions`, `work_request_replays` |
| Framework runtime | `migrations`, `web_cache`, `web_cache_locks`, `web_failed_jobs`, `web_job_batch_jobs`, `web_job_batches`, `web_jobs`, `web_sessions` |

Avok reads and writes `password_reset_tokens` through its account repository.
Its migrator continues to use `migrations`, which also preserves historical PHP entries.
The read-only `work_request_replays` lookup still supports unexpired adopted receipts.
The cleanup removes the advisory lock that coordinated with a running PHP writer.

The convergence migration retains the PHP-era attachment and replay schemas,
keeps the pagination indexes Avok can use, and drops the coalesced message date
index superseded by Avok's non-null message creation date. Purge foreign keys
enforce new references without invalidating existing rows with dangling links.

## B. Retired PHP framework tables

| Dropped table | Purpose and Avok equivalent |
| --- | --- |
| `cache` | PHP cache entries. Avok uses `web_cache`. |
| `cache_locks` | PHP cache locks. Avok uses `web_cache_locks`. |
| `failed_jobs` | PHP queue failure diagnostics. Avok uses `web_failed_jobs`. |
| `job_batches` | PHP queue batch counters. Avok uses `web_job_batches` and `web_job_batch_jobs`. |
| `jobs` | Serialized PHP queue work. Avok uses `web_jobs`. Durable records such as runs and deliveries are stored in their own tables. |
| `sessions` | PHP login sessions. Avok uses `web_sessions`. |
| `telescope_entries` | Telescope framework diagnostics. |
| `telescope_entries_tags` | Tags for Telescope diagnostics. |
| `telescope_monitoring` | Telescope's monitoring configuration. |

The supported PHP catalog has no Pulse tables or Sanctum `personal_access_tokens` table.

## C. Retained legacy business and user data

These tables have no Avok runtime readers or writers. Keep their rows and constraints
under the [data sovereignty requirements](../planning/data-sovereignty.md).

| Retained table | Data and recommended treatment |
| --- | --- |
| `activities` | Historical workspace activity. Export with original actor and timestamp. Avok writes new workspace activity to `workspace_events`. |
| `activity_steps` | Legacy user activity progress. Export with original user IDs and timestamps. |
| `agent_conversations` | Legacy conversation titles and ownership. Export with the associated messages. |
| `agent_conversation_messages` | Legacy conversation text, attachments, calls, results and usage metadata. Export with the parent conversation and original ownership. |
| `connection_grants` | Legacy authorization records. Keep for audit and preserve grantor attribution when exporting. Any migration to current authorization needs a scope review before it can grant access. |
| `message_attachments` | Original chat attachment metadata. The messenger migration imports supported locators into `chat_attachments`. Keep the source, then migrate or export unresolved locators with their file bytes where available. |
| `vfs_operation_events` | Historical VFS operation audit. Export with original workspace, event and causality identifiers. |
| `web_usage_events` | Historical search and fetch usage. Export as workspace audit data, including the original actor and request metadata. |

## Rollback write adapters

- Workspace events require a positive explicit position. Avok's event log reserves it
  under the workspace counter lock. Adopted events keep their positions and private
  payloads, and rows without a trusted audience stay outside realtime projections.
- Run transitions clear leases atomically. The existing lease-shape constraint
  rejects a non-running run with a lease.
- The routine-history trigger and check still derive the cursor key from `created_at`.
  Keeping them avoids a table rewrite and preserves the sentinel for undated rows.
- Documents use `content_token`. The migration removes the PHP revision column and
  its synchronization trigger. Existing tokens and saved document versions survive.
- The Work resolver checks quorum and administrator participation under its lock
  and records decisions before finalizing the approval. Existing trash requests,
  historical single-reviewer decisions and exact-call policy grant pins remain valid.
- Avok supports mixed embedding widths across workspaces. Per-width vector indexes
  stay, and the migration retires the PHP-specific typmod handling from the runtime
  index helper. If PHP restored a width pin during rollback, the migration removes
  it once and preserves the vector values.

## Root artifacts

The root JavaScript bundle, two assistant-chat screenshots, and the unused
`.kosmokrator/config.yaml` are removed. Historical research notes mention the
bundle and screenshots as stray artifacts. No document embeds or links the
screenshots. The active Avok, SPA, build, and development configuration stays
in its current location.
