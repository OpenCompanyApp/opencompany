//! List projects, filters and record markdown. Workspace visibility is resolved
//! before untrusted path tokens are passed to the Lists service.

use async_trait::async_trait;
use serde_json::json;
use vfs_shell::{Content, Entry, FileKind, ShellError};

use crate::{
    domains::{
        tables_lists::{items, views},
        workspace_view::WorkspaceView,
    },
    models::lists::ListItem,
};

use super::{
    Binding,
    mounts::{
        Changed, Mount, Write, WriteMode, content, domain_error, entry, not_found, not_readable,
        not_writable, slug, suffix,
    },
    tables::{count, workspace},
};

/// Read-only views of list records and their trash.
pub(super) struct ListsMount;

const ROOT: &[&str] = &["projects", "by-id", "by-status", "by-assignee"];
const DISCOVERY_LIMIT: u32 = 10_001;

#[async_trait]
impl Mount for ListsMount {
    fn description(&self) -> &'static str {
        "List items as markdown with front matter."
    }

    async fn stat(
        &self,
        actor: &Binding<'_>,
        path: &str,
        relative: &str,
    ) -> Result<Entry, ShellError> {
        let view = workspace(actor, path).await?;
        if relative.is_empty()
            || ROOT.contains(&relative)
            || relative == ".trash"
            || group_route(relative).is_some()
        {
            let mut item = entry(path, FileKind::Directory);
            item.alias = matches!(relative, "by-status" | "by-assignee" | "by-id");
            return Ok(item);
        }
        let item = resolve(&view, path, relative).await?;
        Ok(list_entry(path, &item))
    }

    async fn list(
        &self,
        actor: &Binding<'_>,
        path: &str,
        relative: &str,
        limit: usize,
    ) -> Result<Vec<Entry>, ShellError> {
        let view = workspace(actor, path).await?;
        let limit_value = count(limit);
        if relative.is_empty() {
            return Ok(ROOT
                .iter()
                .take(limit)
                .map(|name| {
                    let mut folder = entry(&format!("{path}/{name}"), FileKind::Directory);
                    folder.alias = *name != "projects";
                    folder
                })
                .collect());
        }
        if relative == "by-status" {
            let rows = views::items(&view, None, None, false, DISCOVERY_LIMIT)
                .await
                .map_err(|error| domain_error(path, error))?;
            return Ok(rows
                .into_iter()
                .map(|row| row.status)
                .collect::<std::collections::BTreeSet<_>>()
                .into_iter()
                .take(limit)
                .map(|status| entry(&format!("{path}/{status}"), FileKind::Directory))
                .collect());
        }
        if relative == "by-assignee" {
            return Ok(view
                .members()
                .await
                .map_err(|error| domain_error(path, error))?
                .into_iter()
                .take(limit)
                .map(|person| {
                    entry(
                        &format!("{path}/{}", slug(&person.name)),
                        FileKind::Directory,
                    )
                })
                .collect());
        }
        let (rows, aliases) = match relative {
            "projects" => (projects(&view, path).await?, false),
            "by-id" | ".trash" => (
                views::items(&view, None, None, relative == ".trash", limit_value)
                    .await
                    .map_err(|error| domain_error(path, error))?,
                true,
            ),
            _ if group_route(relative).is_some() => {
                let Some((group, token)) = group_route(relative) else {
                    return Err(not_found(path));
                };
                let assignee = if group == "by-assignee" {
                    view.members()
                        .await
                        .map_err(|error| domain_error(path, error))?
                        .into_iter()
                        .find(|person| slug(&person.name) == token)
                        .map(|person| person.id)
                } else {
                    None
                };
                let rows = views::items(&view, None, None, false, DISCOVERY_LIMIT)
                    .await
                    .map_err(|error| domain_error(path, error))?
                    .into_iter()
                    .filter(|item| {
                        if group == "by-status" {
                            item.status == token
                        } else {
                            assignee.is_some() && item.assignee_id == assignee
                        }
                    })
                    .take(limit)
                    .collect();
                (rows, true)
            }
            _ => {
                let folder = resolve(&view, path, relative).await?;
                if !folder.is_folder || folder.deleted_at.is_some() {
                    return Err(not_readable(path));
                }
                (children(&view, path, &folder.id).await?, false)
            }
        };
        let mut counts = std::collections::BTreeMap::new();
        for row in &rows {
            *counts.entry(slug(&row.title)).or_insert(0_u32) += 1;
        }
        Ok(rows
            .iter()
            .take(limit)
            .map(|row| {
                let label = slug(&row.title);
                let name = if aliases {
                    row.id.clone()
                } else if counts[&label] > 1 {
                    suffix(&label, &row.id)
                } else {
                    label
                };
                let extension = if row.is_folder { "" } else { ".md" };
                let display = if aliases && relative != ".trash" && relative != "by-id" {
                    format!("/lists/by-id/{name}{extension}")
                } else {
                    format!("{path}/{name}{extension}")
                };
                list_entry(&display, row)
            })
            .collect())
    }

    async fn read(
        &self,
        actor: &Binding<'_>,
        path: &str,
        relative: &str,
        ceiling: usize,
    ) -> Result<Content, ShellError> {
        if ROOT.contains(&relative)
            || relative.is_empty()
            || relative == ".trash"
            || group_route(relative).is_some()
        {
            return Err(not_readable(path));
        }
        let view = workspace(actor, path).await?;
        let item = resolve(&view, path, relative).await?;
        if item.is_folder {
            return Err(not_readable(path));
        }
        let text = views::item_markdown(&view, &item)
            .await
            .map_err(|error| domain_error(path, error))?;
        content(
            path,
            text.into_bytes(),
            Some(views::list_version(&item)),
            ceiling,
        )
    }
    async fn write(
        &self,
        actor: &Binding<'_>,
        path: &str,
        relative: &str,
        write: &Write,
    ) -> Result<Changed, ShellError> {
        let view = workspace(actor, path).await?;
        let facts = actor.editor_facts(path).await?;
        let editor = actor.editor(&facts);
        if let Some(project) = relative.strip_suffix("/new.md") {
            let text = match write {
                Write::Content {
                    text,
                    mode: WriteMode::Create,
                    version: None,
                } => text.as_str(),
                Write::Overwrite {
                    bytes,
                    version: None,
                } => std::str::from_utf8(bytes)
                    .map_err(|_| ShellError::invalid("List items require UTF-8 markdown."))?,
                _ => return Err(not_writable(path)),
            };
            actor.require_domain_tool("create_list_item", path).await?;
            let parent = resolve(&view, path, project).await?;
            if !parent.is_folder {
                return Err(not_writable(path));
            }
            let (front, body) = front_matter(text)?;
            let fields: ListFields = yaml_serde::from_str(front)
                .map_err(|_| ShellError::invalid("Invalid list item front matter."))?;
            let assignee = resolve_assignee(&view, path, fields.assignee)
                .await?
                .flatten();
            let input = items::NewItem {
                title: fields
                    .title
                    .ok_or_else(|| ShellError::invalid("A new item needs a title."))?,
                description: Some(body.into()),
                status: fields.status,
                priority: fields.priority,
                assignee_id: assignee,
                due_date: fields.due_date.flatten(),
                parent_id: Some(parent.id),
                channel_id: None,
                collaborator_ids: Vec::new(),
                is_folder: false,
            };
            let item = items::create_item(&editor, input)
                .await
                .map_err(|error| domain_error(path, error))?;
            return Ok(changed(path, item, "created"));
        }
        let item = resolve(&view, path, relative).await?;
        if item.is_folder {
            return Err(not_writable(path));
        }
        if item.creator_id.as_deref() != Some(actor.agent)
            && item.assignee_id.as_deref() != Some(actor.agent)
        {
            return Err(ShellError::new(
                "permission_denied",
                "The list item must be owned by or assigned to this agent.",
                json!({"path": path}),
            ));
        }
        let live = item.deleted_at.is_none();
        let (fields, description, version) = match write {
            Write::Patch { source, version } if live => {
                let fields: ListFields = serde_json::from_str(source)
                    .map_err(|_| ShellError::invalid("Expected a writable list item field map."))?;
                let description = fields.description.clone();
                (fields, description, version.clone())
            }
            Write::Content {
                text,
                version,
                mode: WriteMode::Overwrite,
            } if live => {
                let (front, body) = front_matter(text)?;
                let (fields, body_version) = edit_front_matter(front, &item)?;
                (fields, Some(body.into()), version.clone().or(body_version))
            }
            Write::Remove { .. } if live => {
                actor.require_domain_tool("delete_list_item", path).await?;
                items::trash_item(&editor, &item.id)
                    .await
                    .map_err(|error| domain_error(path, error))?;
                let trashed = views::item(&view, &item.id, true)
                    .await
                    .map_err(|error| domain_error(path, error))?;
                return Ok(changed(path, trashed, "trashed"));
            }
            Write::Move { destination, .. } if !live => {
                actor.require_domain_tool("delete_list_item", path).await?;
                let target = destination
                    .strip_prefix("/lists/")
                    .ok_or_else(|| not_writable(destination))?;
                let parent = resolve(&view, destination, target).await?;
                if !parent.is_folder || item.parent_id.as_deref() != Some(&parent.id) {
                    return Err(not_writable(destination));
                }
                let revived = items::restore_item(&editor, &item.id)
                    .await
                    .map_err(|error| domain_error(path, error))?;
                return Ok(changed(destination, revived, "restored"));
            }
            _ => return Err(not_writable(path)),
        };
        actor.require_domain_tool("update_list_item", path).await?;
        let current = views::list_version(&item);
        if matches!(write, Write::Content { .. }) && version.is_none() {
            return Err(ShellError::invalid(
                "Read the list item and pass its version.",
            ));
        }
        if version.as_deref().is_some_and(|version| version != current) {
            return Err(ShellError::new(
                "conflict",
                "The list item changed.",
                json!({"path": path}),
            ));
        }
        let edit = items::ItemEdit {
            title: fields.title,
            description: description.map(Some),
            priority: fields.priority,
            status: fields.status,
            assignee_id: resolve_assignee(&view, path, fields.assignee).await?,
            due_date: fields.due_date,
            ..Default::default()
        };
        let updated = items::update_item(&editor, &item.id, edit)
            .await
            .map_err(|error| domain_error(path, error))?;
        Ok(changed(path, updated, "updated"))
    }
}

fn group_route(relative: &str) -> Option<(&str, &str)> {
    let (group, token) = relative.split_once('/')?;
    (matches!(group, "by-status" | "by-assignee") && !token.contains('/')).then_some((group, token))
}

async fn projects(view: &WorkspaceView, path: &str) -> Result<Vec<ListItem>, ShellError> {
    Ok(views::items(view, None, Some(true), false, DISCOVERY_LIMIT)
        .await
        .map_err(|error| domain_error(path, error))?
        .into_iter()
        .filter(|folder| folder.parent_id.is_none())
        .collect())
}

async fn children(
    view: &WorkspaceView,
    path: &str,
    parent: &str,
) -> Result<Vec<ListItem>, ShellError> {
    views::items(view, Some(parent), None, false, DISCOVERY_LIMIT)
        .await
        .map_err(|error| domain_error(path, error))
}

async fn resolve(view: &WorkspaceView, path: &str, relative: &str) -> Result<ListItem, ShellError> {
    let (group, tail) = relative.split_once('/').ok_or_else(|| not_found(path))?;
    let mut parts = tail.split('/');
    let first = parts.next().ok_or_else(|| not_found(path))?;
    let id = first.strip_suffix(".md").unwrap_or(first);
    let mut item = match group {
        "by-id" | ".trash" => views::item(view, id, group == ".trash")
            .await
            .map_err(|error| domain_error(path, error))?,
        "projects" => named(projects(view, path).await?, first, path)?,
        _ => return Err(not_found(path)),
    };
    for part in parts {
        if !item.is_folder || item.deleted_at.is_some() {
            return Err(not_found(path));
        }
        item = named(children(view, path, &item.id).await?, part, path)?;
    }
    Ok(item)
}

fn named(rows: Vec<ListItem>, name: &str, path: &str) -> Result<ListItem, ShellError> {
    let token = name.strip_suffix(".md").unwrap_or(name);
    let mut matches: Vec<_> = rows
        .into_iter()
        .filter(|item| {
            let label = slug(&item.title);
            item.title == name || label == token || suffix(&label, &item.id) == token
        })
        .collect();
    if matches.len() == 1 {
        return matches.pop().ok_or_else(|| not_found(path));
    }
    if matches.is_empty() {
        return Err(not_found(path));
    }
    Err(ShellError::new(
        "ambiguous_match",
        "List item name is ambiguous.",
        json!({"path": path}),
    ))
}

fn list_entry(path: &str, row: &ListItem) -> Entry {
    let mut item = entry(
        path,
        if row.is_folder {
            FileKind::Directory
        } else {
            FileKind::File
        },
    );
    item.version = Some(views::list_version(row));
    item.canonical_path = Some(if row.deleted_at.is_some() {
        format!("/lists/.trash/{}.md", row.id)
    } else {
        format!("/lists/by-id/{}", row.id)
    });
    item.metadata
        .insert("backend_type".into(), json!("list_item"));
    item.metadata.insert("backend_id".into(), json!(row.id));
    item
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct ListFields {
    title: Option<String>,
    status: Option<String>,
    priority: Option<String>,
    description: Option<String>,
    #[serde(default, deserialize_with = "present")]
    assignee: Option<Option<String>>,
    #[serde(default, deserialize_with = "present")]
    due_date: Option<Option<laravel::time::civil::Date>>,
}

fn present<'de, D: serde::Deserializer<'de>, T: serde::Deserialize<'de>>(
    d: D,
) -> Result<Option<T>, D::Error> {
    T::deserialize(d).map(Some)
}

/// Read the producer's delimited markdown/front matter pair without treating
/// the body as part of the structured request.
fn front_matter(markdown: &str) -> Result<(&str, &str), ShellError> {
    let source = markdown
        .strip_prefix("---\n")
        .ok_or_else(|| ShellError::invalid("List item markdown needs YAML front matter."))?;
    let (front, body) = source
        .split_once("\n---\n")
        .ok_or_else(|| ShellError::invalid("List item front matter is unterminated."))?;
    if front.len() > 64 * 1024 {
        return Err(ShellError::invalid("List item front matter is too large."));
    }
    Ok((front, body.strip_prefix('\n').unwrap_or(body)))
}

async fn resolve_assignee(
    view: &WorkspaceView,
    path: &str,
    raw: Option<Option<String>>,
) -> Result<Option<Option<String>>, ShellError> {
    let Some(value) = raw else {
        return Ok(None);
    };
    let Some(name) = value.filter(|value| !value.is_empty()) else {
        return Ok(Some(None));
    };
    let members = view
        .members()
        .await
        .map_err(|error| domain_error(path, error))?;
    let matches: Vec<_> = members
        .iter()
        .filter(|person| person.id == name || person.name == name)
        .collect();
    match matches.as_slice() {
        [person] => Ok(Some(Some(person.id.clone()))),
        [] => Err(ShellError::invalid("Unknown assignee.")),
        _ => Err(ShellError::invalid(
            "Assignee name is ambiguous. Use an ID.",
        )),
    }
}

fn changed(path: &str, row: ListItem, status: &'static str) -> Changed {
    Changed {
        entry: list_entry(path, &row),
        status,
        detail: json!({"id": row.id}),
    }
}

/// Round-trip the generated front matter while treating identity and project
/// fields as read-only. Either the request or the embedded token can pin the base.
fn edit_front_matter(
    front: &str,
    item: &ListItem,
) -> Result<(ListFields, Option<String>), ShellError> {
    let bad = || ShellError::invalid("Invalid list item front matter.");
    let mut fields: yaml_serde::Mapping = yaml_serde::from_str(front).map_err(|_| bad())?;
    for (field, expected) in [
        ("id", Some(item.id.as_str())),
        ("project_id", item.parent_id.as_deref()),
    ] {
        if let Some(value) = fields.remove(field)
            && value.as_str() != expected
        {
            return Err(ShellError::invalid(format!("{field} is read-only.")));
        }
    }
    fields.remove("project");
    let by_id = fields.remove("assignee_id");
    if let Some(value) = by_id
        && !fields.contains_key("assignee")
    {
        fields.insert(yaml_serde::Value::String("assignee".into()), value);
    }
    let version = fields
        .remove("version")
        .and_then(|value| value.as_str().map(str::to_owned));
    let payload = yaml_serde::from_value(yaml_serde::Value::Mapping(fields)).map_err(|_| bad())?;
    Ok((payload, version))
}
