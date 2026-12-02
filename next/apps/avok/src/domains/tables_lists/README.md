# Tables and lists in Avok

The standalone SPA uses the versioned operations in `api/openapi/areas/tables-lists.yaml`. The current list contract keeps the project hierarchy and status model so existing clients and records continue to work. Lists can migrate to Issues through the product's separate Issues work.

## Domain calls

Use `rows::{create_row, update_row, trash_row, restore_row}` and `items::{create_item, update_item, trash_item, restore_item}` from a tool or mount. The call accepts an `Editor` bound to an authorized workspace and the implementing application's `EventLog`.

- For a human request, construct the editor from `AuthorizedWorkspace` and that request's `Principal`. The extractor checks the token workspace and write scope.
- For an agent, use `runtime_facts` with the active run's agent and on-behalf-of user. Pass the server-provided run ID, causality and tool policy facts in `AgentRunEdit`. Use the guarded runtime before calling the domain, including the lease checkpoint and the grant or approval for the specific call. The domain re-evaluates the workspace write intersection with the on-behalf-of user. Channel links require read access for both actors.
- Rows accept a column-ID map. `CellEdit::Merge` changes the supplied cells and `CellEdit::Replace` replaces the map. A row edit can take a history token as a precondition. Every write that changes the row appends the previous cells and a new opaque token to `data_table_row_versions`. A pre-history row has no token until its first write in Avok.
- Items require a live project parent. Pass a `NewItem` or `ItemEdit`. For nullable fields on an edit, `None` preserves the old value and `Some(None)` clears it. Row and list trash operations preserve the current records. Project restore follows its recorded batch.

The service scopes parents and children before writing, serializes table writes on the table and list tree writes on the workspace, and commits the edit, its history and object invalidation together. Direct table purge is human-only and follows the workspace preset. The scheduled retention command rechecks the preset and age under lock.

## Agent change records

`revert::revert_run` is the Work area's integration point for this pair of subjects. Call it with a human editor and an authorized run ID. It uses the PHP subject names in `change_records`, handles legacy JSON strings in row snapshots and reports conflicts in newest-first order. It also emits `run.reverted` with counts and run causality. If Work aggregates other subject adapters, it should move the summary publication to the aggregate.

Undo checks the saved after-image while holding the same lock as ordinary writes. It stamps each inverse in the same commit, so repeat calls skip completed work. Concurrent human edits to an affected item field or the row cell map cause a conflict. An inverse also checks current parent and participant access. Reverting a created project cannot trash a later human-created descendant.

## API and fixtures

Table exports use the framework's temporary signed URLs. Signed redemption rechecks issuer membership. Import is atomic across CSV or JSON parsing, row versions and events. Retryable mutations use the workspace-owned `api_request_replays` table with a 24-hour window. Historical PHP receipts were keyed by opaque hashes without workspace ownership and are separate from the Avok receipts.

`avok e2e:seed` runs only with `APP_ENV=testing`. The area step seeds Reference Inventory, the Office Move project and item, and the same three list statuses as the PHP browser fixtures. This step uses the shared fixture workspace from `console/e2e_seed/mod.rs`.
