//! Workspace-scoped memory repository. PostgreSQL-specific operations live
//! in the reviewed SQL boundary and use the same tenant scope as typed reads.

use laravel::str::Uuid;
use serde_json::Value;

use super::{docs::Document, workspace_admin::settings::Setting, workspace_scope::WorkspaceScope};
use crate::domains::docs::new_token;

#[path = "../workspace_scope/memory_index.rs"]
pub(crate) mod index;

/// Current state of one document, including inactive rows for deindexing.
pub(crate) async fn source(scope: &WorkspaceScope, id: &str) -> laravel::Result<Option<Document>> {
    scope.find::<Document>(id.to_owned()).await
}

/// Return only identities of live, non-empty documents for an audited reindex.
pub(crate) async fn indexable(scope: &WorkspaceScope) -> laravel::Result<Vec<String>> {
    scope
        .query::<super::docs::DocumentHeader>()
        .filter(Document::is_folder.eq(false))
        .filter(Document::deleted_at.is_null())
        .filter(Document::content.ne(""))
        .get()
        .await
        .map(|rows| rows.into_iter().map(|row| row.id).collect())
}

/// Read one workspace's explicitly selected memory settings.
pub(crate) async fn settings(scope: &WorkspaceScope) -> laravel::Result<Value> {
    let rows = scope
        .query::<Setting>()
        .filter(Setting::key.is_in([
            "memory_embedding_model",
            "memory_embedding_dimensions",
            "memory_embeddings_enabled",
            "memory_reranking_model",
            "memory_reranking_enabled",
            "memory_scope",
        ]))
        .get()
        .await?;
    Ok(Value::Object(
        rows.into_iter().map(|row| (row.key, row.value)).collect(),
    ))
}

/// Compare job generation across resets, including PHP installations with
/// no generation assigned yet.
pub(crate) type Epoch = Option<Uuid>;

/// Live agent-owned files at recognized locations in the provisioned system
/// tree. Ordinary documents outside these slots never become memories.
pub(crate) async fn files(
    scope: &WorkspaceScope,
    agent: &super::agents::Agent,
    include: impl Fn(&[String]) -> bool,
) -> laravel::Result<Vec<(Vec<String>, Document)>> {
    use super::{agents::identity, docs::DocumentHeader};
    let Some(root) = identity::root(scope, agent)
        .await?
        .filter(|row| row.author_id == agent.id)
    else {
        return Ok(Vec::new());
    };
    let rows = scope
        .query::<DocumentHeader>()
        .filter(DocumentHeader::author_id.eq(&agent.id))
        .filter(DocumentHeader::deleted_at.is_null())
        .get()
        .await?;
    let folders = rows
        .iter()
        .filter(|row| row.is_folder && row.is_system)
        .map(|row| (row.id.as_str(), row))
        .collect::<std::collections::BTreeMap<_, _>>();
    let mut files = Vec::new();
    for file in rows.iter().filter(|row| !row.is_folder) {
        let mut path = vec![file.title.clone()];
        let mut parent = file.parent_id.as_deref();
        for _ in 0..4 {
            if parent == Some(root.id.as_str()) {
                path.reverse();
                if is_memory_path(&path)
                    && include(&path)
                    && let Some(document) = source(scope, &file.id).await?
                {
                    files.push((path, document));
                }
                break;
            }
            let Some(folder) = parent.and_then(|id| folders.get(id)) else {
                break;
            };
            path.push(folder.title.clone());
            parent = folder.parent_id.as_deref();
        }
    }
    files.sort_unstable_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.id.cmp(&b.1.id)));
    Ok(files)
}

/// Recognize current core, daily logs, topic and peer paths and the two
/// pre-layout legacy locations. This is also the boundary of memory reset.
fn is_memory_path(path: &[String]) -> bool {
    match path {
        [parent, file] => {
            (matches!(parent.as_str(), "identity" | "memory") && file == "MEMORY.md")
                || (parent == "memory"
                    && file
                        .strip_suffix(".md")
                        .is_some_and(|date| date.parse::<laravel::time::civil::Date>().is_ok()))
        }
        [parent, folder, file] => {
            parent == "memory"
                && matches!(folder.as_str(), "logs" | "topics")
                && file.ends_with(".md")
        }
        [parent, peers, kind, file] => {
            parent == "memory"
                && peers == "peers"
                && matches!(kind.as_str(), "users" | "agents")
                && file.ends_with(".md")
        }
        _ => false,
    }
}

/// Update one locked, scoped memory file through the normal source version
/// fields, so stale chunks immediately stop matching after a reset or edit.
pub(crate) async fn replace_content(
    scope: &WorkspaceScope,
    id: &str,
    content: &str,
) -> laravel::Result<()> {
    use super::workspace_scope::ScopedChanges;
    WorkspaceScope::update::<Document>(
        scope,
        id.to_owned(),
        ScopedChanges::default()
            .set(Document::content, content)?
            .set(Document::content_token, new_token())?
            .set(Document::updated_at, laravel::time::Timestamp::now())?,
    )
    .await?;
    Ok(())
}
