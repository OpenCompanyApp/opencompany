//! Workspace metadata mount. The directory uses the existing membership
//! projection and never retrieves personal email or credential fields.

use async_trait::async_trait;
use serde_json::{Value, json};
use vfs_shell::{Content, Entry, FileKind, PageLimits, ShellError};

use crate::domains::workspace_view::WorkspaceView;

use super::{
    Binding,
    mounts::{
        Mount, MountRegistry, Reach, ReadChunk, content, domain_error, entry, not_found,
        not_readable,
    },
};

/// Read-only workspace-scoped settings and directory snapshot.
pub(super) struct WorkspaceMount(pub MountRegistry);

const FILES: &[&str] = &["members.json", "changes.ndjson", "settings.json"];

#[async_trait]
impl Mount for WorkspaceMount {
    fn description(&self) -> &'static str {
        "Workspace members and settings (read-only)."
    }

    fn reach(&self) -> Reach {
        Reach {
            label: "Workspace",
            scope: "Members, settings and recent changes.",
            reads: &[],
            writes: Vec::new(),
        }
    }

    async fn stat(
        &self,
        actor: &Binding<'_>,
        path: &str,
        relative: &str,
    ) -> Result<Entry, ShellError> {
        view(actor, path).await?;
        let kind = if relative.is_empty() {
            FileKind::Directory
        } else if FILES.contains(&relative) {
            FileKind::File
        } else {
            return Err(not_found(path));
        };
        let mut item = entry(path, kind);
        if matches!(relative, "members.json" | "changes.ndjson") {
            item.metadata.insert("paged_collection".into(), json!(true));
        }
        Ok(item)
    }

    async fn list(
        &self,
        actor: &Binding<'_>,
        path: &str,
        relative: &str,
        limit: usize,
    ) -> Result<Vec<Entry>, ShellError> {
        view(actor, path).await?;
        if !relative.is_empty() {
            return Err(not_readable(path));
        }
        Ok(FILES
            .iter()
            .take(limit)
            .map(|name| entry(&format!("{path}/{name}"), FileKind::File))
            .collect())
    }

    async fn read(
        &self,
        actor: &Binding<'_>,
        path: &str,
        relative: &str,
        ceiling: usize,
    ) -> Result<Content, ShellError> {
        let view = view(actor, path).await?;
        let value = match relative {
            "" => return Err(not_readable(path)),
            "settings.json" => json!({"workspace_id": view.scope().id()}),
            "changes.ndjson" => {
                let page = super::changes::page(
                    actor,
                    &self.0,
                    path,
                    PageLimits {
                        entries: 2000,
                        bytes: ceiling,
                        scanned: 2000,
                        content: ceiling,
                    },
                    None,
                )
                .await?;
                if page.next.is_some() {
                    return Err(ShellError::invalid(
                        "Read the change feed using its continuation.",
                    ));
                }
                return content(path, page.bytes, None, ceiling);
            }
            "members.json" => {
                let (agents, members): (Vec<_>, Vec<_>) = view
                    .members()
                    .await
                    .map_err(|error| domain_error(path, error))?
                    .into_iter()
                    .partition(|person| person.kind == "agent");
                json!({"agents": agents, "members": members, "email_redaction": "Member email addresses are redacted."})
            }
            _ => return Err(not_found(path)),
        };
        let bytes = serde_json::to_vec_pretty(&value)
            .map_err(|_| ShellError::invalid("Workspace metadata is unavailable."))?;
        content(path, bytes, None, ceiling)
    }
    /// Each page is a self-contained JSON document. The position is the pair
    /// defining stable directory order, and the host binds it to this actor.
    async fn page(
        &self,
        actor: &Binding<'_>,
        path: &str,
        relative: &str,
        limits: PageLimits,
        state: Option<Value>,
    ) -> Result<Option<ReadChunk>, ShellError> {
        if relative == "changes.ndjson" {
            return super::changes::page(actor, &self.0, path, limits, state)
                .await
                .map(Some);
        }
        if relative != "members.json" {
            return Ok(None);
        }
        let view = view(actor, path).await?;
        let mut members = view
            .members()
            .await
            .map_err(|error| domain_error(path, error))?;
        let after = state
            .map(serde_json::from_value::<MemberPosition>)
            .transpose()
            .map_err(|_| ShellError::invalid("Invalid members cursor."))?;
        members.sort_by(|a, b| (&a.name, &a.id).cmp(&(&b.name, &b.id)));
        let selected = members.iter().filter(|member| {
            after
                .as_ref()
                .is_none_or(|after| (&member.name, &member.id) > (&after.name, &after.id))
        });
        let mut people = Vec::<String>::new();
        let mut agents = Vec::<String>::new();
        const PREFIX: &str = "{\"members\":[";
        const MIDDLE: &str = "],\"agents\":[";
        const SUFFIX: &str = "],\"email_redaction\":\"Member email addresses are redacted.\"}";
        let mut size = PREFIX.len() + MIDDLE.len() + SUFFIX.len();
        let max_entries = limits.entries.min(limits.scanned);
        let mut next = None;
        let mut edge = None;
        for member in selected {
            let count = people.len() + agents.len();
            let bucket = if member.kind == "agent" {
                &mut agents
            } else {
                &mut people
            };
            let body = serde_json::to_string(member)
                .map_err(|_| ShellError::invalid("Member metadata is unavailable."))?;
            let next_size = size.saturating_add(body.len() + usize::from(!bucket.is_empty()));
            if count == max_entries || next_size > limits.bytes {
                if count == 0 {
                    return Err(ShellError::invalid(
                        "A member record exceeds the byte budget. Raise maxBytes to continue.",
                    ));
                }
                next = edge;
                break;
            }
            size = next_size;
            bucket.push(body);
            edge = Some(json!({"name": member.name, "id": member.id}));
        }
        if size > limits.bytes {
            return Err(ShellError::invalid(
                "The member envelope exceeds the byte budget.",
            ));
        }
        let bytes = format!(
            "{PREFIX}{}{MIDDLE}{}{SUFFIX}",
            people.join(","),
            agents.join(",")
        )
        .into_bytes();
        Ok(Some(ReadChunk {
            poll: None,
            bytes,
            next,
            returned: people.len() + agents.len(),
        }))
    }
}

async fn view(actor: &Binding<'_>, path: &str) -> Result<WorkspaceView, ShellError> {
    WorkspaceView::for_agent(actor.scope(), actor.agent, actor.represented())
        .await
        .map_err(|error| domain_error(path, error))
}

#[derive(serde::Deserialize)]
struct MemberPosition {
    name: String,
    id: String,
}
