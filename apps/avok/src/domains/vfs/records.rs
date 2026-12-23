//! Sparse table and list snapshots owned by one shell invocation. Drafts are
//! visible through the mount adapters and consume no database write locks.
//! The ordered, typed journal is the input to publication or future review,
//! CLI push, and batch adapters. A batch must bind bases before merging items.

use std::collections::{BTreeMap, BTreeSet};

use laravel::{Result as AppResult, str::Uuid};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use vfs_shell::ShellError;

use super::{Binding, mounts::not_found, tables::workspace};
use crate::{
    domains::{
        tables_lists::{items, now, rows, views},
        work::agent_tasks::{AgentTasks, TaskChange},
    },
    models::{
        lists::ListItem,
        runtime::RunTask,
        tables::{DataTable, DataTableRow, draft_row},
    },
};

type RowKey = (Uuid, Uuid);

/// The first scoped observation and the most recent staged representation.
struct Observed<T> {
    base: Option<T>,
    draft: Option<T>,
}

/// One in-memory journal across the row and item mounts. Only the publisher
/// can consume it to run domain mutations as the original agent.
#[derive(Default)]
pub(super) struct Journal {
    rows: BTreeMap<RowKey, Observed<DataTableRow>>,
    returned: BTreeSet<RowKey>,
    items: BTreeMap<String, Observed<ListItem>>,
    operations: Vec<Operation>,
    bytes: usize,
    tasks: BTreeMap<Uuid, TaskChange>,
}

#[derive(Serialize, Deserialize)]
enum Operation {
    CreateRow(RowKey, rows::Cells),
    EditRow(RowKey, rows::Cells),
    ReplaceRow(RowKey, rows::Cells),
    TrashRow(RowKey, bool),
    CreateItem(String, items::NewItem),
    EditItem(String, items::ItemEdit),
    TrashItem(String, bool),
}

/// The scoped bases and operations needed by publication after a pause.
#[derive(Serialize, Deserialize)]
pub(super) struct PreparedRecords {
    rows: Vec<(RowKey, Option<DataTableRow>)>,
    items: Vec<(String, Option<ListItem>)>,
    operations: Vec<Operation>,
    #[serde(default)]
    tasks: Vec<TaskChange>,
}

impl Journal {
    /// Return the current point view, including draft trash and canonical IDs.
    pub(super) fn row(
        &self,
        key: RowKey,
        trashed: bool,
        path: &str,
    ) -> Option<Result<DataTableRow, ShellError>> {
        self.rows
            .get(&key)
            .map(|seen| point(seen, trashed, path, |r| r.deleted_at.is_some()))
    }

    pub(super) fn row_is_staged(&self, key: RowKey) -> bool {
        self.rows.get(&key).is_some_and(|seen| seen.draft.is_some())
    }

    pub(super) fn item(
        &self,
        id: &str,
        trashed: bool,
        path: &str,
    ) -> Option<Result<ListItem, ShellError>> {
        self.items
            .get(id)
            .map(|seen| point(seen, trashed, path, |r| r.deleted_at.is_some()))
    }

    /// Retain the first read even if a later read observes another revision.
    pub(super) fn observe_row(&mut self, row: &DataTableRow) -> Result<(), ShellError> {
        let key = (row.table_id, row.id);
        if !self.rows.contains_key(&key) {
            self.reserve(row.data.to_string().len())?;
            self.rows.insert(
                key,
                Observed {
                    base: Some(row.clone()),
                    draft: None,
                },
            );
        }
        Ok(())
    }

    /// Note that a tool returned this observed row to the script. An
    /// observation alone is no proof, because a write observes its row too.
    pub(super) fn return_row(&mut self, key: RowKey) {
        self.returned.insert(key);
    }

    /// Columns that `next` changes although the script has not shown that it
    /// read them. It knows the rows a tool returned to it, the rows it created
    /// and the cells it already changed.
    pub(super) fn unseen_columns(
        &self,
        row: &DataTableRow,
        next: &rows::Cells,
    ) -> BTreeSet<String> {
        let key = (row.table_id, row.id);
        let current = rows::cells(&row.data);
        let changed = rows::changed_columns(&current, next);
        if self.returned.contains(&key) {
            return BTreeSet::new();
        }
        match self.rows.get(&key).map(|seen| &seen.base) {
            Some(Some(base)) => {
                &changed - &rows::changed_columns(&rows::cells(&base.data), &current)
            }
            Some(None) => BTreeSet::new(),
            None => changed,
        }
    }

    pub(super) fn observe_item(&mut self, row: &ListItem) -> Result<(), ShellError> {
        if !self.items.contains_key(&row.id) {
            self.reserve(row.description.len())?;
            self.items.insert(
                row.id.clone(),
                Observed {
                    base: Some(row.clone()),
                    draft: None,
                },
            );
        }
        Ok(())
    }

    /// Only changed objects alter collection membership or ordering.
    pub(super) fn table_drafts(&self, table: Uuid) -> Vec<DataTableRow> {
        self.rows
            .iter()
            .filter(|((id, _), _)| *id == table)
            .filter_map(|(_, seen)| seen.draft.clone())
            .collect()
    }

    pub(super) fn item_drafts(&self) -> Vec<ListItem> {
        self.items
            .values()
            .filter_map(|seen| seen.draft.clone())
            .collect()
    }

    /// Stage an insert with a stable server-generated ID.
    pub(super) fn create_row(
        &mut self,
        table: Uuid,
        data: rows::Cells,
        actor: &str,
    ) -> Result<DataTableRow, ShellError> {
        let id = Uuid::new_v4();
        let row = draft_row(table, id, Value::Object(data.clone()), actor, now());
        self.stage_row(row, Operation::CreateRow((table, id), data))
    }

    pub(super) fn edit_row(
        &mut self,
        mut row: DataTableRow,
        data: rows::Cells,
    ) -> Result<DataTableRow, ShellError> {
        let key = (row.table_id, row.id);
        let mut next = rows::cells(&row.data);
        next.extend(data.clone());
        row.data = Value::Object(next);
        row.updated_on = Some(now());
        self.stage_row(row, Operation::EditRow(key, data))
    }

    /// Stage a full replacement while retaining the legacy journal shape for merges.
    pub(super) fn replace_row(
        &mut self,
        mut row: DataTableRow,
        data: rows::Cells,
    ) -> Result<DataTableRow, ShellError> {
        let key = (row.table_id, row.id);
        row.data = Value::Object(data.clone());
        row.updated_on = Some(now());
        self.stage_row(row, Operation::ReplaceRow(key, data))
    }

    pub(super) fn trash_row(
        &mut self,
        mut row: DataTableRow,
        trashed: bool,
        actor: &str,
    ) -> Result<DataTableRow, ShellError> {
        let key = (row.table_id, row.id);
        row.deleted_at = trashed.then(now);
        row.deleted_by = trashed.then(|| actor.to_owned());
        self.stage_row(row, Operation::TrashRow(key, trashed))
    }

    fn stage_row(&mut self, row: DataTableRow, op: Operation) -> Result<DataTableRow, ShellError> {
        self.reserve(row.data.to_string().len().saturating_mul(2))?;
        self.rows
            .entry((row.table_id, row.id))
            .or_insert(Observed {
                base: None,
                draft: None,
            })
            .draft = Some(row.clone());
        self.operations.push(op);
        Ok(row)
    }

    pub(super) fn create_item(
        &mut self,
        row: ListItem,
        input: items::NewItem,
    ) -> Result<ListItem, ShellError> {
        let id = row.id.clone();
        self.stage_item(row, Operation::CreateItem(id, input))
    }

    pub(super) fn edit_item(
        &mut self,
        row: ListItem,
        input: items::ItemEdit,
    ) -> Result<ListItem, ShellError> {
        let id = row.id.clone();
        self.stage_item(row, Operation::EditItem(id, input))
    }

    pub(super) fn trash_item(
        &mut self,
        mut row: ListItem,
        trashed: bool,
        actor: &str,
    ) -> Result<ListItem, ShellError> {
        let id = row.id.clone();
        row.deleted_at = trashed.then(now);
        row.deleted_by = trashed.then(|| actor.to_owned());
        row.trash_batch_id = trashed.then(|| Uuid::new_v4().to_string());
        self.stage_item(row, Operation::TrashItem(id, trashed))
    }

    fn stage_item(&mut self, row: ListItem, op: Operation) -> Result<ListItem, ShellError> {
        self.reserve(row.description.len().saturating_mul(2))?;
        self.items
            .entry(row.id.clone())
            .or_insert(Observed {
                base: None,
                draft: None,
            })
            .draft = Some(row.clone());
        self.operations.push(op);
        Ok(row)
    }

    /// Task patches are folded onto the first base and the latest private view.
    pub(super) fn stage_task(
        &mut self,
        before: RunTask,
        after: RunTask,
        status_changed: bool,
    ) -> Result<(), ShellError> {
        self.reserve(after.title.len() + after.description.as_ref().map_or(0, String::len))?;
        let staged = self.tasks.entry(before.id).or_insert_with(|| TaskChange {
            before,
            after: after.clone(),
            status_changed,
        });
        staged.after = after;
        staged.status_changed |= status_changed;
        Ok(())
    }

    pub(super) fn task(&self, id: Uuid) -> Option<&RunTask> {
        self.tasks.get(&id).map(|change| &change.after)
    }

    pub(super) fn tasks(&self) -> impl Iterator<Item = &TaskChange> {
        self.tasks.values()
    }

    fn reserve(&mut self, bytes: usize) -> Result<(), ShellError> {
        self.bytes = self.bytes.saturating_add(bytes.saturating_add(256));
        if self.bytes > 64 * 1024 * 1024
            || self.rows.len() + self.items.len() + self.tasks.len() > 10_000
        {
            return Err(ShellError::new(
                "limit_exceeded",
                "VFS record overlay exceeds its snapshot budget.",
                json!({}),
            ));
        }
        Ok(())
    }

    /// Drop draft views while keeping every original record observation.
    pub(super) fn prepare(self) -> PreparedRecords {
        PreparedRecords {
            rows: self
                .rows
                .into_iter()
                .map(|(key, seen)| (key, seen.base))
                .collect(),
            items: self
                .items
                .into_iter()
                .map(|(id, seen)| (id, seen.base))
                .collect(),
            operations: self.operations,
            tasks: self.tasks.into_values().collect(),
        }
    }
}

impl PreparedRecords {
    /// The cells merged into each edited row. A row that the script also
    /// replaced, trashed or restored has none, because that covers every cell.
    fn merged_cells(&self) -> BTreeMap<RowKey, Option<rows::Cells>> {
        let mut merged = BTreeMap::new();
        for op in &self.operations {
            match op {
                Operation::EditRow(key, data) => {
                    if let Some(cells) = merged
                        .entry(*key)
                        .or_insert_with(|| Some(rows::Cells::new()))
                    {
                        cells.extend(data.clone());
                    }
                }
                Operation::ReplaceRow(key, _) | Operation::TrashRow(key, _) => {
                    merged.insert(*key, None);
                }
                _ => {}
            }
        }
        merged
    }

    /// Validate under the workspace lock before any mounts publish. Table
    /// editors also use table locks directly, so acquire those in ID order
    /// before comparing rows. Hold them through publication. An edited row may
    /// have changed in other cells; every other row must be as it was read.
    pub(super) async fn validate(&self, actor: &Binding<'_>) -> AppResult<()> {
        if self.rows.is_empty() && self.items.is_empty() {
            return Ok(());
        }
        let view = workspace(actor, "/").await.map_err(abort)?;
        let tables = self
            .rows
            .iter()
            .map(|((table, _), _)| *table)
            .collect::<BTreeSet<_>>();
        let mut live = BTreeMap::<Uuid, DataTable>::new();
        for table in tables {
            let path = format!("/tables/by-id/{table}");
            lock_existing(&view, table, &path).await?;
            live.insert(table, views::live_table(&view, table).await?);
        }
        let merged = self.merged_cells();
        for &((table, id), ref base) in &self.rows {
            let Some(base) = base else { continue };
            let path = format!("/tables/by-id/{table}/rows/by-id/{id}.json");
            let current =
                optional(views::row(&view, &live[&table], id, base.deleted_at.is_some()).await)?;
            match (merged.get(&(table, id)), &current) {
                (Some(Some(edit)), Some(current)) => compare_cells(&path, base, current, edit)?,
                _ => compare(&path, base, current.as_ref())?,
            }
        }
        for (id, base) in &self.items {
            let Some(base) = base else { continue };
            let path = format!("/lists/by-id/{id}");
            let current = optional(views::item(&view, id, base.deleted_at.is_some()).await)?;
            compare(&path, base, current.as_ref())?;
            if self
                .operations
                .iter()
                .any(|op| matches!(op, Operation::TrashItem(key, _) if key == id))
            {
                // A leaf must remain a leaf even for malformed historical data.
                items::require_leaf(actor.scope(), id)
                    .await
                    .map_err(|error| {
                        if error.status().as_u16() == 409 {
                            abort(ShellError::new(
                                "conflict",
                                "The list item's children changed.",
                                json!({"path": path, "diff": {"children": "present"}}),
                            ))
                        } else {
                            error
                        }
                    })?;
            }
        }
        Ok(())
    }

    /// Use normal governed domain APIs so change_records, versions and their
    /// events are in the same transaction as the shell receipt.
    pub(super) async fn publish(self, actor: &Binding<'_>) -> AppResult<()> {
        if self.operations.is_empty() && self.tasks.is_empty() {
            return Ok(());
        }
        let facts = actor.editor_facts("/").await.map_err(abort)?;
        let editor = actor.editor(&facts);
        if !self.tasks.is_empty() {
            let tasks = AgentTasks::new(actor.scope(), actor.agent, actor.represented()).await?;
            for change in self.tasks {
                editor.authorize(
                    change.before.id.to_string(),
                    opencompany_authz::policy::ActionClass::ReversibleEdit,
                )?;
                tasks
                    .publish(change, actor.events, actor.causality())
                    .await?;
            }
        }
        for op in self.operations {
            match op {
                Operation::CreateRow((table, id), data) => {
                    rows::create_row_at(&editor, table, id, data).await?;
                }
                Operation::EditRow((table, id), data) => {
                    let (edit, base) = (rows::CellEdit::Merge, rows::RowBase::Compared);
                    rows::update_row(&editor, table, id, data, edit, base).await?;
                }
                Operation::ReplaceRow((table, id), data) => {
                    let (edit, base) = (rows::CellEdit::Replace, rows::RowBase::Compared);
                    rows::update_row(&editor, table, id, data, edit, base).await?;
                }
                Operation::TrashRow((table, id), true) => {
                    rows::trash_row(&editor, table, id).await?
                }
                Operation::TrashRow((table, id), false) => {
                    rows::restore_row(&editor, table, id).await?;
                }
                Operation::CreateItem(id, input) => {
                    items::create_item_at(&editor, input, None, Some(id)).await?;
                }
                Operation::EditItem(id, input) => {
                    items::update_item(&editor, &id, input).await?;
                }
                Operation::TrashItem(id, true) => items::trash_item(&editor, &id).await?,
                Operation::TrashItem(id, false) => {
                    items::restore_item(&editor, &id).await?;
                }
            }
        }
        Ok(())
    }
}

fn point<T: Clone>(
    seen: &Observed<T>,
    trashed: bool,
    path: &str,
    state: impl FnOnce(&T) -> bool,
) -> Result<T, ShellError> {
    seen.draft
        .as_ref()
        .or(seen.base.as_ref())
        .filter(|row| state(row) == trashed)
        .cloned()
        .ok_or_else(|| not_found(path))
}

async fn lock_existing(
    view: &crate::domains::workspace_view::WorkspaceView,
    table: Uuid,
    path: &str,
) -> AppResult<()> {
    if optional(views::lock_table(view, table).await)?.is_none() {
        return Err(abort(ShellError::new(
            "conflict",
            "The table is no longer live.",
            json!({"path": path, "diff": {"current": null}}),
        )));
    }
    Ok(())
}

fn optional<T>(result: AppResult<T>) -> AppResult<Option<T>> {
    match result {
        Ok(value) => Ok(Some(value)),
        Err(error) if error.status().as_u16() == 404 => Ok(None),
        Err(error) => Err(error),
    }
}

/// Preserve non-timestamp changes on historical rows too. A field delta
/// includes visible, bounded before/after values and hashes for large values.
fn compare<T: Serialize>(path: &str, before: &T, current: Option<&T>) -> AppResult<()> {
    let before = serde_json::to_value(before)?;
    let current = serde_json::to_value(current)?;
    if before == current {
        return Ok(());
    }
    let changes = before
        .as_object()
        .into_iter()
        .flatten()
        .filter(|(field, old)| current.get(*field) != Some(*old))
        .map(|(field, old)| {
            (
                field.clone(),
                json!({"base": bounded(old), "current": current.get(field).map(bounded)}),
            )
        })
        .collect::<serde_json::Map<_, _>>();
    Err(changed_meanwhile(path, &json!(changes)))
}

/// Compare only the cells that an edit replaces, by the rule for all row edits.
fn compare_cells(
    path: &str,
    base: &DataTableRow,
    current: &DataTableRow,
    edit: &rows::Cells,
) -> AppResult<()> {
    let (read, saved) = (rows::cells(&base.data), rows::cells(&current.data));
    let mut next = saved.clone();
    next.extend(edit.clone());
    let stale = rows::unread_columns(&read, &saved, &next);
    if stale.is_empty() {
        return Ok(());
    }
    let pick = |cells: &rows::Cells| -> rows::Cells {
        stale
            .iter()
            .map(|column| (column.clone(), bounded(rows::cell(cells, column))))
            .collect()
    };
    let diff = json!({"data": {"base": pick(&read), "current": pick(&saved)}});
    Err(changed_meanwhile(path, &diff))
}

fn changed_meanwhile(path: &str, diff: &Value) -> laravel::Error {
    abort(ShellError::new(
        "conflict",
        "The record changed while the script was running.",
        json!({"path": path, "diff": diff}),
    ))
}

fn bounded(value: &Value) -> Value {
    let bytes = value.to_string();
    if bytes.len() <= 4096 {
        value.clone()
    } else {
        json!({"sha256": hex::encode(Sha256::digest(bytes))})
    }
}

pub(super) fn abort(error: ShellError) -> laravel::Error {
    laravel::Error::new(if error.code == "conflict" { 409 } else { 422 }, error)
}

/// Drafts use a content-bound token because domain history is written at commit.
pub(super) fn draft_row_version(row: &DataTableRow) -> String {
    format!(
        "staged:{}",
        hex::encode(Sha256::digest(
            json!([row.id, row.data, row.deleted_at]).to_string()
        ))
    )
}

/// Collection cursors cannot refer to invocation-local projections.
pub(super) fn staged_read_limit(path: &str) -> ShellError {
    ShellError::new(
        "staged_read_limit",
        "This staged collection does not fit in one read. Use point lookups or read it after the script commits.",
        json!({"path": path}),
    )
}
