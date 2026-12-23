//! Shared system-document layout for agent settings and runtime prompts.

use laravel::{str::Uuid, time::Timestamp};

use super::{
    super::{
        docs::{DocumentHeader, purge},
        workspace_scope::{ScopedChanges, WorkspaceScope},
    },
    Agent,
};
use crate::domains::docs::new_token;

pub(crate) use super::super::docs::Document as IdentityDoc;

/// Resolve the three fixed filenames. Prefer the current memory folder, with
/// fallback for installations where MEMORY.md lived alongside identity.
pub(crate) async fn files(
    scope: &WorkspaceScope,
    agent: &Agent,
) -> laravel::Result<Vec<IdentityDoc>> {
    let Some(root) = root(scope, agent).await? else {
        return Ok(Vec::new());
    };
    files_in_root(scope, &root.id).await
}

async fn files_in_root(scope: &WorkspaceScope, root: &str) -> laravel::Result<Vec<IdentityDoc>> {
    let identity = find_item(scope, Some(root), "identity", true).await?;
    let memory = find_item(scope, Some(root), "memory", true).await?;
    let mut files = Vec::new();
    if let Some(folder) = &identity {
        for title in ["IDENTITY.md", "INSTRUCTIONS.md"] {
            if let Some(doc) = find_item(scope, Some(&folder.id), title, false).await? {
                files.push(doc);
            }
        }
    }
    let mut memory_doc = None;
    if let Some(folder) = memory {
        memory_doc = find_item(scope, Some(&folder.id), "MEMORY.md", false).await?;
    }
    if memory_doc.is_none()
        && let Some(folder) = identity
    {
        memory_doc = find_item(scope, Some(&folder.id), "MEMORY.md", false).await?;
    }
    files.extend(memory_doc);
    Ok(files)
}

/// Follow only a live system folder. When the legacy profile omitted the
/// pointer, resolve by slug and the agent's original authorship.
pub(crate) async fn root(
    scope: &WorkspaceScope,
    agent: &Agent,
) -> laravel::Result<Option<IdentityDoc>> {
    if let Some(id) = &agent.docs_folder_id {
        return scope
            .query::<IdentityDoc>()
            .filter(IdentityDoc::id.eq(id.as_str()))
            .filter(IdentityDoc::is_folder.eq(true))
            .filter(IdentityDoc::is_system.eq(true))
            .filter(IdentityDoc::deleted_at.is_null())
            .first()
            .await;
    }
    let Some(parent) = find_item(scope, None, "agents", true).await? else {
        return Ok(None);
    };
    scope
        .query::<IdentityDoc>()
        .filter(IdentityDoc::parent_id.eq(parent.id))
        .filter(IdentityDoc::title.eq(folder_name(agent)))
        .filter(IdentityDoc::author_id.eq(agent.id.as_str()))
        .filter(IdentityDoc::is_folder.eq(true))
        .filter(IdentityDoc::is_system.eq(true))
        .filter(IdentityDoc::deleted_at.is_null())
        .order_by(IdentityDoc::id.asc())
        .first()
        .await
}

async fn find_item(
    scope: &WorkspaceScope,
    parent: Option<&str>,
    title: &str,
    folder: bool,
) -> laravel::Result<Option<IdentityDoc>> {
    let parent = parent.map_or_else(
        || IdentityDoc::parent_id.is_null(),
        |id| IdentityDoc::parent_id.eq(id),
    );
    scope
        .query::<IdentityDoc>()
        .filter(parent)
        .filter(IdentityDoc::title.eq(title))
        .filter(IdentityDoc::is_folder.eq(folder))
        .filter(IdentityDoc::is_system.eq(true))
        .filter(IdentityDoc::deleted_at.is_null())
        .order_by(IdentityDoc::id.asc())
        .first()
        .await
}

fn folder_name(agent: &Agent) -> String {
    let ascii = deunicode::deunicode(&agent.name).to_ascii_lowercase();
    let slug = ascii
        .split(|character: char| !character.is_ascii_alphanumeric())
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join("-");
    if slug.is_empty() {
        return agent.id.clone();
    }
    slug.chars().take(255).collect()
}

async fn insert_item(
    scope: &WorkspaceScope,
    author: &str,
    parent: Option<&str>,
    title: &str,
    folder: bool,
    content: &str,
) -> laravel::Result<IdentityDoc> {
    let now = Timestamp::now();
    WorkspaceScope::create::<IdentityDoc>(
        scope,
        Uuid::new_v4().to_string(),
        (),
        ScopedChanges::default()
            .set(IdentityDoc::title, title)?
            .set(IdentityDoc::content, content)?
            .set(IdentityDoc::content_token, new_token())?
            .set(IdentityDoc::author_id, author)?
            .set(IdentityDoc::parent_id, parent.map(str::to_owned))?
            .set(IdentityDoc::is_folder, folder)?
            .set(IdentityDoc::is_system, true)?
            .set(IdentityDoc::created_at, now)?
            .set(IdentityDoc::updated_at, now)?,
    )
    .await?
    .ok_or_else(|| laravel::Error::msg("Agent document insert returned no row."))
}

async fn folder(
    scope: &WorkspaceScope,
    author: &str,
    parent: Option<&str>,
    title: &str,
) -> laravel::Result<IdentityDoc> {
    match find_item(scope, parent, title, true).await? {
        Some(doc) => Ok(doc),
        None => insert_item(scope, author, parent, title, true, "").await,
    }
}

/// Provision the complete shared prompt and memory layout while the workspace
/// provisioning lock is held. Duplicate display names get independent trees.
pub(crate) async fn provision(
    scope: &WorkspaceScope,
    agent: &Agent,
    owner: &str,
    content: [&str; 3],
) -> laravel::Result<String> {
    let base = folder(scope, owner, None, "agents").await?;
    let root = insert_item(
        scope,
        &agent.id,
        Some(&base.id),
        &folder_name(agent),
        true,
        "",
    )
    .await?;
    let identity = folder(scope, &agent.id, Some(&root.id), "identity").await?;
    let memory = folder(scope, &agent.id, Some(&root.id), "memory").await?;
    for (title, parent, text) in [
        ("IDENTITY.md", &identity.id, content[0]),
        ("INSTRUCTIONS.md", &identity.id, content[1]),
        ("MEMORY.md", &memory.id, content[2]),
    ] {
        insert_item(scope, &agent.id, Some(parent), title, false, text).await?;
    }
    for name in ["topics", "logs", "peers"] {
        let sub = folder(scope, &agent.id, Some(&memory.id), name).await?;
        if name == "peers" {
            for kind in ["users", "agents"] {
                folder(scope, &agent.id, Some(&sub.id), kind).await?;
            }
        }
    }
    Ok(root.id)
}

/// Replace a fixed file, lazily provisioning its slot in an existing legacy tree.
pub(crate) async fn replace_file(
    scope: &WorkspaceScope,
    agent: &Agent,
    title: &str,
    content: &str,
) -> laravel::Result<Option<IdentityDoc>> {
    let Some(root) = root(scope, agent)
        .await?
        .filter(|root| root.author_id == agent.id)
    else {
        return Ok(None);
    };
    if let Some(doc) = files_in_root(scope, &root.id)
        .await?
        .into_iter()
        .find(|doc| doc.title == title)
    {
        let id = doc.id;
        WorkspaceScope::update(
            scope,
            id.clone(),
            ScopedChanges::default()
                .set(IdentityDoc::content, content)?
                .set(IdentityDoc::content_token, new_token())?
                .set(IdentityDoc::updated_at, Timestamp::now())?,
        )
        .await?;
        return scope.find::<IdentityDoc>(id).await;
    }
    let slot = if title == "MEMORY.md" {
        "memory"
    } else {
        "identity"
    };
    let parent = folder(scope, &agent.id, Some(&root.id), slot).await?;
    insert_item(scope, &agent.id, Some(&parent.id), title, false, content)
        .await
        .map(Some)
}

/// Remove only the agent-owned root and preserve the shared folder, which
/// older installations attributed to the first agent.
pub(crate) async fn remove_tree(
    scope: &WorkspaceScope,
    agent: &Agent,
    actor: &str,
) -> laravel::Result<()> {
    if let Some(root) = root(scope, agent).await?
        && root.author_id == agent.id
        && root.parent_id.is_some()
    {
        purge(scope, &root.id).await?;
    }
    if let Some(base) = find_item(scope, None, "agents", true).await?
        && base.author_id == agent.id
    {
        WorkspaceScope::update(
            scope,
            base.id,
            ScopedChanges::default().set(IdentityDoc::author_id, actor)?,
        )
        .await?;
    }
    Ok(())
}

/// Resolve one document-folder grant target in the owning workspace.
pub(crate) async fn folder_exists(scope: &WorkspaceScope, id: &str) -> laravel::Result<bool> {
    scope
        .query::<DocumentHeader>()
        .filter(DocumentHeader::id.eq(id))
        .filter(DocumentHeader::is_folder.eq(true))
        .filter(DocumentHeader::deleted_at.is_null())
        .exists()
        .await
}

/// Resolve a live system child by exact name inside a checked agent subtree.
pub(crate) async fn area_child(
    scope: &WorkspaceScope,
    parent: &str,
    title: &str,
) -> laravel::Result<Option<IdentityDoc>> {
    scope
        .query::<IdentityDoc>()
        .filter(IdentityDoc::parent_id.eq(parent))
        .filter(IdentityDoc::title.eq(title))
        .filter(IdentityDoc::is_system.eq(true))
        .filter(IdentityDoc::deleted_at.is_null())
        .order_by(IdentityDoc::id.asc())
        .first()
        .await
}

/// Return only live system children of the domain-authorized parent.
pub(crate) async fn area_children(
    scope: &WorkspaceScope,
    parent: &str,
    limit: usize,
) -> laravel::Result<Vec<IdentityDoc>> {
    scope
        .query::<IdentityDoc>()
        .filter(IdentityDoc::parent_id.eq(parent))
        .filter(IdentityDoc::is_system.eq(true))
        .filter(IdentityDoc::deleted_at.is_null())
        .order_by(IdentityDoc::title.asc())
        .order_by(IdentityDoc::id.asc())
        .limit(limit as u64)
        .get()
        .await
}

/// Insert within the locked system subtree that the Agents domain resolved.
pub(crate) async fn create_area_child(
    scope: &WorkspaceScope,
    agent: &Agent,
    parent: &str,
    title: &str,
    directory: bool,
    content: &str,
) -> laravel::Result<IdentityDoc> {
    insert_item(scope, &agent.id, Some(parent), title, directory, content).await
}

/// Update a resolved system document with a new API/VFS version.
pub(crate) async fn update_area_content(
    scope: &WorkspaceScope,
    doc: &IdentityDoc,
    text: &str,
    token: &str,
) -> laravel::Result<IdentityDoc> {
    WorkspaceScope::update(
        scope,
        doc.id.clone(),
        ScopedChanges::default()
            .set(IdentityDoc::content, text)?
            .set(IdentityDoc::content_token, token)?
            .set(IdentityDoc::updated_at, Timestamp::now())?,
    )
    .await?;
    scope
        .find::<IdentityDoc>(doc.id.clone())
        .await?
        .ok_or_else(|| laravel::abort(404))
}

/// Clear the note's trash state and move it under its approved live parent.
pub(crate) async fn restore_area_child(
    scope: &WorkspaceScope,
    id: &str,
    parent: &str,
    title: &str,
    token: &str,
) -> laravel::Result<IdentityDoc> {
    WorkspaceScope::update(
        scope,
        id.to_owned(),
        ScopedChanges::default()
            .set(IdentityDoc::deleted_at, None::<Timestamp>)?
            .set(IdentityDoc::deleted_by, None::<String>)?
            .set(IdentityDoc::trash_batch_id, None::<String>)?
            .set(IdentityDoc::parent_id, parent)?
            .set(IdentityDoc::title, title)?
            .set(IdentityDoc::content_token, token)?
            .set(IdentityDoc::updated_at, Timestamp::now())?,
    )
    .await?;
    scope
        .find::<IdentityDoc>(id.to_owned())
        .await?
        .ok_or_else(|| laravel::abort(404))
}

/// Resolve a node for ancestry checks. The domain still proves it descends
/// from the authorized agent root and matches the requested area.
pub(crate) async fn area_node(
    scope: &WorkspaceScope,
    id: &str,
) -> laravel::Result<Option<IdentityDoc>> {
    scope
        .query::<IdentityDoc>()
        .filter(IdentityDoc::id.eq(id))
        .filter(IdentityDoc::is_system.eq(true))
        .first()
        .await
}

/// Return only possible trash entries for the authorized agent. The domain
/// verifies the working-area ancestry before disclosing each record.
pub(crate) async fn area_trash_candidates(
    scope: &WorkspaceScope,
    agent: &Agent,
    limit: usize,
) -> laravel::Result<Vec<IdentityDoc>> {
    scope
        .query::<IdentityDoc>()
        .filter(IdentityDoc::author_id.eq(&agent.id))
        .filter(IdentityDoc::is_system.eq(true))
        .filter(IdentityDoc::deleted_at.is_not_null())
        .order_by(IdentityDoc::deleted_at.desc())
        .order_by(IdentityDoc::id.asc())
        .limit(limit as u64)
        .get()
        .await
}

/// Resolve or provision one bounded, app-selected memory subfolder path, then
/// write an agent-owned file in the caller's workspace transaction.
pub(crate) async fn write_memory(
    scope: &WorkspaceScope,
    agent: &Agent,
    folders: &[&str],
    title: &str,
    content: &str,
    append: bool,
) -> laravel::Result<IdentityDoc> {
    let mut parent = root(scope, agent)
        .await?
        .filter(|root| root.author_id == agent.id)
        .ok_or_else(|| laravel::Error::msg("Agent memory root is unavailable."))?;
    for name in folders {
        parent = folder(scope, &agent.id, Some(&parent.id), name).await?;
        if parent.author_id != agent.id {
            return Err(laravel::Error::msg("Agent memory folder is unavailable."));
        }
    }
    let existing = scope
        .query::<IdentityDoc>()
        .filter(IdentityDoc::parent_id.eq(&parent.id))
        .filter(IdentityDoc::title.eq(title))
        .filter(IdentityDoc::deleted_at.is_null())
        .filter(IdentityDoc::is_folder.eq(false))
        .order_by(IdentityDoc::id.asc())
        .first()
        .await?;
    let Some(existing) = existing else {
        return insert_item(scope, &agent.id, Some(&parent.id), title, false, content).await;
    };
    if existing.author_id != agent.id {
        return Err(laravel::Error::msg("Agent memory file is unavailable."));
    }
    let content = if append && !existing.content.is_empty() {
        if existing
            .content
            .split("\n\n---\n\n")
            .any(|entry| entry == content)
        {
            return Ok(existing);
        }
        format!("{}\n\n---\n\n{content}", existing.content)
    } else {
        content.to_owned()
    };
    super::super::memory::replace_content(scope, &existing.id, &content).await?;
    super::super::memory::source(scope, &existing.id)
        .await?
        .ok_or_else(|| laravel::Error::msg("Agent memory file is unavailable."))
}
