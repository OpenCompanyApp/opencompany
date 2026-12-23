//! Workspace documents routed through sharing, ancestry and version checks in
//! the Docs domain. System documents are excluded from this mount.

use std::collections::BTreeMap;

use async_trait::async_trait;
use serde::Deserialize;
use serde_json::json;
use vfs_shell::{Content, Entry, FileKind, LiteralSearch, ShellError};

use crate::{
    domains::docs::{Create, Documents, Edit, Format, Save, overlay::View, version_token},
    models::docs::{Document, DocumentHeader},
};

use super::{
    Binding,
    mounts::{
        Anchor, Changed, Mount, Reach, ReachWrite, Write, WriteMode, content, domain_error, entry,
        not_found, not_readable, not_writable, slug, suffix,
    },
};

pub(super) struct DocsMount;

#[async_trait]
impl Mount for DocsMount {
    fn description(&self) -> &'static str {
        "Documents and folders by title."
    }

    fn reach(&self) -> Reach {
        Reach {
            label: "Documents",
            scope: "Documents the agent may read. It writes only in the folders it has access to.",
            reads: &["search_documents"],
            writes: vec![
                ReachWrite::edit("create", "create_document"),
                ReachWrite::edit("edit", "update_document"),
                ReachWrite::trash("delete_document"),
            ],
        }
    }

    async fn stat(
        &self,
        actor: &Binding<'_>,
        path: &str,
        relative: &str,
    ) -> Result<Entry, ShellError> {
        if matches!(relative, "" | "by-id") {
            let mut result = entry(path, FileKind::Directory);
            result.alias = relative == "by-id";
            return Ok(result);
        }
        let docs = service(actor, path).await?;
        if relative == ".trash" {
            return Ok(entry(path, FileKind::Directory));
        }
        if relative.starts_with(".trash/") {
            let doc = trash_doc(&docs, path, relative).await?;
            return Ok(trash_entry(path, &doc));
        }
        let doc = resolve(&docs, path, relative).await?;
        let mut result = document_entry(path, &doc.id, &doc.title, doc.is_folder);
        result.version = Some(version_token(&doc));
        result.size = (!doc.is_folder).then_some(doc.content.len());
        result
            .metadata
            .insert("content_format".into(), json!(doc.content_format));
        result
            .metadata
            .insert("updated_at".into(), json!(doc.updated_at));
        Ok(result)
    }

    async fn list(
        &self,
        actor: &Binding<'_>,
        path: &str,
        relative: &str,
        limit: usize,
    ) -> Result<Vec<Entry>, ShellError> {
        let docs = service(actor, path).await?;
        if relative == ".trash" || relative.starts_with(".trash/") {
            let parent = if relative == ".trash" {
                None
            } else {
                let folder = trash_doc(&docs, path, relative).await?;
                if !folder.is_folder {
                    return Err(not_readable(path));
                }
                Some(folder)
            };
            let rows = docs
                .list(parent.as_ref().map(|folder| folder.id.as_str()), true)
                .await
                .map_err(|error| domain_error(path, error))?;
            let active_batches: std::collections::BTreeMap<_, _> = rows
                .iter()
                .map(|row| (&row.id, &row.trash_batch_id))
                .collect();
            let mut selected: Vec<_> = rows
                .iter()
                .filter(|row| {
                    !row.is_system
                        && match &parent {
                            Some(folder) => row.trash_batch_id == folder.trash_batch_id,
                            None => row
                                .parent_id
                                .as_ref()
                                .and_then(|id| active_batches.get(id))
                                .is_none_or(|batch| **batch != row.trash_batch_id),
                        }
                })
                .collect();
            selected.sort_by(|a, b| {
                b.deleted_at
                    .cmp(&a.deleted_at)
                    .then_with(|| a.id.cmp(&b.id))
            });
            return Ok(selected
                .into_iter()
                .take(limit)
                .map(|row| {
                    let mut item = document_entry(
                        &format!("{path}/{}", row.id),
                        &row.id,
                        &row.title,
                        row.is_folder,
                    );
                    item.canonical_path = Some(format!("/docs/.trash/{}", row.id));
                    item.metadata.insert("trashed".into(), json!(true));
                    item.metadata
                        .insert("deleted_at".into(), json!(row.deleted_at));
                    item
                })
                .collect());
        }
        let (parent, flat) = match relative {
            "" => (None, false),
            "by-id" => (None, true),
            _ => {
                let folder = resolve(&docs, path, relative).await?;
                if !folder.is_folder {
                    return Err(not_readable(path));
                }
                (Some(folder.id), false)
            }
        };
        let mut rows = headers(&docs, path, parent.as_deref(), flat).await?;
        rows.sort_by(|a, b| (&a.title, &a.id).cmp(&(&b.title, &b.id)));
        let mut result = Vec::new();
        if relative.is_empty() && limit > 0 {
            let mut by_id = entry("/docs/by-id", FileKind::Directory);
            by_id.alias = true;
            result.push(by_id);
        }
        let tokens = tokens(&rows);
        let mut drafts = actor.drafts.lock().await;
        for (row, token) in rows
            .iter()
            .zip(tokens)
            .take(limit.saturating_sub(result.len()))
        {
            drafts.observe_entry(Some(row));
            let name = if flat { &row.id } else { &token };
            let mut item = document_entry(
                &format!("{path}/{name}"),
                &row.id,
                &row.title,
                row.is_folder,
            );
            item.name = if flat {
                row.id.clone()
            } else {
                row.title.clone()
            };
            item.metadata
                .insert("updated_at".into(), json!(row.updated_at));
            result.push(item);
        }
        Ok(result)
    }

    async fn read(
        &self,
        actor: &Binding<'_>,
        path: &str,
        relative: &str,
        ceiling: usize,
    ) -> Result<Content, ShellError> {
        if matches!(relative, "" | "by-id") {
            return Err(not_readable(path));
        }
        let docs = service(actor, path).await?;
        if relative == ".trash" {
            return Err(not_readable(path));
        }
        if relative.starts_with(".trash/") {
            let doc = trash_doc(&docs, path, relative).await?;
            if doc.is_folder {
                return Err(not_readable(path));
            }
            return content(path, doc.content.into_bytes(), None, ceiling);
        }
        let doc = resolve(&docs, path, relative).await?;
        if doc.is_folder {
            return Err(not_readable(path));
        }
        let version = version_token(&doc);
        content(path, doc.content.into_bytes(), Some(version), ceiling)
    }

    async fn literal_candidates(
        &self,
        actor: &Binding<'_>,
        path: &str,
        relative: &str,
        search: &LiteralSearch,
    ) -> Result<Vec<Entry>, ShellError> {
        if matches!(relative, "by-id" | ".trash")
            || relative.starts_with(".trash/")
            || search.pattern.trim().chars().count() < 3
            || search.pattern.len() > 255
            || search.pattern.contains(['\n', '\r', '\0'])
        {
            return Ok(Vec::new());
        }
        let docs = service(actor, path).await?;
        let folder = if relative.is_empty() {
            None
        } else {
            let folder = resolve(&docs, path, relative).await?;
            if !folder.is_folder {
                return Ok(Vec::new());
            }
            Some(folder.id)
        };
        let view = docs
            .docs
            .vfs_literal_candidates(
                folder.as_deref(),
                &search.pattern,
                search.ignore_case,
                search.max_depth,
                search.max_files,
            )
            .await
            .map_err(|error| domain_error(path, error))?;
        if view.matching.is_empty() {
            return Ok(Vec::new());
        }
        let mut children = BTreeMap::<_, Vec<_>>::new();
        for doc in &view.headers {
            children
                .entry(doc.parent_id.as_deref())
                .or_default()
                .push(doc);
        }
        let named: BTreeMap<_, _> = children
            .values()
            .flat_map(|siblings| siblings.iter().zip(tokens(siblings.iter().copied())))
            .map(|(doc, token)| (doc.id.as_str(), (*doc, token)))
            .collect();
        Ok(view
            .matching
            .iter()
            .filter_map(|id| {
                let (doc, _) = named.get(id.as_str())?;
                let mut tail = Vec::new();
                let mut current = Some(id.as_str());
                while current != folder.as_deref() {
                    let (node, token) = named.get(current?)?;
                    if tail.len() == search.max_depth
                        || (!search.hidden && node.title.starts_with('.'))
                    {
                        return None;
                    }
                    tail.push(token.as_str());
                    current = node.parent_id.as_deref();
                }
                let friendly = tail.into_iter().rev().collect::<Vec<_>>().join("/");
                let mut entry =
                    document_entry(&format!("{path}/{friendly}"), id, &doc.title, false);
                entry.name.clone_from(&doc.title);
                Some(entry)
            })
            .collect())
    }

    async fn write(
        &self,
        actor: &Binding<'_>,
        path: &str,
        relative: &str,
        write: &Write,
    ) -> Result<Changed, ShellError> {
        if matches!(relative, "" | "by-id" | ".trash") {
            return Err(not_writable(path));
        }
        let docs = service(actor, path).await?;
        match Self::apply(actor, &docs, path, relative, write).await {
            Err(error) if error.context["reason"] == "document_folder_grant_required" => {
                Err(with_writable_folders(&docs, path, error).await?)
            }
            result => result,
        }
    }
}

impl DocsMount {
    /// Apply one write to the Docs service, or refuse it with the rule's reason.
    async fn apply(
        actor: &Binding<'_>,
        docs: &View<'_>,
        path: &str,
        relative: &str,
        write: &Write,
    ) -> Result<Changed, ShellError> {
        if relative.starts_with(".trash/") {
            let Write::Move { destination, .. } = write else {
                return Err(not_writable(path));
            };
            actor.require_domain_tool("delete_document", path).await?;
            let old = trash_doc(docs, path, relative).await?;
            let target = destination
                .strip_prefix("/docs/")
                .filter(|target| !target.starts_with(".trash"))
                .ok_or_else(|| not_writable(destination))?;
            let (parent, title) = target_parts(docs, destination, target).await?;
            match resolve(docs, destination, target).await {
                Err(error) if error.code == "not_found" => {}
                Err(error) => return Err(error),
                Ok(_) => {
                    return Err(ShellError::invalid(
                        "The restore destination already exists.",
                    ));
                }
            }
            let restored = docs
                .restore(&old.id)
                .await
                .map_err(|error| domain_error(path, error))?;
            if parent == restored.parent_id && title == restored.title {
                return Ok(changed(destination, restored, "restored"));
            }
            let edit = Edit {
                title: Some(title),
                parent_id: Some(parent),
                ..Edit::default()
            };
            let token = version_token(&restored);
            return saved(
                destination,
                docs.edit(&old.id, edit, &token)
                    .await
                    .map_err(|error| domain_error(path, error))?,
                "restored",
            );
        }
        // Directory creation walks missing ancestors. Each create still uses
        // the domain's granted-folder check and the caller's transaction.
        if matches!(write, Write::Directory) {
            let mut prefix = String::new();
            let mut parts = relative.split('/');
            if relative.starts_with("by-id/") {
                parts.next();
                let id = parts.next().ok_or_else(|| not_found(path))?;
                prefix = format!("by-id/{id}");
            }
            let mut last = None;
            for part in parts {
                if !prefix.is_empty() {
                    prefix.push('/');
                }
                prefix.push_str(part);
                let full = format!("/docs/{prefix}");
                last = Some(match resolve(docs, &full, &prefix).await {
                    Ok(doc) if doc.is_folder => changed(&full, doc, "unchanged"),
                    Ok(_) => return Err(not_writable(&full)),
                    Err(error) if error.code == "not_found" => {
                        create(actor, docs, &full, &prefix, String::new(), true).await?
                    }
                    Err(error) => return Err(error),
                });
            }
            return last.ok_or_else(|| not_writable(path));
        }
        match (write, resolve(docs, path, relative).await) {
            (
                Write::Overwrite {
                    bytes,
                    version: None,
                },
                Err(error),
            ) if error.code == "not_found" => {
                let text = std::str::from_utf8(bytes)
                    .map_err(|_| ShellError::invalid("Documents require UTF-8 text."))?;
                create(actor, docs, path, relative, text.to_owned(), false).await
            }
            (
                Write::Content {
                    text,
                    version,
                    mode,
                },
                Err(error),
            ) if error.code == "not_found" => {
                if version.is_some() || matches!(mode, WriteMode::Overwrite) {
                    return Err(conflict(path));
                }
                create(actor, docs, path, relative, text.clone(), false).await
            }
            (Write::Create | Write::Touch, Err(error)) if error.code == "not_found" => {
                create(actor, docs, path, relative, String::new(), false).await
            }
            (Write::Copy { source }, Err(error)) if error.code == "not_found" => {
                let source_relative = source
                    .strip_prefix("/docs/")
                    .ok_or_else(|| not_writable(source))?;
                let source_doc = resolve(docs, source, source_relative).await?;
                if source_doc.is_folder {
                    return Err(not_readable(source));
                }
                create(actor, docs, path, relative, source_doc.content, false).await
            }
            (
                Write::Overwrite {
                    version: Some(_), ..
                },
                Err(error),
            ) if error.code == "not_found" => Err(conflict(path)),
            (_, Err(error)) => Err(error),
            (Write::Copy { .. } | Write::Create, Ok(_)) => {
                Err(ShellError::invalid("The destination already exists."))
            }
            (Write::Touch, Ok(doc)) if !doc.is_folder => Ok(changed(path, doc, "unchanged")),
            (Write::Remove { recursive }, Ok(doc)) => {
                actor.require_domain_tool("delete_document", path).await?;
                if doc.is_folder
                    && !recursive
                    && !headers(docs, path, Some(&doc.id), false).await?.is_empty()
                {
                    return Err(ShellError::invalid("Directory is not empty."));
                }
                // Refuse a nonrecursive folder delete even when the visible
                // child list is empty. The caller cannot prove it is empty.
                if doc.is_folder && !recursive {
                    return Err(ShellError::invalid(
                        "Use recursive removal for document folders.",
                    ));
                }
                docs.trash(&doc.id)
                    .await
                    .map_err(|error| domain_error(path, error))?;
                Ok(changed(path, doc, "trashed"))
            }
            (
                Write::Move {
                    destination,
                    replace,
                },
                Ok(doc),
            ) => {
                actor.require_domain_tool("update_document", path).await?;
                let target = destination
                    .strip_prefix("/docs/")
                    .ok_or_else(|| not_writable(destination))?;
                match resolve(docs, destination, target).await {
                    Ok(other) if other.id == doc.id => return Ok(changed(path, doc, "unchanged")),
                    Ok(_) if *replace => {
                        return Err(ShellError::unsupported(
                            "Replacing another document with mv is unavailable.",
                        ));
                    }
                    Ok(_) => return Err(ShellError::invalid("The destination already exists.")),
                    Err(error) if error.code == "not_found" => {}
                    Err(error) => return Err(error),
                }
                let (parent, title) = target_parts(docs, destination, target).await?;
                let token = version_token(&doc);
                let edit = Edit {
                    title: Some(title),
                    parent_id: Some(parent),
                    save_version: true,
                    ..Edit::default()
                };
                saved(
                    destination,
                    docs.edit(&doc.id, edit, &token)
                        .await
                        .map_err(|error| domain_error(path, error))?,
                    "moved",
                )
            }
            (_, Ok(doc)) if doc.is_folder => Err(not_writable(path)),
            (Write::Overwrite { bytes, version }, Ok(doc)) => {
                let text = std::str::from_utf8(bytes)
                    .map_err(|_| ShellError::invalid("Documents require UTF-8 text."))?;
                replace(actor, docs, path, doc, text.to_owned(), version.as_deref()).await
            }
            (
                Write::Content {
                    text,
                    version,
                    mode,
                },
                Ok(doc),
            ) => {
                let current = version_token(&doc);
                match mode {
                    WriteMode::Create => {
                        Err(ShellError::invalid("The destination already exists."))
                    }
                    WriteMode::Overwrite => {
                        replace(actor, docs, path, doc, text.clone(), version.as_deref()).await
                    }
                    WriteMode::Append => {
                        let combined = format!("{}{text}", doc.content);
                        replace(
                            actor,
                            docs,
                            path,
                            doc,
                            combined,
                            version.as_deref().or(Some(&current)),
                        )
                        .await
                    }
                }
            }
            (
                Write::Edits {
                    version,
                    edits,
                    preview,
                },
                Ok(doc),
            ) => edit_text(actor, docs, path, doc, version.as_deref(), edits, *preview).await,
            (Write::Patch { source, version }, Ok(doc)) => {
                let new = apply_patch(path, &doc.content, source)?;
                let token = version.clone().unwrap_or_else(|| version_token(&doc));
                replace(actor, docs, path, doc, new, Some(&token)).await
            }
            (Write::Truncate, Ok(doc)) => {
                let token = version_token(&doc);
                replace(actor, docs, path, doc, String::new(), Some(&token)).await
            }
            _ => Err(not_writable(path)),
        }
    }
}

/// Tell a refused writer which folders are open to it, so it can continue
/// without a person. Only folders this caller can already see are named.
async fn with_writable_folders(
    docs: &View<'_>,
    path: &str,
    mut error: ShellError,
) -> Result<ShellError, ShellError> {
    let writable = docs
        .docs
        .writable_folders()
        .await
        .map_err(|error| domain_error(path, error))?;
    let visible = headers(docs, path, None, true).await?;
    let folders: Vec<_> = writable
        .iter()
        .filter_map(|id| friendly_path(&visible, id))
        .take(5)
        .collect();
    error.message.push_str(&if folders.is_empty() {
        " No folder is open to you. A workspace admin can grant one.".to_owned()
    } else {
        format!(" You can write in {}.", folders.join(", "))
    });
    error.context["writable_folders"] = json!(folders);
    Ok(error)
}

/// The path of a document by title, or none when an ancestor is not visible.
fn friendly_path(visible: &[DocumentHeader], id: &str) -> Option<String> {
    let doc = visible.iter().find(|doc| doc.id == id)?;
    let siblings: Vec<_> = visible
        .iter()
        .filter(|other| other.parent_id == doc.parent_id)
        .collect();
    let position = siblings.iter().position(|other| other.id == id)?;
    let name = tokens(siblings).swap_remove(position);
    Some(match &doc.parent_id {
        Some(parent) => format!("{}/{name}", friendly_path(visible, parent)?),
        None => format!("/docs/{name}"),
    })
}

async fn service<'a>(actor: &'a Binding<'_>, path: &str) -> Result<View<'a>, ShellError> {
    let docs = Documents::for_agent(actor.scope(), actor.agent, actor.represented())
        .await
        .map_err(|error| domain_error(path, error))?;
    Ok(View {
        docs: docs.for_run(actor.context.run.id, actor.causality()),
        drafts: &actor.drafts,
    })
}

async fn headers(
    docs: &View<'_>,
    path: &str,
    parent: Option<&str>,
    flat: bool,
) -> Result<Vec<DocumentHeader>, ShellError> {
    Ok(docs
        .list(parent, false)
        .await
        .map_err(|error| domain_error(path, error))?
        .into_iter()
        .filter(|doc| !doc.is_system && (flat || doc.parent_id.as_deref() == parent))
        .collect())
}

/// Traverse only visible siblings; ambiguous names reveal only readable alternatives.
async fn resolve(docs: &View<'_>, path: &str, relative: &str) -> Result<Document, ShellError> {
    let mut parts = relative.split('/');
    let mut id = None;
    if relative.starts_with("by-id/") {
        parts.next();
        let direct = parts.next().ok_or_else(|| not_found(path))?;
        let row = docs
            .read(direct)
            .await
            .map_err(|error| domain_error(path, error))?;
        if row.is_system {
            return Err(not_found(path));
        }
        id = Some(row.id);
    }
    for part in parts {
        let rows = headers(docs, path, id.as_deref(), false).await?;
        let named = tokens(&rows);
        let exact: Vec<_> = rows
            .iter()
            .zip(&named)
            .filter(|(row, token)| {
                row.title == part
                    || *token == part
                    || (!row.is_folder
                        && part
                            .strip_suffix(".md")
                            .is_some_and(|plain| plain == row.title || plain == *token))
            })
            .collect();
        let matching: Vec<_> = if exact.is_empty() {
            rows.iter()
                .zip(&named)
                .filter(|(row, _)| slug(&row.title) == part)
                .collect()
        } else {
            exact
        };
        let [(row, _)] = matching.as_slice() else {
            if matching.is_empty() {
                return Err(not_found(path));
            }
            let candidates: Vec<_> = matching
                .iter()
                .map(|(row, _)| format!("/docs/by-id/{}", row.id))
                .collect();
            return Err(ShellError::new(
                "ambiguous_match",
                "Document name is ambiguous.",
                json!({"path": path, "candidates": candidates}),
            ));
        };
        id = Some(row.id.clone());
    }
    let id = id.ok_or_else(|| not_found(path))?;
    let doc = docs
        .read(&id)
        .await
        .map_err(|error| domain_error(path, error))?;
    if doc.is_system {
        Err(not_found(path))
    } else {
        Ok(doc)
    }
}

fn tokens<'a>(rows: impl IntoIterator<Item = &'a DocumentHeader>) -> Vec<String> {
    let rows: Vec<_> = rows.into_iter().collect();
    let slugs: Vec<_> = rows.iter().map(|doc| slug(&doc.title)).collect();
    let mut counts = std::collections::BTreeMap::new();
    for slug in &slugs {
        *counts.entry(slug.as_str()).or_insert(0_u32) += 1;
    }
    rows.iter()
        .zip(&slugs)
        .map(|(row, slug)| {
            if counts[slug.as_str()] > 1 {
                suffix(slug, &row.id)
            } else {
                slug.clone()
            }
        })
        .collect()
}

fn document_entry(path: &str, id: &str, title: &str, folder: bool) -> Entry {
    let mut item = entry(
        path,
        if folder {
            FileKind::Directory
        } else {
            FileKind::File
        },
    );
    item.canonical_path = Some(format!("/docs/by-id/{id}"));
    item.metadata.insert("title".into(), json!(title));
    item.metadata
        .insert("backend_type".into(), json!("document"));
    item.metadata.insert("backend_id".into(), json!(id));
    item
}

/// Resolve the writable parent by its readable path before delegating the
/// actual create or move policy to the Docs service.
async fn target_parts(
    docs: &View<'_>,
    path: &str,
    relative: &str,
) -> Result<(Option<String>, String), ShellError> {
    let (parent, name) = relative.rsplit_once('/').unwrap_or(("", relative));
    if matches!(parent, "by-id") || matches!(name, "by-id" | ".trash") {
        return Err(not_writable(path));
    }
    let folder = if parent.is_empty() {
        None
    } else {
        let parent = resolve(docs, path, parent).await?;
        if !parent.is_folder {
            return Err(not_writable(path));
        }
        Some(parent.id)
    };
    let title = name.strip_suffix(".md").unwrap_or(name);
    if title.is_empty() {
        return Err(ShellError::invalid("Document title is required."));
    }
    Ok((folder, title.into()))
}

async fn create(
    actor: &Binding<'_>,
    docs: &View<'_>,
    path: &str,
    relative: &str,
    text: String,
    is_folder: bool,
) -> Result<Changed, ShellError> {
    actor.require_domain_tool("create_document", path).await?;
    let (parent_id, title) = target_parts(docs, path, relative).await?;
    let doc = docs
        .create(Create {
            title,
            content: Some(text),
            content_format: Format::Markdown,
            parent_id,
            is_folder,
            color: None,
            icon: None,
            viewer_ids: vec![],
            editor_ids: vec![],
        })
        .await
        .map_err(|error| domain_error(path, error))?;
    Ok(changed(path, doc, "created"))
}

async fn replace(
    actor: &Binding<'_>,
    docs: &View<'_>,
    path: &str,
    doc: Document,
    text: String,
    version: Option<&str>,
) -> Result<Changed, ShellError> {
    actor.require_domain_tool("update_document", path).await?;
    let version = version.ok_or_else(|| {
        ShellError::invalid("Read the file and pass its version before overwriting.")
    })?;
    let edit = Edit {
        content: Some(Some(text)),
        save_version: true,
        change_description: Some("VFS content edit".into()),
        ..Edit::default()
    };
    saved(
        path,
        docs.edit(&doc.id, edit, version)
            .await
            .map_err(|error| domain_error(path, error))?,
        "updated",
    )
}

fn saved(path: &str, result: Save, status: &'static str) -> Result<Changed, ShellError> {
    match result {
        Save::Saved(doc) => Ok(changed(path, doc, status)),
        Save::Conflict { .. } => Err(conflict(path)),
    }
}

fn conflict(path: &str) -> ShellError {
    ShellError::new(
        "conflict",
        "Document changed. Read the current version and retry.",
        json!({"path": path}),
    )
}

fn changed(path: &str, doc: Document, status: &'static str) -> Changed {
    let mut entry = document_entry(path, &doc.id, &doc.title, doc.is_folder);
    entry.version = (status != "trashed").then(|| version_token(&doc));
    Changed {
        entry,
        status,
        detail: json!({}),
    }
}

pub(super) fn apply_patch(path: &str, text: &str, source: &str) -> Result<String, ShellError> {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Patch {
        search: String,
        replace: String,
        #[serde(default)]
        replace_all: bool,
    }
    let patch: Patch = serde_json::from_str(source)
        .map_err(|_| ShellError::invalid("Expected a text patch with search and replace."))?;
    if patch.search.is_empty() {
        return Err(ShellError::invalid(
            "The patch search text cannot be empty.",
        ));
    }
    let mut matches = text.match_indices(&patch.search);
    if matches.next().is_none() {
        return Err(ShellError::new(
            "no_match",
            "Patch text was not found.",
            json!({"path": path}),
        ));
    }
    if !patch.replace_all && matches.next().is_some() {
        return Err(ShellError::new(
            "ambiguous_match",
            "Patch search matched more than once.",
            json!({"path": path}),
        ));
    }
    Ok(text.replace(&patch.search, &patch.replace))
}

/// Apply exact anchors as one version-guarded document edit.
async fn edit_text(
    actor: &Binding<'_>,
    docs: &View<'_>,
    path: &str,
    doc: Document,
    base: Option<&str>,
    edits: &[Anchor],
    preview: bool,
) -> Result<Changed, ShellError> {
    let version = version_token(&doc);
    let (text, mut summary) = plan_anchors(path, &doc.content, &version, base, edits)?;
    let mut result = if preview {
        actor.require_domain_tool("update_document", path).await?;
        let diff =
            vfs_shell::LineDiff::new(doc.content.as_bytes(), text.as_bytes(), Default::default())?;
        summary["diff"] = json!(String::from_utf8_lossy(&diff.unified(path, path, 3)));
        changed(path, doc, "dry_run")
    } else if text == doc.content {
        changed(path, doc, "unchanged")
    } else {
        replace(actor, docs, path, doc, text, Some(&version)).await?
    };
    result.detail = summary;
    Ok(result)
}

/// Resolve ordered exact anchors against the currently authorized bytes.
pub(super) fn plan_anchors(
    path: &str,
    text: &str,
    version: &str,
    base: Option<&str>,
    edits: &[Anchor],
) -> Result<(String, serde_json::Value), ShellError> {
    if edits.is_empty() || edits.len() > 100 {
        return Err(ShellError::invalid("Supply between 1 and 100 edits."));
    }
    let stale = base.is_some_and(|base| base != version);
    let mut text = text.to_owned();
    let mut replacements = 0;
    for edit in edits {
        if edit.old_text.is_empty() {
            return Err(ShellError::invalid("An edit needs nonempty old_text."));
        }
        let count = text.matches(&edit.old_text).count();
        if count == 0 || count > 1 && (!edit.replace_all || stale) {
            return Err(ShellError::new(
                if stale {
                    "conflict"
                } else if count == 0 {
                    "no_match"
                } else {
                    "ambiguous_match"
                },
                "The old text did not match uniquely.",
                json!({"path": path}),
            ));
        }
        let inherited = text
            .len()
            .saturating_sub(count.saturating_mul(edit.old_text.len()));
        if inherited.saturating_add(count.saturating_mul(edit.new_text.len())) > 20 * 1024 * 1024 {
            return Err(ShellError::invalid(
                "The edited document exceeds the VFS content limit.",
            ));
        }
        text = text.replace(&edit.old_text, &edit.new_text);
        replacements += count;
    }
    let mut summary = json!({"edits_applied": edits.len(), "replacements": replacements});
    if stale {
        summary["stale_base"] = json!(true);
    }
    Ok((text, summary))
}

/// Canonical trash IDs remain behind the document read policy. Nested paths
/// must follow the actual trash batch rather than jumping to another root.
async fn trash_doc(docs: &View<'_>, path: &str, relative: &str) -> Result<Document, ShellError> {
    let tail = relative
        .strip_prefix(".trash/")
        .ok_or_else(|| not_found(path))?;
    let mut parent: Option<Document> = None;
    for id in tail.split('/') {
        let doc = docs
            .read_trashed(id)
            .await
            .map_err(|error| domain_error(path, error))?;
        if doc.is_system
            || parent.as_ref().is_some_and(|parent| {
                doc.parent_id.as_deref() != Some(&parent.id)
                    || doc.trash_batch_id != parent.trash_batch_id
            })
        {
            return Err(not_found(path));
        }
        parent = Some(doc);
    }
    parent.ok_or_else(|| not_found(path))
}

fn trash_entry(path: &str, doc: &Document) -> Entry {
    let mut item = document_entry(path, &doc.id, &doc.title, doc.is_folder);
    item.canonical_path = Some(format!("/docs/.trash/{}", doc.id));
    item.metadata.insert("trashed".into(), json!(true));
    item.metadata
        .insert("deleted_at".into(), json!(doc.deleted_at));
    item
}
