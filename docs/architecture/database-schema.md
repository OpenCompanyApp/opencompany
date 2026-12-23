# Database schema

PostgreSQL holds all structured data. The schema is
[`initial.sql`](../../apps/avok/database/baseline/initial.sql) and
[`runtime.sql`](../../apps/avok/database/baseline/runtime.sql) plus the forward-only
[migrations](../../apps/avok/database/migrations). `avok migrate` applies them.

A new database gets the full baseline. An existing database from the former PHP application is adopted: the first
migration checks its tables and migration history against a recorded catalog, and stops if they differ. Later
migrations bring both to the same schema, and a regression test compares them.

## Tables in use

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

`migrations` also keeps the history rows of an adopted PHP database.

## Legacy tables

The application does not read or write these tables. An adopted database keeps their rows because they are the
customer's data; see [data sovereignty](../planning/data-sovereignty.md). A new database has them empty.

| Table | Data and treatment |
| --- | --- |
| `activities` | Historical workspace activity. Export with original actor and timestamp. Avok writes new workspace activity to `workspace_events`. |
| `activity_steps` | Legacy user activity progress. Export with original user IDs and timestamps. |
| `agent_conversations` | Legacy conversation titles and ownership. Export with the associated messages. |
| `agent_conversation_messages` | Legacy conversation text, attachments, calls, results and usage metadata. Export with the parent conversation and original ownership. |
| `connection_grants` | Legacy authorization records. Keep for audit and preserve grantor attribution when exporting. Any migration to current authorization needs a scope review before it can grant access. |
| `message_attachments` | Original chat attachment metadata. The messenger migration imports supported locators into `chat_attachments`. Keep the source, then migrate or export unresolved locators with their file bytes where available. |
| `vfs_operation_events` | Historical VFS operation audit. Export with original workspace, event and causality identifiers. |
| `web_usage_events` | Historical search and fetch usage. Export as workspace audit data, including the original actor and request metadata. |

## Rules the schema enforces

- A workspace event needs a positive position that is unique in its workspace. The event log assigns it under
  the workspace counter lock.
- A run that is not running cannot hold a lease.
- A document has an opaque `content_token` that changes with every stored change. It is the version that ETags and
  the VFS compare.
- Embeddings of different widths can exist side by side, each with its own vector index.
