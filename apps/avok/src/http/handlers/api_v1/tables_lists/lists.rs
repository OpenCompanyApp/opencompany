//! HTTP projection for workspace lists, comments, settings and directories.

use laravel::{
    Result,
    http::{Json, Request, StatusCode},
    numeric::Decimal,
    time::civil::Date,
};
use serde_json::{Value, json};

use super::{
    Body, Input, Path, bounded, choice, created, json_page, key, parse_page, query_fields, replay,
    response, timestamp,
};
use crate::{
    domains::{
        events::EventLog,
        tables_lists::{
            Editor, invalid,
            items::{self, ItemEdit, NewItem, PRIORITIES},
            list_settings,
        },
    },
    http::{
        api_v1::CursorPage,
        auth::{AuthorizedWorkspace, Principal},
    },
    models::{
        lists::{
            ListItem, ListItemComment, ListStatus, ListTemplate,
            repository::{self, StatusFields, TemplateFields},
        },
        tables_lists_page::{Page, page_directory},
        workspace_scope::WorkspaceScope,
        workspaces,
    },
};

async fn item_resource(scope: &WorkspaceScope, row: ListItem) -> Result<Value> {
    let ids = repository::collaborator_ids(scope, &row.id).await?;
    Ok(json!({
        "id": row.id, "parent_id": row.parent_id, "is_folder": row.is_folder, "title": row.title,
        "description": row.description, "status": row.status, "priority": row.priority,
        "assignee_id": row.assignee_id, "creator_id": row.creator_id, "channel_id": row.channel_id,
        "collaborator_ids": ids, "position": row.position, "estimated_cost": decimal_number(row.estimated_cost),
        "due_date": row.due_date, "completed_at": timestamp(row.completed_at), "created_at": timestamp(row.created_on),
        "updated_at": timestamp(row.updated_on), "deleted_at": timestamp(row.deleted_at),
    }))
}

fn comment_resource(row: ListItemComment) -> Value {
    json!({
        "id": row.id, "item_id": row.list_item_id, "author_id": row.author_id, "parent_id": row.parent_id,
        "content": row.content, "created_at": timestamp(row.created_on), "updated_at": timestamp(row.updated_on),
    })
}

fn status_resource(row: ListStatus) -> Value {
    json!({
        "id": row.id, "name": row.name, "slug": row.slug, "color": row.color, "icon": row.icon,
        "is_done": row.is_done, "is_default": row.is_default, "position": row.position,
    })
}

fn template_resource(row: ListTemplate) -> Value {
    json!({
        "id": row.id, "name": row.name, "description": row.description, "default_title": row.default_title,
        "default_description": row.default_description, "default_priority": row.default_priority,
        "default_assignee_id": row.default_assignee_id, "estimated_cost": decimal_number(row.estimated_cost),
        "tags": row.tags, "created_by": row.created_by_id, "is_active": row.is_active, "usage_count": row.usage_count,
    })
}

/// Preserve the database's exact decimal representation as a JSON number.
fn decimal_number(value: Option<Decimal>) -> Option<serde_json::Number> {
    value.and_then(|number| number.to_string().parse().ok())
}

pub(crate) async fn items_index(
    workspace: AuthorizedWorkspace,
    request: Request,
) -> Result<Json<CursorPage<Value>>> {
    let query = query_fields(&request);
    let page = parse_page(&query)?;
    let state = choice(
        "state",
        query.get("state").map_or("live", String::as_str),
        &["live", "trashed"],
    )?;
    let folder = query
        .get("kind")
        .map(|kind| choice("kind", kind, &["project", "item"]).map(|kind| kind == "project"))
        .transpose()?;
    let parent = query
        .get("parent_id")
        .map(|value| bounded("parent_id", value, 255))
        .transpose()?;
    let scope = workspace.scope();
    let page =
        repository::item_page(scope, state == "trashed", folder, parent.as_deref(), page).await?;
    let mut data = Vec::new();
    for row in page.data {
        data.push(item_resource(scope, row).await?);
    }
    Ok(json_page(
        Page {
            data,
            next: page.next,
            previous: page.previous,
        },
        |value| value,
    ))
}

pub(crate) async fn item_show(workspace: AuthorizedWorkspace, path: Path) -> Result<Body> {
    let row = repository::item(workspace.scope(), key(&path, "item")?, Some(false)).await?;
    Ok(response(item_resource(workspace.scope(), row).await?))
}

fn edit(input: &Input, title_required: bool, patch: bool) -> Result<ItemEdit> {
    let priority = input.text("priority", false, 10)?;
    if let Some(priority) = &priority {
        choice("priority", priority, PRIORITIES)?;
    }
    let collaborators = input.optional::<Vec<String>>("collaborator_ids")?;
    if let Some(collaborators) = &collaborators {
        for id in collaborators {
            bounded("collaborator_ids", id, 255)?;
        }
    }
    let date = input
        .nullable_text("due_date", 10)?
        .map(|value| {
            value
                .map(|value| {
                    value
                        .parse::<Date>()
                        .ok()
                        .filter(|date| date.to_string() == value)
                        .ok_or_else(|| invalid("due_date", "Enter a date as YYYY-MM-DD."))
                })
                .transpose()
        })
        .transpose()?;
    Ok(ItemEdit {
        title: input.text("title", title_required, 255)?,
        description: input.nullable_text("description", 65000)?,
        parent_id: input.nullable_text("parent_id", 255)?,
        status: input.text("status", false, 50)?,
        priority,
        assignee_id: input.nullable_text("assignee_id", 255)?,
        channel_id: input.nullable_text("channel_id", 255)?,
        due_date: date,
        collaborator_ids: collaborators,
        position: if patch {
            input.position("position")?
        } else {
            None
        },
    })
}

fn new_item(edit: ItemEdit, is_folder: bool, template: Option<&ListTemplate>) -> NewItem {
    NewItem {
        title: edit
            .title
            .or_else(|| template.map(|t| t.default_title.clone()))
            .unwrap_or_default(),
        description: edit
            .description
            .unwrap_or_else(|| template.and_then(|t| t.default_description.clone())),
        parent_id: edit.parent_id.flatten(),
        status: edit.status,
        priority: edit
            .priority
            .or_else(|| template.map(|t| t.default_priority.clone())),
        assignee_id: edit
            .assignee_id
            .unwrap_or_else(|| template.and_then(|t| t.default_assignee_id.clone())),
        channel_id: edit.channel_id.flatten(),
        due_date: edit.due_date.flatten(),
        collaborator_ids: edit.collaborator_ids.unwrap_or_default(),
        is_folder,
    }
}

pub(crate) async fn item_store(
    workspace: AuthorizedWorkspace,
    principal: Principal,
    request: Request,
) -> Result<Body> {
    let input = Input::request(&request)?;
    let item = new_item(
        edit(&input, true, false)?,
        input.optional("is_folder")?.unwrap_or(false),
        None,
    );
    let log = laravel::resolve::<EventLog>().await?;
    let editor = Editor::human(&workspace, principal.id(), &log);
    check_new_item(&editor, &item).await?;
    replay::command(
        workspace.scope(),
        principal.id(),
        &request,
        input.payload(),
        || {
            Box::pin(async {
                let row = items::create_item(&editor, item).await?;
                Ok(created(item_resource(workspace.scope(), row).await?))
            })
        },
    )
    .await
}

async fn check_new_item(editor: &Editor<'_>, item: &NewItem) -> Result<()> {
    items::check_parent(
        editor.scope(),
        item.parent_id.as_deref(),
        item.is_folder,
        None,
    )
    .await?;
    items::check_references(
        editor,
        item.assignee_id.as_deref(),
        item.channel_id.as_deref(),
        &item.collaborator_ids,
    )
    .await
}

pub(crate) async fn item_patch(
    workspace: AuthorizedWorkspace,
    principal: Principal,
    path: Path,
    request: Request,
) -> Result<Body> {
    let edit = edit(&Input::request(&request)?, false, true)?;
    let log = laravel::resolve::<EventLog>().await?;
    let row = items::update_item(
        &Editor::human(&workspace, principal.id(), &log),
        key(&path, "item")?,
        edit,
    )
    .await?;
    Ok(response(item_resource(workspace.scope(), row).await?))
}

pub(crate) async fn item_destroy(
    workspace: AuthorizedWorkspace,
    principal: Principal,
    path: Path,
    headers: laravel::http::HeaderMap,
) -> laravel::Result<axum::response::Response> {
    use crate::domains::work::trash::{Area, Target};
    super::super::work::trash_response(
        &workspace,
        &principal,
        Target {
            area: Area::ListItems,
            id: key(&path, "item")?,
            table: None,
        },
        &headers,
    )
    .await
}

pub(crate) async fn item_restore(
    workspace: AuthorizedWorkspace,
    principal: Principal,
    path: Path,
) -> Result<Body> {
    let log = laravel::resolve::<EventLog>().await?;
    let row = items::restore_item(
        &Editor::human(&workspace, principal.id(), &log),
        key(&path, "item")?,
    )
    .await?;
    Ok(response(item_resource(workspace.scope(), row).await?))
}

pub(crate) async fn items_order(
    workspace: AuthorizedWorkspace,
    principal: Principal,
    request: Request,
) -> Result<StatusCode> {
    let positions = Input::request(&request)?
        .positions::<String>(true)?
        .into_iter()
        .map(|p| (p.id, p.position, p.status))
        .collect();
    let log = laravel::resolve::<EventLog>().await?;
    items::reorder(&Editor::human(&workspace, principal.id(), &log), positions).await?;
    Ok(StatusCode::NO_CONTENT)
}

pub(crate) async fn comments_index(
    workspace: AuthorizedWorkspace,
    path: Path,
    request: Request,
) -> Result<Json<CursorPage<Value>>> {
    let page = parse_page(&query_fields(&request))?;
    let item = key(&path, "item")?;
    repository::item(workspace.scope(), item, Some(false)).await?;
    Ok(json_page(
        repository::comment_page(workspace.scope(), item, page).await?,
        comment_resource,
    ))
}

pub(crate) async fn comment_show(workspace: AuthorizedWorkspace, path: Path) -> Result<Body> {
    let item = key(&path, "item")?;
    repository::item(workspace.scope(), item, Some(false)).await?;
    Ok(response(comment_resource(
        repository::comment(workspace.scope(), item, key(&path, "comment")?).await?,
    )))
}

pub(crate) async fn comment_store(
    workspace: AuthorizedWorkspace,
    principal: Principal,
    path: Path,
    request: Request,
) -> Result<Body> {
    let input = Input::request(&request)?;
    let content = input.text("content", true, 65000)?.unwrap_or_default();
    let reply = input.nullable_text("parent_id", 255)?.flatten();
    let log = laravel::resolve::<EventLog>().await?;
    let item = key(&path, "item")?;
    repository::item(workspace.scope(), item, Some(false)).await?;
    if let Some(parent) = &reply
        && repository::comment(workspace.scope(), item, parent)
            .await?
            .parent_id
            .is_some()
    {
        return Err(laravel::abort(404));
    }
    replay::command(
        workspace.scope(),
        principal.id(),
        &request,
        input.payload(),
        || {
            Box::pin(async {
                let row = list_settings::add_comment(
                    &Editor::human(&workspace, principal.id(), &log),
                    item,
                    content,
                    reply,
                )
                .await?;
                Ok(created(comment_resource(row)))
            })
        },
    )
    .await
}

pub(crate) async fn comment_destroy(
    workspace: AuthorizedWorkspace,
    principal: Principal,
    path: Path,
) -> Result<StatusCode> {
    let log = laravel::resolve::<EventLog>().await?;
    list_settings::delete_comment(
        &Editor::human(&workspace, principal.id(), &log),
        key(&path, "item")?,
        key(&path, "comment")?,
    )
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

pub(crate) async fn statuses_index(
    workspace: AuthorizedWorkspace,
    request: Request,
) -> Result<Json<CursorPage<Value>>> {
    Ok(json_page(
        repository::status_page(workspace.scope(), parse_page(&query_fields(&request))?).await?,
        status_resource,
    ))
}

pub(crate) async fn status_show(workspace: AuthorizedWorkspace, path: Path) -> Result<Body> {
    Ok(response(status_resource(
        repository::status(workspace.scope(), key(&path, "status")?).await?,
    )))
}

pub(crate) async fn status_store(
    workspace: AuthorizedWorkspace,
    principal: Principal,
    request: Request,
) -> Result<Body> {
    let input = Input::request(&request)?;
    let is_done = input.optional("is_done")?.unwrap_or(false);
    let fields = StatusFields {
        name: input.text("name", true, 50)?.unwrap_or_default(),
        color: input.text("color", true, 30)?.unwrap_or_default(),
        icon: input.text("icon", true, 50)?.unwrap_or_default(),
        is_done,
        is_default: false,
    };
    let log = laravel::resolve::<EventLog>().await?;
    replay::command(
        workspace.scope(),
        principal.id(),
        &request,
        input.payload(),
        || {
            Box::pin(async {
                let status = list_settings::create_status(
                    &Editor::human(&workspace, principal.id(), &log),
                    fields,
                )
                .await?;
                Ok(created(status_resource(status)))
            })
        },
    )
    .await
}

pub(crate) async fn status_patch(
    workspace: AuthorizedWorkspace,
    principal: Principal,
    path: Path,
    request: Request,
) -> Result<Body> {
    let input = Input::request(&request)?;
    let name = input.text("name", false, 50)?;
    let color = input.text("color", false, 30)?;
    let icon = input.text("icon", false, 50)?;
    let is_done = input.optional("is_done")?;
    let is_default = input.optional("is_default")?;
    let log = laravel::resolve::<EventLog>().await?;
    let status = list_settings::update_status(
        &Editor::human(&workspace, principal.id(), &log),
        key(&path, "status")?,
        |row| StatusFields {
            name: name.unwrap_or_else(|| row.name.clone()),
            color: color.unwrap_or_else(|| row.color.clone()),
            icon: icon.unwrap_or_else(|| row.icon.clone()),
            is_done: is_done.unwrap_or(row.is_done),
            is_default: is_default.unwrap_or(row.is_default),
        },
    )
    .await?;
    Ok(response(status_resource(status)))
}

pub(crate) async fn status_destroy(
    workspace: AuthorizedWorkspace,
    principal: Principal,
    path: Path,
    request: Request,
) -> Result<StatusCode> {
    let replacement = query_fields(&request)
        .get("replacement_status")
        .map(|value| bounded("replacement_status", value, 50))
        .transpose()?;
    let log = laravel::resolve::<EventLog>().await?;
    list_settings::delete_status(
        &Editor::human(&workspace, principal.id(), &log),
        key(&path, "status")?,
        replacement.as_deref(),
    )
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

pub(crate) async fn statuses_order(
    workspace: AuthorizedWorkspace,
    principal: Principal,
    request: Request,
) -> Result<StatusCode> {
    let positions = Input::request(&request)?
        .positions::<String>(false)?
        .into_iter()
        .map(|p| (p.id, p.position))
        .collect();
    let log = laravel::resolve::<EventLog>().await?;
    list_settings::order_statuses(&Editor::human(&workspace, principal.id(), &log), positions)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

pub(crate) async fn templates_index(
    workspace: AuthorizedWorkspace,
    request: Request,
) -> Result<Json<CursorPage<Value>>> {
    let query = query_fields(&request);
    let page = parse_page(&query)?;
    let state = choice(
        "state",
        query.get("state").map_or("active", String::as_str),
        &["active", "all"],
    )?;
    Ok(json_page(
        repository::template_page(workspace.scope(), state == "active", page).await?,
        template_resource,
    ))
}

pub(crate) async fn template_show(workspace: AuthorizedWorkspace, path: Path) -> Result<Body> {
    Ok(response(template_resource(
        repository::template(workspace.scope(), key(&path, "template")?).await?,
    )))
}

fn template_edit(
    input: &Input,
    create: bool,
) -> Result<impl FnOnce(Option<ListTemplate>) -> TemplateFields + use<>> {
    let name = input.text("name", create, 255)?;
    let title = input.text("default_title", create, 255)?;
    let description = input.nullable_text("description", usize::MAX)?;
    let default_description = input.nullable_text("default_description", usize::MAX)?;
    let priority = input.text("default_priority", false, 10)?;
    if let Some(priority) = &priority {
        choice("default_priority", priority, PRIORITIES)?;
    }
    let assignee = input.nullable_text("default_assignee_id", 255)?;
    let is_active = input.optional::<bool>("is_active")?;
    let tags = input.nullable_value::<Vec<String>>("tags")?;
    if let Some(tags) = tags.as_ref().and_then(Option::as_ref) {
        if tags.len() > 100 {
            return Err(invalid("tags", "Provide at most 100 tags."));
        }
        for tag in tags {
            bounded("tags", tag, 255)?;
        }
    }
    let cost = input
        .nullable_value::<serde_json::Number>("estimated_cost")?
        .map(|value| {
            value
                .map(|number| {
                    let text = number.to_string();
                    let valid = number
                        .as_f64()
                        .is_some_and(|cost| (0.0..=9999999999.99).contains(&cost))
                        && !text.contains(['e', 'E'])
                        && text
                            .split_once('.')
                            .is_none_or(|(_, digits)| digits.len() <= 2);
                    if valid && let Ok(decimal) = text.parse::<Decimal>() {
                        return Ok(decimal);
                    }
                    Err(invalid(
                        "estimated_cost",
                        "Enter a nonnegative amount with at most two decimal places.",
                    ))
                })
                .transpose()
        })
        .transpose()?;
    Ok(move |old: Option<ListTemplate>| {
        let mut fields = old.map_or_else(
            || TemplateFields {
                name: String::new(),
                description: None,
                default_title: String::new(),
                default_description: None,
                default_priority: "medium".into(),
                default_assignee_id: None,
                estimated_cost: None,
                tags: None,
                is_active: true,
            },
            |old| TemplateFields {
                name: old.name,
                description: old.description,
                default_title: old.default_title,
                default_description: old.default_description,
                default_priority: old.default_priority,
                default_assignee_id: old.default_assignee_id,
                estimated_cost: old.estimated_cost,
                tags: old.tags,
                is_active: old.is_active,
            },
        );
        fields.name = name.unwrap_or(fields.name);
        fields.description = description.unwrap_or(fields.description);
        fields.default_title = title.unwrap_or(fields.default_title);
        fields.default_description = default_description.unwrap_or(fields.default_description);
        fields.default_priority = priority.unwrap_or(fields.default_priority);
        fields.default_assignee_id = assignee.unwrap_or(fields.default_assignee_id);
        fields.estimated_cost = cost.unwrap_or(fields.estimated_cost);
        fields.tags = tags
            .map(|tags| tags.map(|tags| json!(tags)))
            .unwrap_or(fields.tags);
        fields.is_active = is_active.unwrap_or(fields.is_active);
        fields
    })
}

pub(crate) async fn template_store(
    workspace: AuthorizedWorkspace,
    principal: Principal,
    request: Request,
) -> Result<Body> {
    let input = Input::request(&request)?;
    let fields = template_edit(&input, true)?(None);
    let log = laravel::resolve::<EventLog>().await?;
    let editor = Editor::human(&workspace, principal.id(), &log);
    items::check_references(&editor, fields.default_assignee_id.as_deref(), None, &[]).await?;
    replay::command(
        workspace.scope(),
        principal.id(),
        &request,
        input.payload(),
        || {
            Box::pin(async {
                let row = list_settings::save_template(&editor, None, |_| fields).await?;
                Ok(created(template_resource(row)))
            })
        },
    )
    .await
}

pub(crate) async fn template_patch(
    workspace: AuthorizedWorkspace,
    principal: Principal,
    path: Path,
    request: Request,
) -> Result<Body> {
    let edit = template_edit(&Input::request(&request)?, false)?;
    let log = laravel::resolve::<EventLog>().await?;
    let row = list_settings::save_template(
        &Editor::human(&workspace, principal.id(), &log),
        Some(key(&path, "template")?),
        edit,
    )
    .await?;
    Ok(response(template_resource(row)))
}

pub(crate) async fn template_destroy(
    workspace: AuthorizedWorkspace,
    principal: Principal,
    path: Path,
) -> Result<StatusCode> {
    let log = laravel::resolve::<EventLog>().await?;
    list_settings::delete_template(
        &Editor::human(&workspace, principal.id(), &log),
        key(&path, "template")?,
    )
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

pub(crate) async fn template_item(
    workspace: AuthorizedWorkspace,
    principal: Principal,
    path: Path,
    request: Request,
) -> Result<Body> {
    let input = Input::request(&request)?;
    input.text("parent_id", true, 255)?;
    let edit = edit(&input, false, false)?;
    let log = laravel::resolve::<EventLog>().await?;
    let id = key(&path, "template")?;
    let template = repository::template(workspace.scope(), id).await?;
    let editor = Editor::human(&workspace, principal.id(), &log);
    check_new_item(&editor, &new_item(edit.clone(), false, Some(&template))).await?;
    replay::command(
        workspace.scope(),
        principal.id(),
        &request,
        input.payload(),
        || {
            Box::pin(async {
                let row = list_settings::instantiate(&editor, id, |template| {
                    new_item(edit, false, Some(template))
                })
                .await?;
                Ok(created(item_resource(workspace.scope(), row).await?))
            })
        },
    )
    .await
}

pub(crate) async fn assignees(
    workspace: AuthorizedWorkspace,
    request: Request,
) -> Result<Json<CursorPage<Value>>> {
    let page = parse_page(&query_fields(&request))?;
    let users = workspaces::list_participants(workspace.scope()).await?;
    let page = page_directory(users, page, |user| (user.name.clone(), user.id.clone()))?;
    Ok(json_page(page, |user| {
        json!({
            "id": user.id, "name": user.name, "type": user.kind,
            "avatar_url": user.avatar, "agent_type": user.agent_type, "status": user.status,
        })
    }))
}

pub(crate) async fn channels(
    workspace: AuthorizedWorkspace,
    principal: Principal,
    request: Request,
) -> Result<Json<CursorPage<Value>>> {
    let page = parse_page(&query_fields(&request))?;
    let access = crate::domains::chat::ChatAccess::human(&workspace, principal.id());
    let routine_channels = repository::routine_channels(workspace.scope()).await?;
    let visible = access
        .readable_channels(None, None)
        .await?
        .into_iter()
        .filter(|channel| !routine_channels.contains(&channel.id))
        .collect();
    let page = page_directory(visible, page, |channel| {
        (channel.id.clone(), channel.id.clone())
    })?;
    Ok(json_page(
        page,
        |channel| json!({"id": channel.id, "name": channel.name, "type": channel.r#type}),
    ))
}
