//! List projects, filters and record markdown. Workspace visibility is resolved
//! before untrusted path tokens are passed to the Lists service.

use async_trait::async_trait;
use serde_json::json;
use vfs_shell::{Content, Entry, FileKind, ShellError};

use crate::{
    domains::{tables_lists::views, workspace_view::WorkspaceView},
    models::lists::ListItem,
};

use super::{
    Binding,
    mounts::{Mount, content, domain_error, entry, not_found, not_readable, slug, suffix},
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
