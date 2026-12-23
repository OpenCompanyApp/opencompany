# Tables and lists in Avok

The standalone SPA uses the versioned operations in `api/openapi/areas/tables-lists.yaml`. Lists keep the project hierarchy and status model. [Issues are planned to replace them](../../../../../docs/planning/agent-native-work-apps.md).

## Domain calls

Use `rows::{create_row, update_row, trash_row, restore_row}` and `items::{create_item, update_item, trash_item, restore_item}` from a tool or mount. The call accepts an `Editor` bound to an authorized workspace and the implementing application's `EventLog`.

- For a human request, construct the editor from `AuthorizedWorkspace` and that request's `Principal`. The extractor checks the token workspace and write scope.
- For an agent, use `runtime_facts` with the active run's agent and on-behalf-of user. Pass the server-provided run ID, causality and tool policy facts in `AgentRunEdit`. Use the guarded runtime before calling the domain, including the lease checkpoint and the grant or approval for the specific call. The domain re-evaluates the workspace write intersection with the on-behalf-of user. Channel links require read access for both actors.
- Rows accept a column-ID map. `CellEdit::Merge` changes the supplied cells and `CellEdit::Replace` replaces the map. Every write that changes the row gives it a new opaque `version` and appends the previous cells to `data_table_row_versions`, with the versions before and after. A row edit takes a `RowBase`: the version its author read, or proof that the caller already compared the cells under the table lock. `rows::unread_columns` is the one rule for both, and [the API conventions](../../../../../docs/architecture/api-v1-conventions.md#mutation-retries-and-record-versions) describe it.
- `row_rules::RowSelection` turns the filters and sorts of a request, and those of a saved view, into a `RowQuery`. It checks every rule against the table's own columns. `models/tables/row_query.rs` builds the query and its cursor, and `models/tables/cells.rs` holds the only native SQL. [The API conventions](../../../../../docs/architecture/api-v1-conventions.md#filters-and-sorts) describe the rules.
- Items require a live project parent. Pass a `NewItem` or `ItemEdit`. For nullable fields on an edit, `None` preserves the old value and `Some(None)` clears it. Row and list trash operations preserve the current records. Project restore follows its recorded batch.

The service scopes parents and children before writing, serializes table writes on the table and list tree writes on the workspace, and commits the edit, its history and object invalidation together. Direct table purge is human-only and follows the workspace preset. The scheduled retention command rechecks the preset and age under lock.

## Agent change records

Work's run revert calls `revert::revert_records` for tables and lists and combines the result with its other subjects. `revert::revert_run` reverses only this area's changes: call it with a human editor and an authorized run ID. Both keep the subject names already stored in `change_records`, read older row snapshots stored as JSON strings and report conflicts in newest-first order. The caller that owns the whole revert emits `run.reverted` with counts and run causality.

Undo checks the saved after-image while holding the same lock as ordinary writes. It stamps each inverse in the same commit, so repeat calls skip completed work. Concurrent human edits to an affected item field or the row cell map cause a conflict. An inverse also checks current parent and participant access. Reverting a created project cannot trash a later human-created descendant.

## API and fixtures

Table exports use the framework's temporary signed URLs. Signed redemption rechecks issuer membership. Import is atomic across CSV or JSON parsing, row versions and events. Retryable mutations use the workspace-owned `api_request_replays` table with a 24-hour window.

`avok e2e:seed` runs only with `APP_ENV=testing`. The area step seeds Reference Inventory, the Office Move project and item, and three list statuses. This step uses the shared fixture workspace from `console/e2e_seed/mod.rs`.
