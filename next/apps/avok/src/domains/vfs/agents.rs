//! Agent files and the /me alias. Both routes use the same domain relationship
//! check and preserve canonical paths under the target agent's stable ID.

use async_trait::async_trait;
use vfs_shell::{Content, Entry, FileKind, ShellError};

use crate::{
    domains::{
        agents::virtual_files::identity_files, docs::version_token, workspace_view::WorkspaceView,
    },
    models::{docs::Document, workspaces::Participant},
};

use super::{
    Binding,
    mounts::{Mount, content, domain_error, entry, not_found, not_readable, slug, suffix},
};

/// Workspace agents root and the current agent's home use one adapter.
pub(super) struct AgentsMount {
    pub home: bool,
}

impl AgentsMount {
    async fn target<'a>(
        &self,
        actor: &Binding<'_>,
        path: &str,
        relative: &'a str,
    ) -> Result<(String, &'a str), ShellError> {
        if self.home {
            return Ok((actor.agent.to_owned(), relative));
        }
        let (token, tail) = relative.split_once('/').unwrap_or((relative, ""));
        if token == "by-id" {
            let (id, rest) = tail.split_once('/').unwrap_or((tail, ""));
            return Ok((id.into(), rest));
        }
        let matches: Vec<_> = agents(actor, path)
            .await?
            .into_iter()
            .filter(|agent| {
                let name = slug(&agent.name);
                name == token || suffix(&name, &agent.id) == token
            })
            .collect();
        match matches.as_slice() {
            [agent] => Ok((agent.id.clone(), tail)),
            [] => Err(not_found(path)),
            _ => Err(ShellError::new(
                "ambiguous_match",
                "Agent name is ambiguous.",
                serde_json::json!({"path": path}),
            )),
        }
    }

    fn is_root(&self, relative: &str) -> bool {
        !self.home && matches!(relative, "" | "by-id")
    }
}

#[async_trait]
impl Mount for AgentsMount {
    fn description(&self) -> &'static str {
        if self.home {
            "Your identity and memory."
        } else {
            "Agent identity and memory (relationship gated)."
        }
    }

    async fn stat(
        &self,
        actor: &Binding<'_>,
        path: &str,
        relative: &str,
    ) -> Result<Entry, ShellError> {
        if self.is_root(relative) {
            let mut item = entry(path, FileKind::Directory);
            item.alias = relative == "by-id";
            return Ok(item);
        }
        let (id, tail) = self.target(actor, path, relative).await?;
        let files = files(actor, path, &id).await?;
        if matches!(tail, "" | "memory" | "identity" | "notes") {
            return Ok(agent_entry(path, &id, tail, FileKind::Directory));
        }
        let doc = locate(&files, tail).ok_or_else(|| not_found(path))?;
        Ok(document_entry(path, &id, doc))
    }

    async fn list(
        &self,
        actor: &Binding<'_>,
        path: &str,
        relative: &str,
        limit: usize,
    ) -> Result<Vec<Entry>, ShellError> {
        if self.is_root(relative) {
            let agents = agents(actor, path).await?;
            let mut counts = std::collections::BTreeMap::new();
            for agent in &agents {
                *counts.entry(slug(&agent.name)).or_insert(0_u32) += 1;
            }
            let mut by_id = entry("/agents/by-id", FileKind::Directory);
            by_id.alias = true;
            return Ok((relative.is_empty())
                .then_some(by_id)
                .into_iter()
                .chain(agents.iter().map(|agent| {
                    let label = slug(&agent.name);
                    let name = if relative == "by-id" {
                        agent.id.clone()
                    } else if counts[&label] > 1 {
                        suffix(&label, &agent.id)
                    } else {
                        label
                    };
                    agent_entry(
                        &format!("{path}/{name}"),
                        &agent.id,
                        "",
                        FileKind::Directory,
                    )
                }))
                .take(limit)
                .collect());
        }
        let (id, tail) = self.target(actor, path, relative).await?;
        let files = files(actor, path, &id).await?;
        match tail {
            "" => Ok(["identity", "memory", "notes"]
                .into_iter()
                .take(limit)
                .map(|name| agent_entry(&format!("{path}/{name}"), &id, name, FileKind::Directory))
                .collect()),
            "notes" => Ok(Vec::new()),
            "identity" | "memory" => Ok(files
                .iter()
                .filter(|doc| folder(doc) == tail)
                .take(limit)
                .map(|doc| document_entry(&format!("{path}/{}", doc.title), &id, doc))
                .collect()),
            _ if locate(&files, tail).is_some() => Err(not_readable(path)),
            _ => Err(not_found(path)),
        }
    }

    async fn read(
        &self,
        actor: &Binding<'_>,
        path: &str,
        relative: &str,
        ceiling: usize,
    ) -> Result<Content, ShellError> {
        if self.is_root(relative) {
            return Err(not_readable(path));
        }
        let (id, tail) = self.target(actor, path, relative).await?;
        let files = files(actor, path, &id).await?;
        if matches!(tail, "" | "identity" | "memory" | "notes") {
            return Err(not_readable(path));
        }
        let doc = locate(&files, tail).ok_or_else(|| not_found(path))?;
        content(
            path,
            doc.content.as_bytes().to_vec(),
            Some(version_token(doc)),
            ceiling,
        )
    }
}

async fn agents(actor: &Binding<'_>, path: &str) -> Result<Vec<Participant>, ShellError> {
    let view = WorkspaceView::for_agent(actor.scope(), actor.agent, actor.represented())
        .await
        .map_err(|error| domain_error(path, error))?;
    Ok(view
        .members()
        .await
        .map_err(|error| domain_error(path, error))?
        .into_iter()
        .filter(|entry| entry.kind == "agent")
        .collect())
}

async fn files(actor: &Binding<'_>, path: &str, id: &str) -> Result<Vec<Document>, ShellError> {
    identity_files(actor.scope(), actor.agent, actor.represented(), id)
        .await
        .map_err(|error| domain_error(path, error))
}

fn locate<'a>(files: &'a [Document], tail: &str) -> Option<&'a Document> {
    let (parent, name) = tail.split_once('/')?;
    files
        .iter()
        .find(|doc| folder(doc) == parent && doc.title == name)
}

fn folder(doc: &Document) -> &'static str {
    if doc.title == "MEMORY.md" {
        "memory"
    } else {
        "identity"
    }
}

fn document_entry(path: &str, id: &str, doc: &Document) -> Entry {
    let mut item = agent_entry(
        path,
        id,
        &format!("{}/{}", folder(doc), doc.title),
        FileKind::File,
    );
    item.version = Some(version_token(doc));
    item.size = Some(doc.content.len());
    item
}

fn agent_entry(path: &str, id: &str, tail: &str, kind: FileKind) -> Entry {
    let mut item = entry(path, kind);
    let canonical = format!("/agents/by-id/{id}");
    item.canonical_path = Some(if tail.is_empty() {
        canonical
    } else {
        format!("{canonical}/{tail}")
    });
    item
}
