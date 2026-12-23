//! Read-only routine inventory. Schedule, source, and lifecycle changes
//! belong to the routines domain and its governed mutation surfaces.

use std::fmt::Write as _;

use async_trait::async_trait;
use serde_json::{Value, json};
use vfs_shell::{Content, Entry, FileKind, ShellError};

use crate::{
    domains::{routines, workspace_view::WorkspaceView},
    models::routines::Routine,
};

use super::{
    Binding,
    mounts::{
        ListChunk, Mount, Reach, content, domain_error, entry, generated_entry, not_found,
        not_readable, pretty_json, slug_or_empty, suffix,
    },
};

pub(super) struct RoutinesMount;

type Result<T> = std::result::Result<T, ShellError>;

fn slug(name: &str) -> String {
    slug_or_empty(&name.replace('_', "-").replace('@', "-at-")).unwrap_or_else(|| {
        let mut encoded = String::new();
        for byte in name.bytes() {
            if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
                encoded.push(char::from(byte));
            } else {
                let _ = write!(encoded, "%{byte:02X}");
            }
        }
        encoded
    })
}

/// Canonical IDs, exact listed names, and unique bare slugs address one row.
async fn resolve(view: &WorkspaceView, path: &str, relative: &str) -> Result<Routine> {
    if relative.contains('/') {
        return Err(not_found(path));
    }
    let token = relative
        .split_once(".json")
        .map_or(relative, |(token, _)| token);
    let alias = token.rsplit_once("--").filter(|(_, prefix)| {
        prefix.len() == 8 && prefix.bytes().all(|byte| byte.is_ascii_hexdigit())
    });
    if alias.is_none() {
        match routines::definition(view.scope(), token, false).await {
            Ok(row) => return Ok(row),
            Err(error) if error.status().as_u16() == 404 => (),
            Err(error) => return Err(domain_error(path, error)),
        }
    }
    let (label, prefix) = alias.map_or((token, None), |(label, prefix)| {
        (label, Some(prefix.to_ascii_lowercase()))
    });
    let mut matched = None;
    let mut cursor = None;
    loop {
        let page = routines::inventory(view, prefix.as_deref(), 100, cursor.as_deref())
            .await
            .map_err(|error| domain_error(path, error))?;
        cursor = page.next_cursor();
        for row in page
            .into_items()
            .into_iter()
            .filter(|row| slug(&row.name) == label)
        {
            if alias.is_some() {
                return Ok(row);
            }
            if matched.replace(row).is_some() {
                return Err(ShellError::invalid(format!(
                    "Routine slug is ambiguous: {token}. Use /routines/{{uuid}}.json."
                )));
            }
        }
        if cursor.is_none() {
            return matched.ok_or_else(|| not_found(path));
        }
    }
}

fn projection(row: &Routine) -> Value {
    // Whitelist the PHP definition fields. Internal Avok trash bookkeeping
    // and future storage columns never become part of this public projection.
    let time = |value: Option<laravel::time::Timestamp>| value.map(|time| format!("{time:.6}"));
    json!({
        "id":row.id, "workspace_id":row.workspace_id, "name":row.name,
        "description":row.description, "kind":row.kind, "built_in_key":row.built_in_key,
        "agent_id":row.agent_id, "instructions":row.instructions, "script":row.script,
        "script_runtime":row.script_runtime, "script_digest":row.script_digest,
        "script_engine_digest":row.script_engine_digest, "script_validated_at":time(row.script_validated_at),
        "version":row.version, "mode":row.mode, "notify":row.notify,
        "last_output_digest":row.last_output_digest, "cron_expression":row.cron_expression,
        "timezone":row.timezone, "is_active":row.is_active, "last_run_at":time(row.last_run_at),
        "next_run_at":time(row.next_run_at), "run_count":row.run_count,
        "consecutive_failures":row.consecutive_failures, "channel_id":row.channel_id,
        "keep_history":row.keep_history, "created_by_id":row.created_by_id,
        "last_result":row.last_result, "created_at":time(row.created_at), "updated_at":time(row.updated_at),
    })
}

fn routine_entry(path: &str, row: &Routine) -> Entry {
    let mut item = generated_entry(
        path,
        "routine",
        &row.id,
        "Routine JSON is a generated routine record.",
        "routine tools",
        "Use routine tools to create, update, run, pause, or delete routines.",
    );
    item.name = format!("{}.json", suffix(&slug(&row.name), &row.id));
    item.canonical_path = Some(format!("/routines/{}.json", row.id));
    item.metadata.insert("name".into(), json!(row.name));
    item.metadata.insert("active".into(), json!(row.is_active));
    item
}

async fn access(actor: &Binding<'_>, path: &str) -> Result<WorkspaceView> {
    WorkspaceView::for_agent(actor.scope(), actor.agent, actor.represented())
        .await
        .map_err(|error| domain_error(path, error))
}

#[async_trait]
impl Mount for RoutinesMount {
    fn description(&self) -> &'static str {
        "Routines (read-only)."
    }

    fn reach(&self) -> Reach {
        Reach {
            label: "Routines",
            scope: "Routine definitions and results.",
            reads: &["get_routine"],
            writes: Vec::new(),
        }
    }

    async fn stat(&self, actor: &Binding<'_>, path: &str, relative: &str) -> Result<Entry> {
        let view = access(actor, path).await?;
        if relative.is_empty() {
            return Ok(entry(path, FileKind::Directory));
        }
        Ok(routine_entry(path, &resolve(&view, path, relative).await?))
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
        let view = access(actor, path).await?;
        let page = routines::inventory(&view, None, limit.max(1) as u64, cursor)
            .await
            .map_err(|error| domain_error(path, error))?;
        Ok(Some(ListChunk {
            next: page.next_cursor().map(|cursor| json!({"keyset": cursor})),
            entries: page
                .items()
                .iter()
                .map(|row| routine_entry(&format!("/routines/{}.json", row.id), row))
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
            let entries = self.list(actor, path, relative, 100).await?;
            return super::mounts::listing_content(path, entries, ceiling);
        }
        let view = access(actor, path).await?;
        let row = resolve(&view, path, relative).await?;
        let mut payload = projection(&row);
        let reason = match actor.check_domain_tool("get_routine", path).await {
            Ok(false) => None,
            Ok(true) => Some(
                "Routine instructions, code and results need human approval for this agent: call the get_routine tool, which asks for approval, instead of reading this file.",
            ),
            Err(error)
                if error.code == "permission_denied" && error.context["tool"] == "get_routine" =>
            {
                Some(
                    "Routine instructions, code and results require the get_routine tool permission.",
                )
            }
            Err(error) => return Err(error),
        };
        if let Some(reason) = reason
            && let Some(fields) = payload.as_object_mut()
        {
            let hidden: Vec<_> = ["instructions", "script", "last_result", "content", "config"]
                .into_iter()
                .filter(|field| fields.remove(*field).is_some())
                .collect();
            fields.insert("redacted_fields".into(), json!(hidden));
            fields.insert("redaction_reason".into(), json!(reason));
        }
        content(path, pretty_json(path, &payload)?, None, ceiling)
    }
}
