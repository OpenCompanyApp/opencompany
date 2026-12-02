//! Revert known table and list changes within their workspace. The Work area
//! can call this adapter alongside its other governed subject types.

use laravel::{
    Result,
    http::StatusCode,
    numeric::Decimal,
    str::Uuid,
    time::civil::{Date, DateTime},
};
use opencompany_authz::policy::ActionClass;
use serde::Serialize;
use serde_json::{Value, json};

use super::{
    Editor, ROW,
    items::{self, ITEM},
    now, rows,
};
use crate::{
    domains::events::{Actor, ActorType, Causality, EventAudience, EventEnvelope, EventRoute},
    models::{
        changes::{ChangeRecord, repository as changes},
        lists::repository::{self as lists, ItemFields, SaveItem},
        runtime,
        tables::repository as tables,
        workspace_scope::WorkspaceScope,
    },
};

/// One edit whose subject changed or became inaccessible since the run.
#[derive(Debug, Serialize)]
pub struct Conflict {
    pub subject_type: &'static str,
    pub subject_id: String,
    pub operation: String,
}

/// Report accepted reversals and conflicts in newest-first order.
#[derive(Debug, Default, Serialize)]
pub struct RevertResult {
    pub reverted: usize,
    pub conflicts: Vec<Conflict>,
}

/// Undo the tables and lists portion of a scoped run. Called by Work after
/// authorizing the human. Every inverse and its revert stamp share a commit.
/// Retries skip stamped changes, and later edits remain in place on conflict.
pub async fn revert_run(editor: &Editor<'_>, run_id: Uuid) -> Result<RevertResult> {
    if editor.run.is_some() {
        return Err(laravel::abort(403));
    }
    let scope = editor.scope();
    let run = runtime::find_run(scope, run_id)
        .await?
        .ok_or_else(|| laravel::abort(404))?;
    let result = revert_records(editor, run_id).await?;
    // This standalone command owns its summary. The Work coordinator
    // combines this adapter with other subject-specific inverses.
    let audience = if let Some(channel) = run.channel_id.as_deref() {
        EventAudience::Channel {
            channel_id: channel.parse()?,
        }
    } else if let Some(principal) = run.on_behalf_of_user_id.as_deref() {
        EventAudience::Recipient {
            user_id: principal.parse()?,
        }
    } else {
        EventAudience::Internal
    };
    let mut envelope = EventEnvelope::new(
        "run.reverted".parse()?,
        "internal".parse()?,
        Actor {
            kind: ActorType::Human,
            id: Some(editor.actor.parse()?),
        },
        audience,
    );
    envelope.subject = Some(format!(
        "/api/v1/workspaces/{}/agent-runs/{run_id}",
        scope.id()
    ));
    envelope.payload =
        Some(json!({"reverted": result.reverted, "conflicts": result.conflicts.len()}));
    envelope.public_payload = envelope.payload.clone();
    envelope.route = Some(EventRoute::Run {
        run_id: run_id.to_string().try_into()?,
    });
    envelope.run_id = Some(run_id);
    if let Some(chain) = run.causality_id {
        envelope.causality =
            Causality::from_event(chain, u32::try_from(run.causality_depth)?, None);
    }
    WorkspaceScope::transaction(|| {
        Box::pin(async {
            editor.log.append_current(scope, envelope).await?;
            Ok(())
        })
    })
    .await?;
    Ok(result)
}

/// Keep table writers and the EventLog counter in the same lock order
/// when Work reverses several tables and Docs in one transaction.
pub(crate) async fn lock_run_tables(scope: &WorkspaceScope, run: Uuid) -> Result<()> {
    let mut ids = std::collections::BTreeSet::new();
    for record in changes::pending(scope, run, &[ROW]).await? {
        if let Ok(id) = Uuid::parse_str(&record.subject_id)
            && let Some(row) = tables::revert_target(scope, id).await?
        {
            ids.insert(row.table_id);
        }
    }
    for id in ids {
        visible(tables::lock_table(scope, id).await)?;
    }
    Ok(())
}

/// Apply the table and list portion for the Work coordinator. It emits
/// the per-resource changes; the caller owns the aggregate run event.
pub(crate) async fn revert_records(editor: &Editor<'_>, run_id: Uuid) -> Result<RevertResult> {
    if editor.run.is_some() {
        return Err(laravel::abort(403));
    }
    editor.authorize(run_id.to_string(), ActionClass::ReversibleEdit)?;
    let scope = editor.scope();
    let mut result = RevertResult::default();
    for candidate in changes::pending(scope, run_id, &[ROW, ITEM]).await? {
        let apply = async || {
            // Lock each record separately. Locking an entire multi-table run
            // would invert the table-to-event lock order of concurrent writes.
            let Some(record) = changes::lock(scope, candidate.id).await? else {
                return Ok(None);
            };
            if record.reverted_at.is_some() {
                return Ok(None);
            }
            let applied = match record.subject_type.as_str() {
                ROW => revert_row(editor, &record).await?,
                ITEM => revert_item(editor, &record).await?,
                _ => false,
            };
            if applied {
                changes::stamp(scope, record.id, editor.actor, now()).await?;
            }
            Ok(Some(applied))
        };
        let reverted = if candidate.subject_type == ITEM {
            scope.serialize(apply).await?
        } else {
            WorkspaceScope::transaction(|| Box::pin(apply())).await?
        };
        match reverted {
            None => {}
            Some(true) => result.reverted += 1,
            Some(false) => result.conflicts.push(Conflict {
                subject_type: if candidate.subject_type == ROW {
                    "DataTableRow"
                } else {
                    "ListItem"
                },
                subject_id: candidate.subject_id,
                operation: candidate.operation,
            }),
        }
    }

    Ok(result)
}

async fn revert_row(editor: &Editor<'_>, record: &ChangeRecord) -> Result<bool> {
    let scope = editor.scope();
    let Ok(id) = Uuid::parse_str(&record.subject_id) else {
        return Ok(false);
    };
    let Some(row) = tables::revert_target(scope, id).await? else {
        return Ok(false);
    };
    if visible(tables::lock_table(scope, row.table_id).await)?.is_none() {
        return Ok(false);
    }
    let should_be_trashed = record.operation == "deleted";
    let Some(row) = visible(tables::row(scope, row.table_id, id, should_be_trashed).await)? else {
        return Ok(false);
    };
    let current = json!({
        "id": row.id, "table_id": row.table_id, "data": rows::cells(&row.data),
        "created_by": row.created_by, "deleted_at": row.deleted_at, "deleted_by": row.deleted_by,
    });
    if !matches_snapshot(&current, record.after.as_ref()) {
        return Ok(false);
    }
    let (updated, op) = match record.operation.as_str() {
        "created" | "restored" => (
            tables::set_row_trash(scope, &row, Some(editor.actor), true, now()).await?,
            "deleted",
        ),
        "deleted" => (
            tables::set_row_trash(scope, &row, None, false, now()).await?,
            "restored",
        ),
        "updated" => {
            let Some(data) = record
                .before
                .as_ref()
                .and_then(|before| before.get("data"))
                .and_then(legacy_data)
            else {
                return Ok(false);
            };
            (
                tables::replace_cells(scope, &row, Value::Object(rows::cells(&data)), now())
                    .await?,
                "updated",
            )
        }
        _ => return Ok(false),
    };
    rows::version_and_event(editor, Some(&row), &updated, op).await?;
    Ok(true)
}

async fn revert_item(editor: &Editor<'_>, record: &ChangeRecord) -> Result<bool> {
    let scope = editor.scope();
    let id = record.subject_id.as_str();
    let should_be_trashed = record.operation == "deleted";
    let Some(root) = visible(lists::item(scope, id, Some(should_be_trashed)).await)? else {
        return Ok(false);
    };
    let current = item_snapshot(scope, &root).await?;

    match record.operation.as_str() {
        "created" | "deleted" | "restored" => {
            let trash = !should_be_trashed;
            let ids = items::tree(scope, &root, trash).await?;
            if let Some(after) = record
                .after
                .as_ref()
                .filter(|after| after.get("members").is_some())
            {
                if items::batch_snapshot(scope, &ids).await? != *after {
                    return Ok(false);
                }
            } else if !matches_snapshot(&current, record.after.as_ref())
                || (trash && ids.len() != 1)
            {
                // A folder created by this run can later receive human work.
                // Reverting its creation must never trash those descendants.
                return Ok(false);
            }
            if !trash
                && visible_parent(scope, root.parent_id.as_deref(), root.is_folder, id)
                    .await?
                    .is_none()
            {
                return Ok(false);
            }
            items::apply_trash(editor, &root, &ids, trash).await?;
            editor
                .emit(
                    if trash {
                        "list.item.deleted"
                    } else {
                        "list.item.restored"
                    },
                    format!("list-items/{id}"),
                    "internal",
                )
                .await?;
        }
        "updated" => {
            if !matches_snapshot(&current, record.after.as_ref()) {
                return Ok(false);
            }
            let Some(before) = record.before.as_ref().and_then(Value::as_object) else {
                return Ok(false);
            };
            let mut fields = ItemFields::from(&root);
            for (name, value) in before {
                match name.as_str() {
                    "title" => copy_text(&mut fields.title, value),
                    "description" => fields.description = value.as_str().unwrap_or_default().into(),
                    "status" => copy_text(&mut fields.status, value),
                    "priority" => copy_text(&mut fields.priority, value),
                    "parent_id" => fields.parent_id = text(value),
                    "assignee_id" => fields.assignee_id = text(value),
                    "channel_id" => fields.channel_id = text(value),
                    "due_date" => {
                        fields.due_date = text(value).and_then(|date| date.parse::<Date>().ok())
                    }
                    "completed_at" => {
                        fields.completed_at = text(value)
                            .and_then(|time| time.replace(' ', "T").parse::<DateTime>().ok())
                    }
                    "position" => {
                        if let Some(position) = value
                            .as_i64()
                            .and_then(|position| i32::try_from(position).ok())
                        {
                            fields.position = position;
                        }
                    }
                    "estimated_cost" => {
                        fields.estimated_cost = if value.is_null() {
                            None
                        } else {
                            value
                                .as_str()
                                .map_or_else(|| value.to_string(), str::to_owned)
                                .parse::<Decimal>()
                                .ok()
                        }
                    }
                    // Other fields are immutable via list tooling. Refuse an
                    // unknown operation so a partial inverse cannot be stamped.
                    "collaborator_ids" | "created_at" | "updated_at" => {}
                    _ => return Ok(false),
                }
            }
            if before.contains_key("parent_id")
                && visible_parent(scope, fields.parent_id.as_deref(), root.is_folder, id)
                    .await?
                    .is_none()
            {
                return Ok(false);
            }
            if before.contains_key("status")
                && items::is_done(&lists::statuses(scope).await?, &fields.status).is_err()
            {
                return Ok(false);
            }
            let collaborators = before
                .get("collaborator_ids")
                .cloned()
                .map(serde_json::from_value::<Vec<String>>)
                .transpose()?;
            if foreign_references(editor, &fields, before, collaborators.as_deref()).await? {
                return Ok(false);
            }
            lists::save_item(scope, SaveItem::Existing(id), fields, now()).await?;
            if let Some(collaborators) = collaborators {
                lists::replace_collaborators(scope, id, &collaborators).await?;
            }
            editor
                .emit("list.item.updated", format!("list-items/{id}"), "internal")
                .await?;
        }
        _ => return Ok(false),
    }
    Ok(true)
}

async fn foreign_references(
    editor: &Editor<'_>,
    fields: &ItemFields,
    before: &serde_json::Map<String, Value>,
    collaborators: Option<&[String]>,
) -> Result<bool> {
    let assignee = before
        .contains_key("assignee_id")
        .then_some(fields.assignee_id.as_deref())
        .flatten();
    let channel = before
        .contains_key("channel_id")
        .then_some(fields.channel_id.as_deref())
        .flatten();
    Ok(visible(
        items::check_references(editor, assignee, channel, collaborators.unwrap_or_default()).await,
    )?
    .is_none())
}

async fn visible_parent(
    scope: &WorkspaceScope,
    parent: Option<&str>,
    folder: bool,
    subject: &str,
) -> Result<Option<()>> {
    match items::check_parent(scope, parent, folder, Some(subject)).await {
        Err(error) if error.status() == StatusCode::UNPROCESSABLE_ENTITY => Ok(None),
        result => visible(result),
    }
}

async fn item_snapshot(
    scope: &WorkspaceScope,
    root: &crate::models::lists::ListItem,
) -> Result<Value> {
    let mut snapshot = items::snapshot(scope, root).await?;
    snapshot["id"] = json!(root.id);
    snapshot["workspace_id"] = json!(root.workspace_id);
    Ok(snapshot)
}

fn visible<T>(result: Result<T>) -> Result<Option<T>> {
    match result {
        Ok(value) => Ok(Some(value)),
        Err(error) if error.status() == StatusCode::NOT_FOUND => Ok(None),
        Err(error) => Err(error),
    }
}

fn copy_text(target: &mut String, value: &Value) {
    if let Some(value) = value.as_str() {
        *target = value.into();
    }
}

fn text(value: &Value) -> Option<String> {
    value.as_str().map(str::to_owned)
}

/// PHP history stored model JSON columns as encoded strings.
fn legacy_data(value: &Value) -> Option<Value> {
    match value {
        Value::String(value) => serde_json::from_str::<Value>(value).ok(),
        Value::Array(_) | Value::Object(_) => Some(value.clone()),
        _ => None,
    }
    .filter(|value| value.is_object() || value.as_array().is_some_and(Vec::is_empty))
}

/// Compare only recorded attributes for an update. This lets a run revert its
/// own edits without overwriting a later edit to an unrelated item field.
fn matches_snapshot(current: &Value, snapshot: Option<&Value>) -> bool {
    snapshot.and_then(Value::as_object).is_none_or(|fields| {
        fields.iter().all(|(key, value)| {
            if ["created_at", "updated_at"].contains(&key.as_str()) {
                return true;
            }
            let found = current.get(key).unwrap_or(&Value::Null);
            if key == "data" {
                return legacy_data(value)
                    .is_some_and(|data| rows::cells(&data) == rows::cells(found));
            }
            found == value
                || match (found, value) {
                    (Value::Bool(found), Value::Number(raw)) => {
                        raw.as_i64() == Some(i64::from(*found))
                    }
                    (Value::String(found), Value::String(raw)) => found.replace('T', " ") == *raw,
                    _ => false,
                }
        })
    })
}

#[cfg(test)]
mod tests {
    use super::matches_snapshot;
    use serde_json::json;

    #[test]
    fn unrelated_fields_do_not_prevent_inverse_but_newer_edits_do() {
        let actual = json!({"title":"Updated by the agent", "description":"Added by a human"});
        assert!(matches_snapshot(
            &actual,
            Some(&json!({"title":"Updated by the agent"}))
        ));
        assert!(!matches_snapshot(&actual, Some(&json!({"description":""}))));
        assert!(matches_snapshot(
            &json!({"data":{"key":9}}),
            Some(&json!({"data":"{\"key\":9}"}))
        ));
    }
}
