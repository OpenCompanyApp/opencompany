//! Table creation, schema mutation and duplication under the owning table lock.

use std::collections::BTreeMap;

use laravel::{Result, str::Uuid};
use opencompany_authz::policy::ActionClass;
use serde_json::Value;

use super::{Editor, now, rows};
use crate::models::tables::{
    DataTable, DataTableColumn, DataTableView,
    repository::{self, ColumnFields, TableFields, ViewFields},
};
use crate::models::workspace_scope::WorkspaceScope;

pub(crate) async fn create_table(
    editor: &Editor<'_>,
    name: String,
    description: Option<String>,
    icon: Option<String>,
    columns: Vec<ColumnFields>,
) -> Result<DataTable> {
    let scope = editor.scope();
    editor.authorize(scope.id().to_string(), ActionClass::Structural)?;
    WorkspaceScope::transaction(|| {
        Box::pin(async {
            let table = repository::save_table(
                scope,
                Uuid::new_v4(),
                true,
                TableFields {
                    name,
                    description,
                    icon,
                },
                Some(editor.actor.to_owned()),
                now(),
            )
            .await?;
            for fields in columns {
                repository::save_column(scope, table.id, None, fields, now()).await?;
            }
            editor
                .emit("table.created", format!("tables/{}", table.id), "internal")
                .await?;
            Ok(table)
        })
    })
    .await
}

/// Update nullable metadata while holding the same lock used by deletion.
pub(crate) async fn update_table(
    editor: &Editor<'_>,
    id: Uuid,
    name: Option<String>,
    description: Option<Option<String>>,
    icon: Option<Option<String>>,
) -> Result<DataTable> {
    let scope = editor.scope();
    WorkspaceScope::transaction(|| {
        Box::pin(async {
            let table = repository::lock_table(scope, id).await?;
            editor.authorize(id.to_string(), ActionClass::Structural)?;
            let result = repository::save_table(
                scope,
                id,
                false,
                TableFields {
                    name: name.unwrap_or(table.name),
                    description: description.unwrap_or(table.description),
                    icon: icon.unwrap_or(table.icon),
                },
                None,
                now(),
            )
            .await?;
            editor
                .emit("table.updated", format!("tables/{id}"), "internal")
                .await?;
            Ok(result)
        })
    })
    .await
}

/// Table definition lifecycle; rows retain their independent trash state.
pub(crate) enum TrashOperation {
    Delete,
    Restore,
    Purge,
}

pub(crate) async fn table_trash(
    editor: &Editor<'_>,
    id: Uuid,
    operation: TrashOperation,
) -> Result<()> {
    let scope = editor.scope();
    WorkspaceScope::transaction(|| {
        Box::pin(async {
            repository::lock_table_state(scope, id, !matches!(operation, TrashOperation::Delete))
                .await?;
            let (class, event) = match operation {
                TrashOperation::Delete => (ActionClass::Delete, "table.delete"),
                TrashOperation::Restore => (ActionClass::ReversibleEdit, "table.restore"),
                TrashOperation::Purge => (ActionClass::Purge, "table.purge"),
            };
            editor.authorize_trash(id.to_string(), class)?;
            let at = now();
            match operation {
                TrashOperation::Delete => {
                    repository::set_table_trash(scope, id, Some(at), at).await?
                }
                TrashOperation::Restore => repository::set_table_trash(scope, id, None, at).await?,
                TrashOperation::Purge => repository::remove_table(scope, id).await?,
            }
            editor
                .emit(event, format!("tables/{id}"), "workspace_trash")
                .await
        })
    })
    .await
}

/// Apply a validated column create or patch to the latest locked schema.
pub(crate) async fn save_column(
    editor: &Editor<'_>,
    table: Uuid,
    id: Option<Uuid>,
    edit: impl FnOnce(ColumnFields) -> Result<ColumnFields> + Send,
) -> Result<DataTableColumn> {
    let scope = editor.scope();
    WorkspaceScope::transaction(|| {
        Box::pin(async {
            repository::lock_table(scope, table).await?;
            let defaults = if let Some(id) = id {
                column_fields(repository::column(scope, table, id).await?)
            } else {
                let order = repository::columns(scope, table)
                    .await?
                    .last()
                    .map_or(Some(0), |column| column.order.checked_add(1))
                    .ok_or_else(|| {
                        super::invalid("order", "The column order limit was reached.")
                    })?;
                ColumnFields {
                    name: String::new(),
                    kind: "text".into(),
                    options: None,
                    required: false,
                    order,
                }
            };
            editor.authorize(id.unwrap_or(table).to_string(), ActionClass::Structural)?;
            let column = repository::save_column(scope, table, id, edit(defaults)?, now()).await?;
            editor
                .emit(
                    if id.is_some() {
                        "table.column.updated"
                    } else {
                        "table.column.created"
                    },
                    format!("tables/{table}/columns/{}", column.id),
                    "internal",
                )
                .await?;
            Ok(column)
        })
    })
    .await
}

pub(crate) async fn delete_column(editor: &Editor<'_>, table: Uuid, id: Uuid) -> Result<()> {
    let scope = editor.scope();
    WorkspaceScope::transaction(|| {
        Box::pin(async {
            repository::lock_table(scope, table).await?;
            editor.authorize(id.to_string(), ActionClass::Structural)?;
            repository::remove_column(scope, table, id).await?;
            editor
                .emit(
                    "table.column.deleted",
                    format!("tables/{table}/columns/{id}"),
                    "internal",
                )
                .await
        })
    })
    .await
}

/// Reorder a complete command atomically so a missing column cannot yield
/// partially applied positions.
pub(crate) async fn reorder_columns(
    editor: &Editor<'_>,
    table: Uuid,
    positions: Vec<(Uuid, i32)>,
) -> Result<()> {
    let scope = editor.scope();
    WorkspaceScope::transaction(|| {
        Box::pin(async {
            repository::lock_table(scope, table).await?;
            editor.authorize(table.to_string(), ActionClass::Structural)?;
            for (id, position) in positions {
                repository::set_column_position(scope, table, id, position, now()).await?;
            }
            editor
                .emit(
                    "table.columns.reordered",
                    format!("tables/{table}/columns"),
                    "internal",
                )
                .await
        })
    })
    .await
}

/// Resolve every column reference before storing a new or patched saved view.
pub(crate) async fn save_view(
    editor: &Editor<'_>,
    table: Uuid,
    id: Option<Uuid>,
    edit: impl FnOnce(ViewFields) -> (ViewFields, Vec<Uuid>) + Send,
) -> Result<DataTableView> {
    let scope = editor.scope();
    WorkspaceScope::transaction(|| {
        Box::pin(async {
            repository::lock_table(scope, table).await?;
            let defaults = if let Some(id) = id {
                view_fields(repository::view(scope, table, id).await?)
            } else {
                ViewFields {
                    name: String::new(),
                    kind: "grid".into(),
                    filters: None,
                    sorts: None,
                    hidden_columns: None,
                    config: None,
                }
            };
            editor.authorize(id.unwrap_or(table).to_string(), ActionClass::ReversibleEdit)?;
            let (fields, columns) = edit(defaults);
            for id in columns {
                repository::column(scope, table, id).await?;
            }
            let view = repository::save_view(scope, table, id, fields, now()).await?;
            editor
                .emit(
                    if id.is_some() {
                        "table.view.updated"
                    } else {
                        "table.view.created"
                    },
                    format!("tables/{table}/views/{}", view.id),
                    "internal",
                )
                .await?;
            Ok(view)
        })
    })
    .await
}

pub(crate) async fn delete_view(editor: &Editor<'_>, table: Uuid, id: Uuid) -> Result<()> {
    let scope = editor.scope();
    WorkspaceScope::transaction(|| {
        Box::pin(async {
            repository::lock_table(scope, table).await?;
            editor.authorize(id.to_string(), ActionClass::Purge)?;
            repository::remove_view(scope, table, id).await?;
            editor
                .emit(
                    "table.view.deleted",
                    format!("tables/{table}/views/{id}"),
                    "internal",
                )
                .await
        })
    })
    .await
}

/// Clone the source schema, views and live cells in one transaction. Each
/// copied column gets an independent ID and every reference is remapped.
pub(crate) async fn duplicate(editor: &Editor<'_>, source: Uuid) -> Result<DataTable> {
    let scope = editor.scope();
    WorkspaceScope::transaction(|| {
        Box::pin(async {
            let table = repository::lock_table(scope, source).await?;
            editor.authorize(source.to_string(), ActionClass::Structural)?;
            let name = format!("{} Copy", table.name.chars().take(250).collect::<String>());
            let copy = repository::save_table(
                scope,
                Uuid::new_v4(),
                true,
                TableFields {
                    name,
                    description: table.description,
                    icon: table.icon,
                },
                Some(editor.actor.to_owned()),
                now(),
            )
            .await?;
            let mut columns = BTreeMap::new();
            for column in repository::columns(scope, source).await? {
                let from = column.id.to_string();
                let to =
                    repository::save_column(scope, copy.id, None, column_fields(column), now())
                        .await?;
                columns.insert(from, to.id.to_string());
            }
            for view in repository::views(scope, source).await? {
                let mut fields = view_fields(view);
                for value in [
                    &mut fields.filters,
                    &mut fields.sorts,
                    &mut fields.hidden_columns,
                    &mut fields.config,
                ]
                .into_iter()
                .flatten()
                {
                    remap(value, &columns);
                }
                repository::save_view(scope, copy.id, None, fields, now()).await?;
            }
            let mut after = None;
            loop {
                let page = repository::rows_after(scope, source, after).await?;
                for row in &page {
                    let data = rows::cells(&row.data)
                        .into_iter()
                        .filter_map(|(id, cell)| columns.get(&id).map(|new| (new.clone(), cell)))
                        .collect();
                    repository::insert_row(
                        scope,
                        copy.id,
                        Value::Object(data),
                        Some(editor.actor),
                        now(),
                    )
                    .await?;
                }
                if page.len() < 100 {
                    break;
                }
                after = page.last().map(|row| row.id);
            }
            editor
                .emit("table.created", format!("tables/{}", copy.id), "internal")
                .await?;
            Ok(copy)
        })
    })
    .await
}

fn column_fields(column: DataTableColumn) -> ColumnFields {
    ColumnFields {
        name: column.name,
        kind: column.r#type,
        options: column.options,
        required: column.required,
        order: column.order,
    }
}

fn view_fields(view: DataTableView) -> ViewFields {
    ViewFields {
        name: view.name,
        kind: view.r#type,
        filters: view.filters,
        sorts: view.sorts,
        hidden_columns: view.hidden_columns,
        config: view.config,
    }
}

fn remap(value: &mut Value, columns: &BTreeMap<String, String>) {
    match value {
        Value::Array(values) => values.iter_mut().for_each(|value| remap(value, columns)),
        Value::Object(values) => values.values_mut().for_each(|value| remap(value, columns)),
        Value::String(id) => {
            if let Some(new) = columns.get(id) {
                id.clone_from(new);
            }
        }
        _ => {}
    }
}

/// Sweep only expired table definitions in presets permitting automatic purge.
/// Recheck each candidate under its table lock before removing any children.
pub(crate) async fn purge_expired() -> Result<()> {
    use laravel::time::ToSpan;
    use opencompany_authz::{Effect, policy::preset_gate};

    use crate::{
        domains::events::{Actor, ActorType, EventAudience, EventEnvelope, EventLog, EventRoute},
        models::global_tables,
    };

    let cutoff = now().checked_sub(30.days())?;
    let log = laravel::resolve::<EventLog>().await?;
    for workspace in global_tables::table_retention_workspaces(cutoff).await? {
        let scope = WorkspaceScope::new(workspace);
        let facts = global_tables::scoped_workspace_policy(&scope).await?;
        if preset_gate(ActionClass::Purge, facts.preset) != Effect::Allow {
            continue;
        }
        let mut after = None;
        loop {
            let candidates = repository::expired_definitions(&scope, cutoff, after).await?;
            for candidate in &candidates {
                WorkspaceScope::transaction(|| {
                    Box::pin(async {
                        let table =
                            match repository::lock_table_state(&scope, candidate.id, true).await {
                                Ok(table) => table,
                                Err(error)
                                    if error.status() == laravel::http::StatusCode::NOT_FOUND =>
                                {
                                    return Ok(());
                                }
                                Err(error) => return Err(error),
                            };
                        let policy = global_tables::scoped_workspace_policy(&scope).await?;
                        if table.deleted_at.is_some_and(|date| date <= cutoff)
                            && preset_gate(ActionClass::Purge, policy.preset) == Effect::Allow
                        {
                            repository::remove_table(&scope, table.id).await?;
                            let mut event = EventEnvelope::new(
                                "table.purge".parse()?,
                                "workspace_trash".parse()?,
                                Actor {
                                    kind: ActorType::System,
                                    id: None,
                                },
                                EventAudience::Workspace,
                            );
                            event.route = Some(EventRoute::Object);
                            event.subject = Some(format!(
                                "/api/v1/workspaces/{workspace}/tables/{}",
                                table.id
                            ));
                            log.append_current(&scope, event).await?;
                        }
                        Ok(())
                    })
                })
                .await?;
            }
            if candidates.len() < 100 {
                break;
            }
            after = candidates.last().map(|table| table.id);
        }
    }
    Ok(())
}
