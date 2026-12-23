//! PHP Ruby capability adapters over the scoped Tables, Lists and Docs APIs.
//! Registry authorization is unchanged and write callbacks share the VFS journal.

use std::{collections::BTreeMap, sync::Arc, time::Instant};

use async_trait::async_trait;
use laravel::{Result, str::Uuid};
use opencompany_ai::ToolDefinition;
use opencompany_authz::policy::ActionClass;
use serde_json::{Value, json};
use vfs_shell::ShellError;

use crate::{
    domains::{
        code_mode::catalog::php_definition,
        docs::Documents,
        events::EventLog,
        memory,
        runtime::tools::{Tool, ToolContext, ToolRegistry, ToolSource, ToolSpec},
        tables_lists::{items, rows, views},
        workspace_view::WorkspaceView,
    },
    models::{lists::repository as lists, tables::repository as tables, workspaces},
};

use super::{Binding, audit, lists as list_mount, tables as table_mount};

/// The reviewed adapters. Each one also belongs in its area's [`Reach`](super::mounts::Reach),
/// so that the agent's settings page lists it.
pub(super) const NAMES: [&str; 7] = [
    "list_tables",
    "get_table_rows",
    "search_table_rows",
    "search_documents",
    "list_projects",
    "create_list_item",
    "update_table_row",
];

/// Attach only the reviewed adapters. Discovery and execution share this registry.
pub(super) fn register(registry: &mut ToolRegistry, events: EventLog) -> Result<()> {
    for name in NAMES {
        let definition = php_definition(name)
            .ok_or_else(|| laravel::Error::msg("Missing Ruby capability descriptor."))?;
        registry.register(Arc::new(Adapter { definition, events }))?;
    }
    Ok(())
}

struct Adapter {
    definition: ToolDefinition,
    events: EventLog,
}

#[async_trait]
impl Tool for Adapter {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            definition: self.definition.clone(),
            action_class: if self.stages_code_writes() {
                ActionClass::ReversibleEdit
            } else {
                ActionClass::Read
            },
            source: ToolSource::BuiltIn,
            model_visible: false,
            definition_revision: None,
        }
    }

    fn stages_code_writes(&self) -> bool {
        matches!(
            self.definition.name.as_str(),
            "create_list_item" | "update_table_row"
        )
    }

    async fn execute(&self, context: &ToolContext<'_>, arguments: Value) -> Result<Value> {
        let actor = Binding::new(context, self.events, false).map_err(shell_error)?;
        let view =
            WorkspaceView::for_agent(actor.scope(), actor.agent, actor.represented()).await?;
        let result = match self.definition.name.as_str() {
            "list_tables" => table_list(&view).await,
            "get_table_rows" | "search_table_rows" => table_rows(&actor, &view, &arguments).await,
            "search_documents" => search_docs(&actor, &arguments).await,
            "list_projects" => projects(&view, &arguments).await,
            "update_table_row" => update_row(&actor, &view, &arguments).await,
            "create_list_item" => create_item(&actor, &arguments).await,
            _ => Err(laravel::abort(404)),
        };
        // A scoped domain rejection is definitive. The bridge turns this
        // typed envelope into a Ruby exception and discards earlier drafts.
        match result {
            Ok(output) => Ok(output),
            Err(error) if matches!(error.status().as_u16(), 403 | 404 | 409 | 422) => {
                let code = error
                    .downcast_ref::<ShellError>()
                    .map_or("operation_rejected", |error| error.code);
                Ok(json!({"ok": false, "error": {"code": code}}))
            }
            Err(error) => Err(error),
        }
    }
}

fn shell_error(error: ShellError) -> laravel::Error {
    laravel::Error::new(422, error)
}

fn uuid(args: &Value, key: &str) -> Result<Uuid> {
    Uuid::parse_str(args[key].as_str().unwrap_or_default())
        .map_err(|_| shell_error(ShellError::invalid("Expected a record UUID.")))
}

/// Return the same array and count fields as PHP's list_tables.
async fn table_list(view: &WorkspaceView) -> Result<Value> {
    let mut result = Vec::new();
    for table in views::tables(view, 100).await? {
        let (columns, rows) = tables::counts(view.scope(), table.id).await?;
        let creator = match &table.created_by {
            Some(id) => workspaces::participant(view.scope(), id)
                .await?
                .map(|user| user.name),
            None => None,
        };
        result.push(json!({"id": table.id, "name": table.name, "description": table.description,
            "columns": columns, "rows": rows, "createdBy": creator.as_deref().unwrap_or("Unknown")}));
    }
    Ok(json!(result))
}

/// PHP returns flat row hashes and uses offsets, independently of VFS cursors.
async fn table_rows(actor: &Binding<'_>, view: &WorkspaceView, args: &Value) -> Result<Value> {
    let table = views::live_table(view, uuid(args, "tableId")?).await?;
    let limit = args["limit"].as_i64().unwrap_or(25).clamp(0, 100) as u64;
    let offset = args["offset"].as_i64().unwrap_or(0).max(0) as u64;
    let data = tables::ruby_rows(
        view.scope(),
        table.id,
        args["search"].as_str(),
        offset,
        limit,
    )
    .await?;
    let columns: BTreeMap<_, _> = views::columns(view, &table)
        .await?
        .into_iter()
        .map(|column| (column.id.to_string(), column.name))
        .collect();
    let mut results = Vec::with_capacity(data.len());
    for row in data {
        let row = if let Some(journal) = &actor.record_drafts {
            let mut journal = journal.lock().await;
            journal.observe_row(&row).map_err(shell_error)?;
            journal.return_row((table.id, row.id));
            match journal.row((table.id, row.id), false, "/tables") {
                Some(Ok(draft)) => draft,
                Some(Err(_)) => continue,
                None => row,
            }
        } else {
            row
        };
        let mut flat = serde_json::Map::new();
        if let Some(data) = row.data.as_object() {
            for (id, value) in data {
                let key = columns.get(id).unwrap_or(id);
                flat.insert(key.into(), value.clone());
            }
        }
        flat.insert("_id".into(), json!(row.id));
        results.push(Value::Object(flat));
    }
    Ok(json!(results))
}

/// Preserve PHP's keyword, semantic and mixed result envelopes. The
/// underlying retrieval uses Avok's scoped memory index and Docs ACL.
async fn search_docs(actor: &Binding<'_>, args: &Value) -> Result<Value> {
    let docs = Documents::for_agent(actor.scope(), actor.agent, actor.represented()).await?;
    let query = args["query"].as_str().unwrap_or_default();
    let mode = args["mode"].as_str().unwrap_or("auto");
    let limit = args["limit"].as_i64().unwrap_or(5).clamp(0, 20) as usize;
    let mut semantic = Vec::new();
    if mode != "keyword" && limit > 0 {
        let allowed: Vec<_> = docs
            .list(None, false)
            .await?
            .into_iter()
            .filter(|header| !header.is_folder)
            .map(|header| header.id)
            .collect();
        if let Ok(hits) = memory::search(actor.scope(), &allowed, query, limit, 0.5).await {
            for hit in hits {
                let Ok(doc) = docs.read(&hit.document_id).await else {
                    continue;
                };
                let mut wire = document_result(&doc, &hit.content);
                wire["similarity"] = json!((hit.similarity * 100.0).round());
                semantic.push(wire);
            }
            if mode == "semantic" || semantic.len() >= 2 {
                return Ok(
                    json!({"mode": "semantic", "count": semantic.len(), "results": semantic}),
                );
            }
        }
    }
    let mut keyword = Vec::new();
    for header in docs.keyword_search(query).await?.into_iter().take(limit) {
        let doc = docs.read(&header.id).await?;
        keyword.push(document_result(&doc, &doc.content));
    }
    if mode == "auto" && !semantic.is_empty() {
        return Ok(
            json!({"mode": "auto", "count": semantic.len() + keyword.len(), "semantic": semantic, "keyword": keyword}),
        );
    }
    Ok(json!({"mode": "keyword", "count": keyword.len(), "results": keyword}))
}

fn document_result(doc: &crate::models::docs::Document, content: &str) -> Value {
    let snippet = excerpt(content, 300);
    json!({"id": doc.id, "name": doc.title, "title": doc.title, "type": "document",
        "snippet": snippet, "updatedAt": doc.updated_at.map(|timestamp| timestamp.to_string())})
}

fn excerpt(content: &str, limit: usize) -> String {
    let mut chars = content.chars();
    let prefix: String = chars.by_ref().take(limit).collect();
    if chars.next().is_some() {
        format!("{}...", prefix.trim_end())
    } else {
        prefix
    }
}

/// List project identifiers the structured list-create tool accepts.
async fn projects(view: &WorkspaceView, args: &Value) -> Result<Value> {
    let mut result = Vec::new();
    for project in lists::ruby_projects(view.scope(), args["parentId"].as_str()).await? {
        let count = lists::project_item_count(view.scope(), &project.id).await?;
        let mut entry = json!({"id": project.id, "title": project.title});
        if count > 0 {
            entry["itemCount"] = json!(count);
        }
        if !project.description.is_empty() {
            entry["description"] = json!(excerpt(&project.description, 120));
        }
        result.push(entry);
    }
    Ok(json!(result))
}

/// Stage the already-authorized row edit with the same conflict and event
/// boundary used by the VFS. The tool takes no version, so the script must get
/// the row from a row query first. Schema edits require their own capability.
async fn update_row(actor: &Binding<'_>, view: &WorkspaceView, args: &Value) -> Result<Value> {
    let stage = actor
        .context
        .staged_vfs
        .ok_or_else(|| laravel::abort(403))?;
    let journal = actor
        .record_drafts
        .as_ref()
        .ok_or_else(|| laravel::abort(403))?;
    let row = tables::live_row(view.scope(), uuid(args, "rowId")?).await?;
    let table = views::live_table(view, row.table_id).await?;
    let path = format!("/tables/by-id/{}/rows/by-id/{}.json", table.id, row.id);
    let facts = actor.editor_facts(&path).await.map_err(shell_error)?;
    let editor = actor.mount_editor(&facts);
    editor.authorize(row.id.to_string(), ActionClass::ReversibleEdit)?;
    let columns = views::columns(view, &table).await?;
    let changes = table_mount::resolve_cells_by_name(&columns, rows::cells(&args["data"]), true)
        .map_err(shell_error)?;
    let mut journal = journal.lock().await;
    journal.observe_row(&row).map_err(shell_error)?;
    let row = journal
        .row((table.id, row.id), false, &path)
        .transpose()
        .map_err(shell_error)?
        .unwrap_or(row);
    let replace = args["merge"] == false;
    let mut next = changes.clone();
    if !replace {
        next = rows::cells(&row.data);
        next.extend(changes.clone());
    }
    if !journal.unseen_columns(&row, &next).is_empty() {
        return Err(shell_error(table_mount::unread_row(&path)));
    }
    let before = table_mount::drafted_row(&table, &row, &path, "unchanged");
    let row = if replace {
        journal.replace_row(row, changes)
    } else {
        journal.edit_row(row, changes)
    }
    .map_err(shell_error)?;
    drop(journal);
    let changed = table_mount::drafted_row(&table, &row, &path, "updated");
    let event = audit::mutation(
        actor,
        "patch",
        &path,
        "reversible_edit",
        Instant::now(),
        Some(&before.entry),
        &changed,
    )?;
    stage
        .buffer(actor, "update_table_row", &path, vec![event])
        .await;
    Ok(json!("Row updated."))
}

/// Stage creation using the regular List editor, retaining its scoped reference
/// checks and default assignment for PHP's structured tool.
async fn create_item(actor: &Binding<'_>, args: &Value) -> Result<Value> {
    let stage = actor
        .context
        .staged_vfs
        .ok_or_else(|| laravel::abort(403))?;
    let journal = actor
        .record_drafts
        .as_ref()
        .ok_or_else(|| laravel::abort(403))?;
    let optional = |name: &str| args[name].as_str().map(str::to_owned);
    let is_folder = args["isFolder"] == true;
    let input = items::NewItem {
        title: optional("title").unwrap_or_default(),
        description: optional("description"),
        parent_id: optional("parentId"),
        status: optional("status"),
        priority: optional("priority"),
        assignee_id: optional("assigneeId").or_else(|| (!is_folder).then(|| actor.agent.into())),
        channel_id: optional("channelId"),
        due_date: args["dueDate"]
            .as_str()
            .map(str::parse)
            .transpose()
            .map_err(|_| {
                shell_error(ShellError::invalid("Expected a date in YYYY-MM-DD format."))
            })?,
        collaborator_ids: args["collaboratorIds"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .map(str::to_owned)
            .collect(),
        is_folder,
    };
    let facts = actor.editor_facts("/lists").await.map_err(shell_error)?;
    let editor = actor.mount_editor(&facts);
    let item = items::draft_create(&editor, Uuid::new_v4().to_string(), &input).await?;
    let mut output = json!({"id": item.id, "title": item.title, "status": item.status, "priority": item.priority});
    if !item.description.is_empty() {
        output["description"] = json!(item.description);
    }
    if item.is_folder {
        output["isFolder"] = json!(true);
    }
    for (field, value) in [
        ("parentId", &item.parent_id),
        ("assigneeId", &item.assignee_id),
        ("channelId", &item.channel_id),
    ] {
        if let Some(value) = value {
            output[field] = json!(value);
        }
    }
    if let Some(due_date) = item.due_date {
        output["dueDate"] = json!(due_date.to_string());
    }
    if let Some(user) = workspaces::participant(actor.scope(), actor.agent).await? {
        output["createdBy"] = json!(user.name);
    }
    if let Some(ref id) = item.assignee_id
        && let Some(user) = workspaces::participant(actor.scope(), id).await?
    {
        output["assignee"] = json!(user.name);
    }
    if !input.collaborator_ids.is_empty() {
        let mut collaborators = Vec::new();
        for id in &input.collaborator_ids {
            if let Some(user) = workspaces::participant(actor.scope(), id).await? {
                collaborators.push(json!({"id": id, "name": user.name}));
            }
        }
        output["collaborators"] = json!(collaborators);
    }
    let item = journal
        .lock()
        .await
        .create_item(item, input)
        .map_err(shell_error)?;
    let path = format!("/lists/by-id/{}", item.id);
    let changed = list_mount::changed(&path, item, "created");
    let event = audit::mutation(
        actor,
        "write",
        &path,
        "reversible_edit",
        Instant::now(),
        None,
        &changed,
    )?;
    stage
        .buffer(actor, "create_list_item", &path, vec![event])
        .await;
    Ok(output)
}
