//! Workspace metadata mount. The directory uses the existing membership
//! projection and never retrieves personal email or credential fields.

use async_trait::async_trait;
use serde_json::json;
use vfs_shell::{Content, Entry, FileKind, ShellError};

use crate::domains::workspace_view::WorkspaceView;

use super::{
    Binding,
    mounts::{Mount, content, domain_error, entry, not_found, not_readable},
};

/// Read-only workspace-scoped settings and directory snapshot.
pub(super) struct WorkspaceMount;

const FILES: &[&str] = &["members.json", "settings.json"];

#[async_trait]
impl Mount for WorkspaceMount {
    fn description(&self) -> &'static str {
        "Workspace members and settings (read-only)."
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
        Ok(entry(path, kind))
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
}

async fn view(actor: &Binding<'_>, path: &str) -> Result<WorkspaceView, ShellError> {
    WorkspaceView::for_agent(actor.scope(), actor.agent, actor.represented())
        .await
        .map_err(|error| domain_error(path, error))
}
