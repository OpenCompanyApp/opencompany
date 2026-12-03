# Avok takeover rehearsal · 2026-12-03

**Gate 4 is blocked.** Avok adopted a populated PHP worktree copy and passed the API and live agent smoke. PHP read the Avok writes from the same database. PHP's event writer failed after the Rust migration made `workspace_events.position` mandatory.

## Source and scope

The main checkout on rz resolved to `opencompany` via `dev db name`. The connection failed with `database "opencompany" does not exist`, and the local backup directory had no main database dump.

The fallback was the populated SPA cutover worktree database `opencompany__t3_a8df73d6_d4d5911a38a9879b` (24,368,819 bytes, about 23.2 MiB). It held one workspace, six user rows including one agent, three channels, 52 messages, and 22 documents. The rehearsal used a read-only `pg_dump -Fc` of that source and `pg_restore --exit-on-error` into the new `avok_rehearsal` database created by the Avok `dev` sidecar. The restored database occupied 24,434,355 bytes. The source received no writes.

The rz PostgreSQL inventory showed 34 OpenCompany T3 worktree databases, including the fallback and this rehearsal's PHP worktree, nine other OpenCompany worktree/test copies, one separately named OpenCompany test fixture, and 28 Avok test databases. There was no rz-local database or registered project identified as a separate demo or production instance. Other worktrees were inventoried through catalog and count queries. Coverage was limited to the selected source on rz, and the owner dev and demo databases still need confirmed rehearsal sources.

## Takeover

Avok and the standalone Vue client were built from `1f6aad38c4bb96d992ebac62bfd1dcc8b7bde461`. The build used the pinned Ruby engine, the shared Cargo target with four build jobs, and a standalone SPA build served through `SPA_DIST_DIR`. The main checkout's PHP revision was `a727170990fc5b0389970cd50eab1413a4abd9b5`. These results apply to the pinned Avok build. Main advanced during the rehearsal, including an additional MCP authorization migration.

1. The first `avok migrate --force` rejected the restored copy with `Database does not match the empty or current PHP schema baseline.` The persisted catalog and 140 history rows matched the source after the failure. There were no partial Avok changes.
2. The copied PHP schema was two migrations behind the frozen baseline. On `avok_rehearsal` only, PHP applied `2026_12_02_230003_add_chat_effective_time_cursor_index` and `2026_12_02_230004_add_exact_call_to_policy_grants` (IDs 141–142, batch 5). The resulting catalog matched `php-catalog.tsv` byte for byte, and the retry accepted the full 142-name PHP history.
3. The second `avok migrate --force` applied 27 Rust migrations. All 142 PHP migration rows retained their original IDs, names, and batches. Avok appended IDs 143–169 in batch 6.
4. The Avok web process ran through its own `dev` proxy registration. A queue worker handled the synthetic workspace's jobs. The scheduler stayed off to avoid running existing copied routines.

### Schema and history changes

The baseline migration `2026_12_02_000000_adopt_php_schema` adds seven runtime tables and its history row. The [runtime DDL](../../next/apps/avok/database/baseline/runtime.sql) defines their indexes and the two sequences for jobs and failed jobs.

| Baseline tables |
| --- |
| `web_sessions`, `web_cache`, `web_cache_locks` |
| `web_jobs`, `web_failed_jobs`, `web_job_batches`, `web_job_batch_jobs` |

The later migrations add nine more tables, `agent_creation_receipts`, `api_request_replays`, `chat_attachments`, `codex_device_attempts`, `identity_device_grants`, `identity_tokens`, `vfs_shell_sessions`, `workspace_event_logs`, and `workspace_event_retired_namespaces`. They also change shared column definitions, constraints, indexes, functions, and triggers. For example, the messenger migration backfills message and DM workspace IDs and message creation timestamps. All 52 copied messages had a workspace ID after adoption. The event migration backfills positions and initializes workspace counters. The source workspace had zero events, so the rehearsal did not exercise backfilling existing event rows.

The [catalog delta](assets/avok-takeover-rehearsal-2026-12-03/catalog-delta.tsv) records all 278 added definitions and 22 replaced or removed definitions using Avok's own catalog query, immediately before and after the successful Rust migrate. The delta contains schema definitions only.

<details>
<summary>Appended Rust migration history</summary>

```text
id   migration                                        batch
143  2026_12_02_000000_adopt_php_schema                6
144  2026_12_02_000010_create_identity_credentials     6
145  2026_12_02_000100_add_runtime_leases              6
146  2026_12_02_002833_messenger                       6
147  2026_12_02_002866_agent_provisioning              6
148  2026_12_02_002872_vfs_shell_sessions              6
149  2026_12_02_002873_scope_vfs_replay_keys           6
150  2026_12_02_150100_workspace_event_positions       6
151  2026_12_02_153100_retired_event_namespaces        6
152  2026_12_02_163400_document_content_tokens         6
153  2026_12_02_163401_document_files                  6
154  2026_12_02_163402_scope_document_hierarchy        6
155  2026_12_02_163865_files_trash                     6
156  2026_12_02_163867_work_activity_order             6
157  2026_12_02_163869_codex_attempts                  6
158  2026_12_02_230000_list_template_usage             6
159  2026_12_02_230002_table_trash                     6
160  2026_12_02_230003_api_request_replays             6
161  2026_12_02_230004_allow_paused_agent_status       6
162  2026_12_02_230005_account_inbox_order             6
163  2026_12_02_232869_routine_trash                   6
164  2026_12_02_232870_routine_history_order           6
165  2026_12_02_232873_pin_approval_grants             6
166  2026_12_02_232874_governed_purge                  6
167  2026_12_02_232874_telegram_pipeline               6
168  2026_12_02_232875_memory_index                    6
169  2026_12_03_000000_telegram_delivery_history_order 6
```

</details>

## Avok smoke

A rehearsal-only user with a PHP bcrypt password signed in via Avok. The authenticated API returned HTTP 200 for the copied workspace and its three channels, message pages (0, 25 and 1 entries), 22 documents, one table, two file entries, two routines, six approvals, and one MCP integration. File checks covered metadata. The rehearsal did not copy file blobs or call the copied MCP integration.

In a new synthetic workspace on the same database, POST created a chat message and a Markdown document (201 each). POST created a table, column, and row (201 each), and PATCH changed the row value (200). Subsequent GETs returned all three marker values.

A synthetic agent used GLM 5.1 from the rz checkout's configured provider. Its DM queued a run, the worker completed the run, and the durable tool ledger recorded a completed `vfs_exec` for the read-only `pwd` prompt. The agent delivered one reply and the Rust queue recorded zero failed jobs. The prompt and tool context used the synthetic workspace.

### SPA screenshots

Playwright CLI session `rehearsal` loaded the real SPA at 1440 × 900. Screenshots show synthetic content only. This revision redirects the workspace root to Chat and has no dedicated Home route. The dark landing capture shows the initial message fetch. The direct channel captures show the loaded message.

| Screen | Light | Dark |
| --- | --- | --- |
| Workspace landing | [Light](assets/avok-takeover-rehearsal-2026-12-03/landing-light.png) | [Dark](assets/avok-takeover-rehearsal-2026-12-03/landing-dark.png) |
| Channel | [Light](assets/avok-takeover-rehearsal-2026-12-03/channel-light.png) | [Dark](assets/avok-takeover-rehearsal-2026-12-03/channel-dark.png) |
| Document | [Light](assets/avok-takeover-rehearsal-2026-12-03/doc-light.png) | [Dark](assets/avok-takeover-rehearsal-2026-12-03/doc-dark.png) |
| Table | [Light](assets/avok-takeover-rehearsal-2026-12-03/table-light.png) | [Dark](assets/avok-takeover-rehearsal-2026-12-03/table-dark.png) |

## PHP rollback

After stopping Avok's web process and worker, the unchanged PHP code from the main checkout ran under rz PHP-FPM in an isolated `dev` registration using `avok_rehearsal`. No PHP migrations, schema edits, or restores ran during rollback.

- `php artisan migrate:status` returned success. All 25 migration files in that checkout showed `Ran`, with no pending entries. PHP ignored the Rust-only migration names and runtime tables in this status check.
- Login and five SPA entry requests returned HTTP 200. PHP's authenticated workspace, channel, document, table, file, routine, approval, and MCP list endpoints responded. The message, document content, and edited table row written by Avok all read back through PHP v1 with HTTP 200 and the expected marker.
- The unchanged PHP `App\Domain\Events\EventLog::record()` failed with SQLSTATE `23502` in a transaction on the synthetic workspace. The insert omits `workspace_events.position`, which Avok sets to `NOT NULL` without an insert default or compatibility trigger. The transaction was rolled back and zero probe events persisted. PHP callers that append events, including run revert and delegation handling, remain exposed.
- The catalog and full migration history still matched the post-Avok snapshots. The PHP registration and Playwright session were closed. The database `avok_rehearsal` is intentionally retained until cutover.

## Findings

| Finding | Impact |
| --- | --- |
| PHP event writes fail after Avok takeover | Cutover blocker. A fix needs to preserve workspace cursor allocation and compatibility with both event writers. The rehearsal PR reports the defect without changing the migration or PHP writer. |
| Baseline rejects databases that lag the frozen PHP migration set | Expected strict check. The fallback needed two PHP migrations before adoption. The cutover runbook needs that preflight for each actual source. |
| The full Rust migration sequence changes shared schema and backfills data | The original cutover plan describes an additive rollback window. Reconcile the plan and verify the shared write paths against the actual candidate, including events. |
| The SPA has no dedicated Home page on this revision | The workspace landing redirects to Chat. Dedicated Home coverage is still outstanding. |
| One agent roster GET returned HTTP 429 during rapid SPA navigation | The requested views still loaded. The rehearsal did not isolate whether the ordinary navigation pace can reproduce it. |
| Owner database coverage and soak are incomplete | The main rz database was absent. Only the fallback worktree copy received the smoke. The full day of real use and the PHP image rollback still need rehearsal. |
