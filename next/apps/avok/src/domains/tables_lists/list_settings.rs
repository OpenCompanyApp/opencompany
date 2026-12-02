//! Shared list workflow settings and comment operations.

use laravel::Result;
use opencompany_authz::policy::ActionClass;

use super::{Editor, invalid, items, now};
use crate::models::lists::{
    ListItem, ListItemComment, ListStatus, ListTemplate,
    repository::{self, StatusFields, TemplateFields},
};

pub(crate) async fn create_status(editor: &Editor<'_>, fields: StatusFields) -> Result<ListStatus> {
    let scope = editor.scope();
    scope
        .serialize(async || {
            editor.authorize(scope.id().to_string(), ActionClass::Structural)?;
            let statuses = repository::statuses(scope).await?;
            let normalized = deunicode::deunicode(&fields.name).to_ascii_lowercase();
            let base = normalized
                .split(|c: char| !c.is_ascii_alphanumeric())
                .filter(|chunk| !chunk.is_empty())
                .collect::<Vec<_>>()
                .join("_");
            let base = if base.is_empty() {
                "status"
            } else {
                &base[..base.len().min(40)]
            };
            let slug = (0..=statuses.len())
                .map(|n| {
                    if n == 0 {
                        base.to_owned()
                    } else {
                        format!("{base}_{n}")
                    }
                })
                .find(|slug| !statuses.iter().any(|status| status.slug == *slug))
                .ok_or_else(|| laravel::Error::msg("List status slug allocation failed."))?;
            let position = statuses
                .last()
                .map_or(-1, |row| row.position)
                .checked_add(1)
                .ok_or_else(|| invalid("position", "The status position limit was reached."))?;
            let status = repository::insert_status(scope, fields, &slug, position, now()).await?;
            editor
                .emit(
                    "list.status.created",
                    format!("list-statuses/{}", status.id),
                    "internal",
                )
                .await?;
            Ok(status)
        })
        .await
}

/// Keep a single default and at least one open state after an update.
pub(crate) async fn update_status(
    editor: &Editor<'_>,
    id: &str,
    edit: impl FnOnce(&ListStatus) -> StatusFields,
) -> Result<ListStatus> {
    let scope = editor.scope();
    scope
        .serialize(async || {
            let status = repository::status(scope, id).await?;
            editor.authorize(id.to_owned(), ActionClass::Structural)?;
            let statuses = repository::statuses(scope).await?;
            let fields = edit(&status);
            let at = now();
            if fields.is_done
                && !status.is_done
                && !statuses.iter().any(|row| row.id != id && !row.is_done)
            {
                return Err(invalid("is_done", "Keep at least one open status."));
            }
            if fields.is_default {
                for other in statuses.iter().filter(|row| row.id != id && row.is_default) {
                    repository::unset_default(scope, &other.id, at).await?;
                }
            }
            if fields.is_done != status.is_done {
                repository::change_status_references(
                    scope,
                    &status.slug,
                    &status.slug,
                    fields.is_done,
                    at,
                )
                .await?;
            }
            let status = repository::update_status(scope, id, fields, at).await?;
            editor
                .emit(
                    "list.status.updated",
                    format!("list-statuses/{id}"),
                    "internal",
                )
                .await?;
            Ok(status)
        })
        .await
}

pub(crate) async fn order_statuses(
    editor: &Editor<'_>,
    positions: Vec<(String, i32)>,
) -> Result<()> {
    let scope = editor.scope();
    scope
        .serialize(async || {
            editor.authorize(scope.id().to_string(), ActionClass::Structural)?;
            for (id, position) in positions {
                repository::set_status_position(scope, &id, position, now()).await?;
            }
            editor
                .emit(
                    "list.statuses.reordered",
                    "list-statuses".into(),
                    "internal",
                )
                .await
        })
        .await
}

/// Move all references, including those in trash, before removing a status.
pub(crate) async fn delete_status(
    editor: &Editor<'_>,
    id: &str,
    replacement: Option<&str>,
) -> Result<()> {
    let scope = editor.scope();
    scope
        .serialize(async || {
            let status = repository::status(scope, id).await?;
            editor.authorize(id.to_owned(), ActionClass::Structural)?;
            let statuses = repository::statuses(scope).await?;
            if status.is_default {
                return Err(invalid("status", "Cannot delete the default status."));
            }
            if !status.is_done && !statuses.iter().any(|row| row.id != id && !row.is_done) {
                return Err(invalid("status", "Keep at least one open status."));
            }
            let replacement = replacement.unwrap_or_else(|| items::default_status(&statuses));
            if replacement == status.slug {
                return Err(invalid("replacement_status", "Choose a different status."));
            }
            let done = items::is_done(&statuses, replacement)?;
            repository::change_status_references(scope, &status.slug, replacement, done, now())
                .await?;
            repository::remove_status(scope, id).await?;
            editor
                .emit(
                    "list.status.deleted",
                    format!("list-statuses/{id}"),
                    "internal",
                )
                .await
        })
        .await
}

/// Add a comment or a reply to a top-level comment on the same live item.
pub(crate) async fn add_comment(
    editor: &Editor<'_>,
    item: &str,
    content: String,
    reply: Option<String>,
) -> Result<ListItemComment> {
    let scope = editor.scope();
    scope
        .serialize(async || {
            repository::item(scope, item, Some(false)).await?;
            editor.authorize(item.to_owned(), ActionClass::ReversibleEdit)?;
            if let Some(parent) = &reply
                && repository::comment(scope, item, parent)
                    .await?
                    .parent_id
                    .is_some()
            {
                return Err(laravel::abort(404));
            }
            let comment =
                repository::insert_comment(scope, item, editor.actor, content, reply, now())
                    .await?;
            editor
                .emit(
                    "list.comment.created",
                    format!("list-items/{item}/comments/{}", comment.id),
                    "internal",
                )
                .await?;
            Ok(comment)
        })
        .await
}

pub(crate) async fn delete_comment(editor: &Editor<'_>, item: &str, comment: &str) -> Result<()> {
    let scope = editor.scope();
    scope
        .serialize(async || {
            repository::item(scope, item, Some(false)).await?;
            editor.authorize(item.to_owned(), ActionClass::Purge)?;
            repository::remove_comment(scope, item, comment).await?;
            editor
                .emit(
                    "list.comment.deleted",
                    format!("list-items/{item}/comments/{comment}"),
                    "internal",
                )
                .await
        })
        .await
}

/// Save template defaults scoped to this workspace's assignee directory.
pub(crate) async fn save_template(
    editor: &Editor<'_>,
    id: Option<&str>,
    edit: impl FnOnce(Option<ListTemplate>) -> TemplateFields,
) -> Result<ListTemplate> {
    let scope = editor.scope();
    scope
        .serialize(async || {
            let old = match id {
                Some(id) => Some(repository::template(scope, id).await?),
                None => None,
            };
            editor.authorize(
                id.map(str::to_owned)
                    .unwrap_or_else(|| scope.id().to_string()),
                ActionClass::Structural,
            )?;
            let fields = edit(old);
            items::check_references(editor, fields.default_assignee_id.as_deref(), None, &[])
                .await?;
            let template =
                repository::save_template(scope, id, editor.actor, fields, now()).await?;
            editor
                .emit(
                    if id.is_some() {
                        "list.template.updated"
                    } else {
                        "list.template.created"
                    },
                    format!("list-templates/{}", template.id),
                    "internal",
                )
                .await?;
            Ok(template)
        })
        .await
}

pub(crate) async fn delete_template(editor: &Editor<'_>, id: &str) -> Result<()> {
    let scope = editor.scope();
    scope
        .serialize(async || {
            editor.authorize(id.to_owned(), ActionClass::Structural)?;
            repository::remove_template(scope, id).await?;
            editor
                .emit(
                    "list.template.deleted",
                    format!("list-templates/{id}"),
                    "internal",
                )
                .await
        })
        .await
}

/// Increment template usage only if the item is successfully committed.
pub(crate) async fn instantiate(
    editor: &Editor<'_>,
    id: &str,
    input: impl FnOnce(&ListTemplate) -> items::NewItem,
) -> Result<ListItem> {
    let scope = editor.scope();
    scope
        .serialize(async || {
            let template = repository::template(scope, id).await?;
            let item =
                items::create_locked(editor, input(&template), template.estimated_cost.clone())
                    .await?;
            repository::count_template_use(scope, &template, now()).await?;
            Ok(item)
        })
        .await
}
