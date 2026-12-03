//! Shared list tree operations for the SPA, agent tools and the VFS.

use std::collections::BTreeSet;

use laravel::{Result, numeric::Decimal, str::Uuid, time::civil::Date};
use opencompany_authz::policy::ActionClass;
use serde_json::{Value, json};

use super::{Editor, invalid, now};
use crate::domains::chat::ChatAccess;
use crate::models::{
    lists::{
        ListItem, ListStatus,
        repository::{self, ItemFields, SaveItem},
    },
    workspace_scope::WorkspaceScope,
    workspaces,
};

pub(super) const ITEM: &str = r"App\Models\ListItem";
pub(crate) const PRIORITIES: &[&str] = &["low", "medium", "high", "urgent"];

/// Values that can be supplied on creation. IDs are resolved in the editor's
/// workspace and collaborators are validated before replacing the set.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct NewItem {
    pub title: String,
    pub description: Option<String>,
    pub parent_id: Option<String>,
    pub status: Option<String>,
    pub priority: Option<String>,
    pub assignee_id: Option<String>,
    pub channel_id: Option<String>,
    pub due_date: Option<Date>,
    pub collaborator_ids: Vec<String>,
    pub is_folder: bool,
}

/// Changes to an existing project or item. Nested options distinguish a
/// missing field from a nullable field explicitly cleared by the caller.
#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
pub struct ItemEdit {
    pub title: Option<String>,
    #[serde(
        default,
        deserialize_with = "crate::domains::docs::present",
        skip_serializing_if = "Option::is_none"
    )]
    pub description: Option<Option<String>>,
    #[serde(
        default,
        deserialize_with = "crate::domains::docs::present",
        skip_serializing_if = "Option::is_none"
    )]
    pub parent_id: Option<Option<String>>,
    pub status: Option<String>,
    pub priority: Option<String>,
    #[serde(
        default,
        deserialize_with = "crate::domains::docs::present",
        skip_serializing_if = "Option::is_none"
    )]
    pub assignee_id: Option<Option<String>>,
    #[serde(
        default,
        deserialize_with = "crate::domains::docs::present",
        skip_serializing_if = "Option::is_none"
    )]
    pub channel_id: Option<Option<String>>,
    #[serde(
        default,
        deserialize_with = "crate::domains::docs::present",
        skip_serializing_if = "Option::is_none"
    )]
    pub due_date: Option<Option<Date>>,
    pub collaborator_ids: Option<Vec<String>>,
    pub position: Option<i32>,
}

/// Create an item in a live project or a project at any level of the tree.
pub async fn create_item(editor: &Editor<'_>, input: NewItem) -> Result<ListItem> {
    editor
        .scope()
        .serialize(async || create_locked(editor, input, None).await)
        .await
}

pub(super) async fn create_locked(
    editor: &Editor<'_>,
    input: NewItem,
    estimated_cost: Option<Decimal>,
) -> Result<ListItem> {
    create_item_at(editor, input, estimated_cost, None).await
}

/// Publish a staged item under its original virtual identity. The caller
/// holds the workspace mutation lock for validation, publication and audit.
pub(crate) async fn create_item_at(
    editor: &Editor<'_>,
    input: NewItem,
    estimated_cost: Option<Decimal>,
    id: Option<String>,
) -> Result<ListItem> {
    let scope = editor.scope();
    let (fields, at) = prepare_create(editor, &input, estimated_cost).await?;
    let item = repository::save_item(
        scope,
        SaveItem::New {
            creator: editor.actor,
            folder: input.is_folder,
            id,
        },
        fields,
        at,
    )
    .await?;
    repository::replace_collaborators(scope, &item.id, &input.collaborator_ids).await?;
    record_and_emit(
        editor,
        &item,
        "created",
        None,
        Some(snapshot(scope, &item).await?),
    )
    .await?;
    Ok(item)
}

/// Validate and render a prospective item without saving it.
pub(crate) async fn draft_create(
    editor: &Editor<'_>,
    id: String,
    input: &NewItem,
) -> Result<ListItem> {
    let (fields, at) = prepare_create(editor, input, None).await?;
    Ok(repository::draft_item(
        editor.scope(),
        id,
        editor.actor,
        input.is_folder,
        fields,
        at,
    ))
}

async fn prepare_create(
    editor: &Editor<'_>,
    input: &NewItem,
    estimated_cost: Option<Decimal>,
) -> Result<(ItemFields, laravel::time::civil::DateTime)> {
    let scope = editor.scope();
    editor.authorize(
        input
            .parent_id
            .clone()
            .unwrap_or_else(|| scope.id().to_string()),
        ActionClass::ReversibleEdit,
    )?;
    validate_text("title", &input.title, 255)?;
    validate_description(input.description.as_deref())?;
    check_parent(scope, input.parent_id.as_deref(), input.is_folder, None).await?;
    check_references(
        editor,
        input.assignee_id.as_deref(),
        input.channel_id.as_deref(),
        &input.collaborator_ids,
    )
    .await?;

    let statuses = repository::statuses(scope).await?;
    let status = if input.is_folder {
        default_status(&statuses).to_owned()
    } else {
        input
            .status
            .clone()
            .unwrap_or_else(|| default_status(&statuses).to_owned())
    };
    let done = is_done(&statuses, &status)? && !input.is_folder;
    let priority = if input.is_folder {
        "medium".into()
    } else {
        input.priority.clone().unwrap_or_else(|| "medium".into())
    };
    validate_priority(&priority)?;
    let position =
        repository::next_position(scope, input.parent_id.as_deref(), input.is_folder, &status)
            .await?;
    let at = now();
    Ok((
        ItemFields {
            title: input.title.clone(),
            description: input.description.clone().unwrap_or_default(),
            parent_id: input.parent_id.clone(),
            status,
            priority,
            assignee_id: input.assignee_id.clone(),
            channel_id: input.channel_id.clone(),
            due_date: input.due_date,
            position,
            completed_at: done.then_some(at),
            estimated_cost,
        },
        at,
    ))
}

/// Validate and render an edit against the current draft or live item.
pub(crate) async fn draft_update(
    editor: &Editor<'_>,
    item: ListItem,
    edit: ItemEdit,
) -> Result<ListItem> {
    let (fields, at) = prepare_update(editor, &item, edit).await?;
    Ok(repository::project_item(item, fields, at))
}

async fn prepare_update(
    editor: &Editor<'_>,
    item: &ListItem,
    edit: ItemEdit,
) -> Result<(ItemFields, laravel::time::civil::DateTime)> {
    let scope = editor.scope();
    let id = item.id.as_str();
    editor.authorize(id.to_owned(), ActionClass::ReversibleEdit)?;
    if let Some(title) = &edit.title {
        validate_text("title", title, 255)?;
    }
    validate_description(edit.description.as_ref().and_then(|value| value.as_deref()))?;
    if let Some(priority) = &edit.priority {
        validate_priority(priority)?;
    }
    if edit.position.is_some_and(|position| position < 0) {
        return Err(invalid("position", "Enter a nonnegative position."));
    }
    if let Some(parent) = &edit.parent_id {
        check_parent(scope, parent.as_deref(), item.is_folder, Some(id)).await?;
    }
    check_references(
        editor,
        edit.assignee_id.as_ref().and_then(|value| value.as_deref()),
        edit.channel_id.as_ref().and_then(|value| value.as_deref()),
        edit.collaborator_ids.as_deref().unwrap_or_default(),
    )
    .await?;

    let mut fields = ItemFields::from(item);
    let at = now();
    if let Some(status) = edit.status {
        fields.completed_at =
            if is_done(&repository::statuses(scope).await?, &status)? && !item.is_folder {
                fields.completed_at.or(Some(at))
            } else {
                None
            };
        fields.status = status;
    }
    fields.title = edit.title.unwrap_or(fields.title);
    fields.description = edit
        .description
        .map(Option::unwrap_or_default)
        .unwrap_or(fields.description);
    fields.parent_id = edit.parent_id.unwrap_or(fields.parent_id);
    fields.priority = edit.priority.unwrap_or(fields.priority);
    fields.assignee_id = edit.assignee_id.unwrap_or(fields.assignee_id);
    fields.channel_id = edit.channel_id.unwrap_or(fields.channel_id);
    fields.due_date = edit.due_date.unwrap_or(fields.due_date);
    fields.position = edit.position.unwrap_or(fields.position);
    Ok((fields, at))
}

/// Patch a live item and its optional collaborator replacement atomically.
pub async fn update_item(editor: &Editor<'_>, id: &str, edit: ItemEdit) -> Result<ListItem> {
    editor
        .scope()
        .serialize(async || update_locked(editor, id, edit).await)
        .await
}

async fn update_locked(editor: &Editor<'_>, id: &str, edit: ItemEdit) -> Result<ListItem> {
    let scope = editor.scope();
    let item = repository::item(scope, id, Some(false)).await?;
    let (fields, at) = prepare_update(editor, &item, edit.clone()).await?;
    let previous = snapshot(scope, &item).await?;
    let updated = repository::save_item(scope, SaveItem::Existing(id), fields, at).await?;
    if let Some(collaborators) = edit.collaborator_ids {
        repository::replace_collaborators(scope, id, &collaborators).await?;
    }
    let next = snapshot(scope, &updated).await?;
    if previous != next {
        let (before, after) = changed_fields(previous, next);
        record_and_emit(editor, &updated, "updated", Some(before), Some(after)).await?;
    }
    Ok(updated)
}

pub(crate) async fn reorder(
    editor: &Editor<'_>,
    positions: Vec<(String, i32, Option<String>)>,
) -> Result<()> {
    editor
        .scope()
        .serialize(async || {
            for (id, position, status) in positions {
                update_locked(
                    editor,
                    &id,
                    ItemEdit {
                        status,
                        position: Some(position),
                        ..ItemEdit::default()
                    },
                )
                .await?;
            }
            Ok(())
        })
        .await
}

/// Shell item drafts operate on leaves. Refuse an inconsistent legacy subtree
/// whose mutations would otherwise extend beyond the staged records.
pub(crate) async fn require_leaf(scope: &WorkspaceScope, id: &str) -> Result<()> {
    if repository::has_children(scope, id).await? {
        return Err(laravel::abort(409));
    }
    Ok(())
}

/// Trash a project and its live descendants as one attributed batch.
pub async fn trash_item(editor: &Editor<'_>, id: &str) -> Result<()> {
    change_trash(editor, id, true).await?;
    Ok(())
}

/// Restore just the root's trash batch. Its parent must still be live.
pub async fn restore_item(editor: &Editor<'_>, id: &str) -> Result<ListItem> {
    change_trash(editor, id, false).await
}

async fn change_trash(editor: &Editor<'_>, id: &str, trashed: bool) -> Result<ListItem> {
    let scope = editor.scope();
    scope
        .serialize(async || {
            let root = repository::item(scope, id, Some(!trashed)).await?;
            editor.authorize(
                id.to_owned(),
                if trashed {
                    ActionClass::Delete
                } else {
                    ActionClass::ReversibleEdit
                },
            )?;
            let affected = tree(scope, &root, trashed).await?;
            let updated = apply_trash(editor, &root, &affected, trashed).await?;
            let after = batch_snapshot(scope, &affected).await?;
            record_and_emit(
                editor,
                &updated,
                if trashed { "deleted" } else { "restored" },
                None,
                Some(after),
            )
            .await?;
            Ok(updated)
        })
        .await
}

/// Collect a tree in parent-first order. A restore follows only the matching
/// batch lineage. A malformed legacy cycle fails without partial writes.
pub(crate) async fn tree(
    scope: &WorkspaceScope,
    root: &ListItem,
    trash: bool,
) -> Result<Vec<String>> {
    let mut queue = vec![root.id.clone()];
    let batch = if trash {
        None
    } else {
        let Some(batch) = root.trash_batch_id.as_deref() else {
            return Ok(queue);
        };
        Some(batch)
    };
    let mut visited = BTreeSet::from([root.id.clone()]);
    let mut index = 0;
    while let Some(parent) = queue.get(index) {
        let children = repository::children(scope, parent, batch).await?;
        for child in children {
            if !visited.insert(child.id.clone()) {
                return Err(invalid("parent_id", "A project cannot contain itself."));
            }
            queue.push(child.id);
        }
        index += 1;
    }
    Ok(queue)
}

/// Apply a validated list-tree state transition. The caller owns the lock.
pub(super) async fn apply_trash(
    editor: &Editor<'_>,
    root: &ListItem,
    affected: &[String],
    trashed: bool,
) -> Result<ListItem> {
    let scope = editor.scope();
    if !trashed {
        check_parent(
            scope,
            root.parent_id.as_deref(),
            root.is_folder,
            Some(&root.id),
        )
        .await?;
    }
    let batch = trashed.then(|| Uuid::new_v4().to_string());
    let at = now();
    for id in affected {
        repository::set_trash(scope, id, batch.as_deref(), Some(editor.actor), at).await?;
    }
    repository::item(scope, &root.id, Some(trashed)).await
}

pub(super) async fn batch_snapshot(scope: &WorkspaceScope, ids: &[String]) -> Result<Value> {
    let mut members = serde_json::Map::new();
    for id in ids {
        let item = repository::item(scope, id, None).await?;
        let mut state = snapshot(scope, &item).await?;
        // A later inverse may re-create this same semantic trash state with
        // new bookkeeping. The member set and actual values must still match.
        if let Value::Object(values) = &mut state {
            for field in ["deleted_at", "deleted_by", "trash_batch_id"] {
                values.remove(field);
            }
        }
        members.insert(id.clone(), state);
    }
    Ok(json!({"members": members}))
}

pub(super) async fn snapshot(scope: &WorkspaceScope, item: &ListItem) -> Result<Value> {
    Ok(json!({
        "title": item.title, "description": item.description, "parent_id": item.parent_id,
        "is_folder": item.is_folder, "status": item.status, "priority": item.priority,
        "assignee_id": item.assignee_id, "creator_id": item.creator_id, "channel_id": item.channel_id,
        "position": item.position, "due_date": item.due_date, "completed_at": item.completed_at,
        "estimated_cost": item.estimated_cost, "deleted_at": item.deleted_at,
        "trash_batch_id": item.trash_batch_id, "deleted_by": item.deleted_by,
        "collaborator_ids": repository::collaborator_ids(scope, &item.id).await?,
    }))
}

pub(super) fn changed_fields(before: Value, mut after: Value) -> (Value, Value) {
    let mut changed = serde_json::Map::new();
    if let (Value::Object(before), Value::Object(after)) = (before, &mut after) {
        for (key, value) in before {
            if after.get(&key) == Some(&value) {
                after.remove(&key);
            } else {
                changed.insert(key, value);
            }
        }
    }
    (Value::Object(changed), after)
}

async fn record_and_emit(
    editor: &Editor<'_>,
    item: &ListItem,
    operation: &'static str,
    before: Option<Value>,
    after: Option<Value>,
) -> Result<()> {
    editor
        .record(ITEM, item.id.clone(), operation, before, after, now())
        .await?;
    let event = match operation {
        "created" => "list.item.created",
        "updated" => "list.item.updated",
        "deleted" => "list.item.deleted",
        _ => "list.item.restored",
    };
    editor
        .emit(event, format!("list-items/{}", item.id), "internal")
        .await
}

pub(crate) async fn check_parent(
    scope: &WorkspaceScope,
    parent: Option<&str>,
    folder: bool,
    subject: Option<&str>,
) -> Result<()> {
    if parent.is_none() && !folder {
        return Err(invalid("parent_id", "Items must belong to a project."));
    }
    let mut seen = BTreeSet::new();
    let mut parent = parent.map(str::to_owned);
    while let Some(id) = parent {
        if subject == Some(id.as_str()) || !seen.insert(id.clone()) {
            return Err(invalid("parent_id", "A project cannot contain itself."));
        }
        let record = repository::item(scope, &id, Some(false)).await?;
        if !record.is_folder {
            return Err(laravel::abort(404));
        }
        parent = record.parent_id;
    }
    Ok(())
}

pub(super) fn default_status(statuses: &[ListStatus]) -> &str {
    statuses
        .iter()
        .find(|status| status.is_default)
        .or_else(|| statuses.iter().find(|status| !status.is_done))
        .map_or("backlog", |status| status.slug.as_str())
}

pub(super) fn is_done(statuses: &[ListStatus], slug: &str) -> Result<bool> {
    if statuses.is_empty() && slug == "backlog" {
        return Ok(false);
    }
    statuses
        .iter()
        .find(|status| status.slug == slug)
        .map(|status| status.is_done)
        .ok_or_else(|| invalid("status", "Choose a status in this workspace."))
}

pub(crate) async fn check_references(
    editor: &Editor<'_>,
    assignee: Option<&str>,
    channel: Option<&str>,
    collaborators: &[String],
) -> Result<()> {
    let scope = editor.scope();
    let mut users = collaborators.iter().cloned().collect::<BTreeSet<_>>();
    if collaborators.len() > 100 || users.len() != collaborators.len() {
        return Err(invalid(
            "collaborator_ids",
            "Provide at most 100 distinct IDs.",
        ));
    }
    users.extend(assignee.map(str::to_owned));
    if workspaces::participants(scope, &users.iter().cloned().collect::<Vec<_>>())
        .await?
        .len()
        != users.len()
    {
        return Err(laravel::abort(404));
    }
    if let Some(channel) = channel {
        let access = ChatAccess::from_facts(
            scope,
            editor.actor,
            editor.run.as_ref().and_then(|run| run.principal),
            editor.facts,
        );
        access.readable_channel(channel).await?;
    }
    Ok(())
}

fn validate_text(field: &str, value: &str, max: usize) -> Result<()> {
    if value.trim().is_empty() || value.chars().count() > max || value.contains('\0') {
        return Err(invalid(
            field,
            "Enter nonempty text within the field length limit.",
        ));
    }
    Ok(())
}

fn validate_description(value: Option<&str>) -> Result<()> {
    if value.is_some_and(|text| text.chars().count() > 65000 || text.contains('\0')) {
        return Err(invalid("description", "Enter at most 65,000 characters."));
    }
    Ok(())
}

fn validate_priority(priority: &str) -> Result<()> {
    if !PRIORITIES.contains(&priority) {
        return Err(invalid("priority", "Choose a supported priority."));
    }
    Ok(())
}
