//! Read-only channel mount. Day routes, by-id aliases and friendly names all
//! go through the Chat domain's agent and on-behalf-of visibility intersection.

use async_trait::async_trait;
use laravel::time::{Timestamp, civil::Date};
use serde::Deserialize;
use serde_json::json;
use vfs_shell::{Content, Entry, FileKind, PageLimits, ShellError};

use crate::{
    domains::chat::{self, ChatAccess},
    models::chat::Channel,
};

use super::{
    Binding,
    mounts::{
        Mount, Reach, ReadChunk, content, domain_error, entry, not_found, not_readable, slug,
        suffix,
    },
};

/// Channel trees and transcripts contain no executable or writable entries.
pub(super) struct ChannelsMount;

#[async_trait]
impl Mount for ChannelsMount {
    fn description(&self) -> &'static str {
        "Channel transcripts by day (read-only)."
    }

    fn reach(&self) -> Reach {
        Reach {
            label: "Channels",
            scope: "Messages in the channels the agent may read.",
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
        if matches!(relative, "" | "by-id") {
            let mut item = entry(path, FileKind::Directory);
            item.alias = relative == "by-id";
            return Ok(item);
        }
        let access = access(actor, path).await?;
        let (channel, tail) = resolve(&access, path, relative).await?;
        let kind = match tail {
            "" | "messages" | "threads" => FileKind::Directory,
            _ if day(tail).is_some() => FileKind::File,
            _ => return Err(not_found(path)),
        };
        Ok(channel_entry(path, &channel, tail, kind))
    }

    async fn list(
        &self,
        actor: &Binding<'_>,
        path: &str,
        relative: &str,
        limit: usize,
    ) -> Result<Vec<Entry>, ShellError> {
        let access = access(actor, path).await?;
        if matches!(relative, "" | "by-id") {
            let visible = visible(&access, path).await?;
            let by_id = entry("/channels/by-id", FileKind::Directory);
            let mut counts = std::collections::BTreeMap::<String, usize>::new();
            for channel in &visible {
                *counts.entry(slug(&channel.name)).or_default() += 1;
            }
            return Ok((relative.is_empty())
                .then_some(Entry {
                    alias: true,
                    ..by_id
                })
                .into_iter()
                .chain(visible.iter().map(|channel| {
                    let token = slug(&channel.name);
                    let name = if relative == "by-id" {
                        channel.id.clone()
                    } else if counts[&token] > 1 {
                        suffix(&token, &channel.id)
                    } else {
                        token
                    };
                    let mut item =
                        channel_entry(&format!("{path}/{name}"), channel, "", FileKind::Directory);
                    item.name = if relative == "by-id" {
                        channel.id.clone()
                    } else {
                        channel.name.clone()
                    };
                    item
                }))
                .take(limit)
                .collect());
        }
        let (channel, tail) = resolve(&access, path, relative).await?;
        Ok(match tail {
            "" => ["messages", "threads"]
                .into_iter()
                .take(limit)
                .map(|name| {
                    channel_entry(
                        &format!("{path}/{name}"),
                        &channel,
                        name,
                        FileKind::Directory,
                    )
                })
                .collect(),
            "threads" => Vec::new(),
            "messages" => chat::transcript_days(&access, &channel.id, limit.min(366))
                .await
                .map_err(|error| domain_error(path, error))?
                .into_iter()
                .map(|day| {
                    let tail = format!("messages/{day}.md");
                    channel_entry(&format!("{path}/{day}.md"), &channel, &tail, FileKind::File)
                })
                .collect(),
            _ if day(tail).is_some() => return Err(not_readable(path)),
            _ => return Err(not_found(path)),
        })
    }

    async fn read(
        &self,
        actor: &Binding<'_>,
        path: &str,
        relative: &str,
        ceiling: usize,
    ) -> Result<Content, ShellError> {
        let page = self
            .page(
                actor,
                path,
                relative,
                PageLimits {
                    entries: 2000,
                    bytes: ceiling,
                    scanned: 2000,
                    content: ceiling,
                },
                None,
            )
            .await?
            .ok_or_else(|| not_readable(path))?;
        if page.next.is_some() {
            return Err(ShellError::invalid(
                "Transcript exceeds the full-read budget. Read it in pages.",
            ));
        }
        content(path, page.bytes, None, ceiling)
    }

    async fn page(
        &self,
        actor: &Binding<'_>,
        path: &str,
        relative: &str,
        limits: PageLimits,
        state: Option<serde_json::Value>,
    ) -> Result<Option<ReadChunk>, ShellError> {
        if matches!(relative, "" | "by-id") {
            return Err(not_readable(path));
        }
        let access = access(actor, path).await?;
        let (channel, tail) = resolve(&access, path, relative).await?;
        let day = day(tail).ok_or_else(|| {
            if matches!(tail, "" | "messages" | "threads") {
                not_readable(path)
            } else {
                not_found(path)
            }
        })?;
        let after = state
            .map(serde_json::from_value::<TranscriptPosition>)
            .transpose()
            .map_err(|_| ShellError::invalid("Invalid transcript cursor."))?;
        let limit = limits.entries.min(limits.scanned);
        let rows = chat::transcript(
            &access,
            &channel.id,
            day,
            after.as_ref().map(|row| (row.timestamp, row.id.as_str())),
            limit.saturating_add(1),
        )
        .await
        .map_err(|error| domain_error(path, error))?;
        let mut bytes = Vec::new();
        let mut returned = 0;
        let mut last = None;
        for row in rows.iter().take(limit) {
            let size = row.text.len().saturating_add(usize::from(returned != 0));
            if size > limits.bytes.saturating_sub(bytes.len()) {
                if returned == 0 {
                    return Err(ShellError::invalid(
                        "A transcript record exceeds the byte budget. Raise maxBytes to continue.",
                    ));
                }
                break;
            }
            if returned != 0 {
                bytes.push(b'\n');
            }
            bytes.extend_from_slice(row.text.as_bytes());
            returned += 1;
            last = Some(json!({"timestamp": row.timestamp, "id": row.id}));
        }
        Ok(Some(ReadChunk {
            poll: None,
            bytes,
            returned,
            next: if returned < rows.len() { last } else { None },
        }))
    }
}

/// Cursor position is the pair used by the scoped transcript query.
#[derive(Deserialize)]
struct TranscriptPosition {
    timestamp: Timestamp,
    id: String,
}

async fn access<'a>(actor: &'a Binding<'a>, path: &str) -> Result<ChatAccess<'a>, ShellError> {
    ChatAccess::for_agent(actor.scope(), actor.agent, actor.represented())
        .await
        .map_err(|error| domain_error(path, error))
}

async fn visible(access: &ChatAccess<'_>, path: &str) -> Result<Vec<Channel>, ShellError> {
    access
        .readable_channels(None, None)
        .await
        .map_err(|error| domain_error(path, error))
}

async fn resolve<'a>(
    access: &ChatAccess<'_>,
    path: &str,
    relative: &'a str,
) -> Result<(Channel, &'a str), ShellError> {
    let (token, tail) = relative.split_once('/').unwrap_or((relative, ""));
    if token == "by-id" {
        let (id, rest) = tail.split_once('/').unwrap_or((tail, ""));
        return access
            .readable_channel(id)
            .await
            .map(|row| (row, rest))
            .map_err(|error| domain_error(path, error));
    }
    let mut matches: Vec<_> = visible(access, path)
        .await?
        .into_iter()
        .filter(|channel| {
            let name = slug(&channel.name);
            name == token || suffix(&name, &channel.id) == token
        })
        .collect();
    if matches.len() == 1 {
        return matches
            .pop()
            .map(|row| (row, tail))
            .ok_or_else(|| not_found(path));
    }
    if matches.is_empty() {
        return Err(not_found(path));
    }
    let candidates: Vec<_> = matches
        .iter()
        .map(|row| format!("/channels/{}", suffix(&slug(&row.name), &row.id)))
        .collect();
    Err(ShellError::new(
        "ambiguous_match",
        "Channel name is ambiguous.",
        json!({"path": path, "candidates": candidates}),
    ))
}

fn day(tail: &str) -> Option<Date> {
    let value = tail.strip_prefix("messages/")?.strip_suffix(".md")?;
    (value.len() == 10).then(|| value.parse().ok()).flatten()
}

fn channel_entry(path: &str, channel: &Channel, tail: &str, kind: FileKind) -> Entry {
    let mut item = entry(path, kind);
    let canonical = format!("/channels/by-id/{}", channel.id);
    item.canonical_path = Some(if tail.is_empty() {
        canonical
    } else {
        format!("{canonical}/{tail}")
    });
    item.metadata
        .insert("backend_type".into(), json!("channel"));
    item.metadata.insert("backend_id".into(), json!(channel.id));
    if kind == FileKind::File {
        item.metadata.insert("paged_collection".into(), json!(true));
    }
    item
}
