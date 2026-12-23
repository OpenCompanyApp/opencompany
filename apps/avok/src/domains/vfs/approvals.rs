//! Read-only Work approvals. These paths can expose the agent's request and
//! replay disposition, but cannot resolve a card or change its pinned input.

mod redaction;

use async_trait::async_trait;
use serde_json::{Value, json};
use vfs_shell::{Content, Entry, FileKind, ShellError};

use crate::{domains::work::approvals::RequestedApprovals, models::runtime::RuntimeApproval};

use super::{
    Binding,
    mounts::{
        ListChunk, Mount, Reach, content, domain_error, entry, generated_entry, listing_content,
        not_found, not_readable, pretty_json,
    },
};

/// The optional home alias shows pending requests only, as Markdown.
pub(super) struct ApprovalsMount {
    pub pending: bool,
}

type Result<T> = std::result::Result<T, ShellError>;

fn timestamp(value: Option<laravel::time::Timestamp>) -> Option<String> {
    value.map(|time| time.strftime("%Y-%m-%dT%H:%M:%S+00:00").to_string())
}

fn payload(row: &RuntimeApproval) -> Value {
    // Redact a cloned context only. The runtime keeps the immutable original.
    let mut context = row
        .tool_execution_context
        .clone()
        .unwrap_or_else(|| json!([]));
    redaction::redact(&mut context);
    json!({
        "id":row.id, "type":row.kind, "title":redaction::text(&row.title),
        "description":redaction::text(&row.description), "requester_id":row.requester_id,
        "amount":row.amount.as_ref().map(|amount| format!("{amount:.2}")), "status":row.status,
        "responded_by_id":row.responded_by_id, "responded_at":timestamp(row.responded_at),
        "channel_id":row.channel_id, "tool_execution_context":context,
        "created_at":timestamp(row.created_at), "updated_at":timestamp(row.updated_at),
    })
}

pub(super) fn pending_directory() -> Entry {
    let mut item = entry("/me/pending", FileKind::Directory);
    item.capabilities = vec!["browse".into(), "read".into()];
    item.metadata.insert(
        "description".into(),
        json!("Your pending approvals (read-only)."),
    );
    item
}

async fn access<'a>(actor: &'a Binding<'_>, path: &str) -> Result<RequestedApprovals<'a>> {
    RequestedApprovals::new(actor.scope(), actor.agent, actor.represented())
        .await
        .map_err(|error| domain_error(path, error))
}

impl ApprovalsMount {
    async fn lookup(
        &self,
        actor: &Binding<'_>,
        path: &str,
        relative: &str,
    ) -> Result<RuntimeApproval> {
        if relative.contains('/') {
            return Err(not_found(path));
        }
        let id = if self.pending {
            relative.strip_suffix(".md").unwrap_or(relative)
        } else {
            relative.split_once(".json").map_or(relative, |(id, _)| id)
        };
        access(actor, path)
            .await?
            .find(id, self.pending)
            .await
            .map_err(|error| domain_error(path, error))
    }

    fn item(&self, path: &str, row: &RuntimeApproval) -> Entry {
        let mut item = generated_entry(
            path,
            "approval",
            &row.id,
            "Approval JSON is a generated approval record.",
            "approval tools",
            "A human can approve or reject the request. Use this file to inspect its state.",
        );
        let extension = if self.pending { "md" } else { "json" };
        item.name = format!("{}.{extension}", row.id);
        item.canonical_path = Some(format!("/approvals/{}.json", row.id));
        item.metadata.insert("status".into(), json!(row.status));
        item.metadata
            .insert("title".into(), json!(redaction::text(&row.title)));
        if self.pending {
            let context = row.tool_execution_context.as_ref().unwrap_or(&Value::Null);
            item.metadata
                .insert("operation".into(), json!(operation(context)));
            item.metadata.insert("path".into(), json!(subject(context)));
            item.metadata
                .insert("created_at".into(), json!(timestamp(row.created_at)));
        }
        item
    }
}

fn operation(context: &Value) -> Option<String> {
    context["vfs_approval"]["operation"]
        .as_str()
        .or_else(|| context["vfs_change_set"]["items"][0]["operation"].as_str())
        .or_else(|| context["tool_slug"].as_str())
        .or_else(|| context["pin"]["tool"].as_str())
        .map(redaction::text)
}

fn subject(context: &Value) -> Option<String> {
    context["vfs_approval"]["subject"]
        .as_str()
        .or_else(|| context["parameters"]["path"].as_str())
        .or_else(|| context["parameters"]["command"].as_str())
        .map(redaction::text)
}

fn markdown(path: &str, row: &RuntimeApproval) -> Result<Vec<u8>> {
    let context = row.tool_execution_context.as_ref().unwrap_or(&Value::Null);
    let vfs = &context["vfs_approval"];
    let required = vfs["approved_tools"]
        .as_array()
        .or_else(|| context["vfs_change_set"]["required_tools"].as_array());
    let tools = required
        .map(|values| {
            values
                .iter()
                .filter_map(Value::as_str)
                .map(redaction::text)
                .collect::<Vec<_>>()
                .join(", ")
        })
        .or_else(|| {
            context["tool_slug"]
                .as_str()
                .or_else(|| context["pin"]["tool"].as_str())
                .map(redaction::text)
        })
        .unwrap_or_default();
    let mut text = format!(
        "# {}\n\n- id: {}\n- status: {}\n- operation: {}\n- path: {}\n- tools: {}\n- created_at: {}\n\nThis change applies automatically when a human approves it. Keep working; do not retry the call.",
        redaction::text(&row.title),
        row.id,
        row.status,
        operation(context).as_deref().unwrap_or("unknown"),
        subject(context).as_deref().unwrap_or("-"),
        tools,
        timestamp(row.created_at).unwrap_or_default()
    );
    let preview = vfs
        .get("preview")
        .or_else(|| context["vfs_change_set"].get("items"));
    if let Some(preview) = preview.filter(|preview| !preview.is_null()) {
        let mut preview = preview.clone();
        redaction::redact(&mut preview);
        let preview =
            String::from_utf8(pretty_json(path, &preview)?).map_err(|_| not_readable(path))?;
        text.push_str(&format!("\n\n## Preview\n\n```json\n{preview}\n```"));
    }
    Ok(text.into_bytes())
}

#[async_trait]
impl Mount for ApprovalsMount {
    fn description(&self) -> &'static str {
        "Your approval requests (read-only)."
    }

    fn reach(&self) -> Reach {
        Reach {
            label: "Approvals",
            scope: "Approval requests the agent made.",
            reads: &[],
            writes: Vec::new(),
        }
    }

    async fn stat(&self, actor: &Binding<'_>, path: &str, relative: &str) -> Result<Entry> {
        if relative.is_empty() {
            access(actor, path).await?;
            return Ok(if self.pending {
                pending_directory()
            } else {
                entry(path, FileKind::Directory)
            });
        }
        Ok(self.item(path, &self.lookup(actor, path, relative).await?))
    }

    async fn list(
        &self,
        actor: &Binding<'_>,
        path: &str,
        relative: &str,
        limit: usize,
    ) -> Result<Vec<Entry>> {
        Ok(self
            .list_page(actor, path, relative, limit, None)
            .await?
            .map_or_else(Vec::new, |page| page.entries))
    }

    async fn list_page(
        &self,
        actor: &Binding<'_>,
        path: &str,
        relative: &str,
        limit: usize,
        cursor: Option<&str>,
    ) -> Result<Option<ListChunk>> {
        if !relative.is_empty() {
            return Err(not_readable(path));
        }
        let page = access(actor, path)
            .await?
            .page(self.pending, limit.max(1) as u64, cursor)
            .await
            .map_err(|error| domain_error(path, error))?;
        let extension = if self.pending { "md" } else { "json" };
        Ok(Some(ListChunk {
            next: page.next_cursor().map(|cursor| json!({"keyset": cursor})),
            entries: page
                .items()
                .iter()
                .map(|row| self.item(&format!("{path}/{}.{extension}", row.id), row))
                .collect(),
        }))
    }

    async fn read(
        &self,
        actor: &Binding<'_>,
        path: &str,
        relative: &str,
        ceiling: usize,
    ) -> Result<Content> {
        if relative.is_empty() {
            return listing_content(path, self.list(actor, path, relative, 100).await?, ceiling);
        }
        let row = self.lookup(actor, path, relative).await?;
        let bytes = if self.pending {
            markdown(path, &row)?
        } else {
            pretty_json(path, &payload(&row))?
        };
        content(path, bytes, None, ceiling)
    }
}
