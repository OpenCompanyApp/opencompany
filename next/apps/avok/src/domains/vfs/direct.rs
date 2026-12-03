//! Direct VFS operation family. Arguments are decoded as data and each call
//! uses the same workspace binding, mount registry and audit as the shell.

use std::{sync::Arc, time::Instant};

use async_trait::async_trait;
use laravel::crypt::Encrypter;
use opencompany_ai::ToolDefinition;
use opencompany_authz::policy::ActionClass;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use vfs_shell::{
    CursorBinding, CursorPayload, Entry, ExecutionMode, FileKind, PageLimits, ShellError,
};

use crate::{
    domains::{
        events::EventLog,
        runtime::tools::{
            ComposedPolicy, GateNotice, RegistryCall, Tool, ToolContext, ToolRegistry, ToolSource,
            ToolSpec,
        },
    },
    models::{vfs as store, workspace_scope::WorkspaceScope},
};

use super::{
    Binding,
    audit::Audit,
    host,
    mounts::{MountRegistry, Write, WriteMode, not_readable, valid_path},
};

const CEILING: usize = 20 * 1024 * 1024;

/// Register the PHP tool descriptors, using their original model-visibility settings.
pub(super) fn register(
    registry: &mut ToolRegistry,
    mounts: &MountRegistry,
    events: EventLog,
    encryption: &Encrypter,
) -> laravel::Result<()> {
    let reference = vfs_shell::reference().map_err(|error| laravel::Error::msg(error.message))?;
    let tools = reference
        .tools
        .as_object()
        .ok_or_else(|| laravel::Error::msg("Missing VFS tool catalog."))?;
    for (name, descriptor) in tools {
        if name == "vfs_exec" {
            continue;
        }
        let description = descriptor["description"]
            .as_str()
            .ok_or_else(|| laravel::Error::msg("Missing VFS tool description."))?;
        registry.register(Arc::new(DirectTool {
            definition: ToolDefinition {
                name: name.clone(),
                description: description.into(),
                parameters: descriptor["schema"].clone(),
            },
            visible: descriptor["direct"].as_bool() == Some(true),
            mounts: mounts.clone(),
            events,
            encryption: encryption.clone(),
        }))?;
    }
    Ok(())
}

struct DirectTool {
    definition: ToolDefinition,
    visible: bool,
    mounts: MountRegistry,
    events: EventLog,
    encryption: Encrypter,
}

#[async_trait]
impl Tool for DirectTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            definition: self.definition.clone(),
            source: ToolSource::BuiltIn,
            model_visible: self.visible,
            definition_revision: None,
            action_class: match self.definition.name.as_str() {
                "vfs_rm" => ActionClass::Delete,
                "vfs_write" | "vfs_edit" | "vfs_patch" | "vfs_mv" | "vfs_cp" | "vfs_mkdir" => {
                    ActionClass::ReversibleEdit
                }
                _ => ActionClass::Read,
            },
        }
    }

    fn composed_policy(&self, arguments: &Value) -> Option<ComposedPolicy> {
        if matches!(self.definition.name.as_str(), "vfs_patch" | "vfs_edit")
            && let Ok(path) = path_arg(arguments, "path", false)
            && let Some(area) = super::agents::profile_path(&path)
        {
            return Some(ComposedPolicy {
                name: if area == "identity" {
                    "update_agent_identity_file"
                } else {
                    "vfs_patch"
                },
                class: ActionClass::Governance,
                preview: self.definition.name == "vfs_edit"
                    && arguments["dry_run"].as_bool() == Some(true),
            });
        }
        let class = self.spec().action_class;
        (class != ActionClass::Read && self.definition.name != "vfs_write").then_some(
            ComposedPolicy {
                name: "vfs_write",
                class,
                preview: arguments["dry_run"].as_bool() == Some(true),
            },
        )
    }

    async fn gate_audit(
        &self,
        context: &ToolContext<'_>,
        call: &opencompany_ai::ToolCall,
        notice: GateNotice,
    ) -> laravel::Result<()> {
        let class = self
            .composed_policy(&call.arguments)
            .map_or_else(|| self.spec().action_class, |policy| policy.class);
        super::audit::tool_gate(context, self.events, call, class, notice).await
    }

    fn stages_code_writes(&self) -> bool {
        true
    }

    async fn execute(&self, _: &ToolContext<'_>, _: Value) -> laravel::Result<Value> {
        Err(laravel::Error::msg(
            "VFS must execute inside the tool registry.",
        ))
    }

    async fn execute_registered(
        &self,
        context: &ToolContext<'_>,
        args: Value,
        call: RegistryCall<'_>,
    ) -> laravel::Result<Value> {
        let actor = Binding::new(context, self.events, false).map_err(shell_abort)?;
        let name = self.definition.name.as_str();
        let start = Instant::now();
        let mut audit = Audit::default();
        let mut mounts = self.mounts.clone();
        let definitions = call.discover().await?;
        mounts
            .register(
                "/tools",
                super::catalog::CatalogMount::tools(&definitions).map_err(shell_abort)?,
            )
            .map_err(shell_abort)?;
        let result = match name {
            "vfs_stat" | "vfs_exists" | "vfs_ls" | "vfs_read" => {
                self.reader(&actor, &mounts, &mut audit, &args).await
            }
            "vfs_find" | "vfs_rg" => self.search(&actor, &mounts, &mut audit, &args, &call).await,
            _ => self.writer(&actor, &mounts, &mut audit, &args).await,
        };
        let error = result
            .as_ref()
            .err()
            .and_then(|error| error.downcast_ref::<ShellError>());
        audit.record(
            &actor,
            name,
            args["path"].as_str().unwrap_or("/"),
            start,
            error.map_or(Ok(None), Err),
        )?;
        let output = match result {
            Ok(value) => value,
            Err(error) => match error.downcast_ref::<ShellError>() {
                Some(error) => json!({"error": error, "ok": false}),
                None => return Err(error),
            },
        };
        audit.flush(actor.scope(), self.events).await?;
        Ok(output)
    }
}

impl DirectTool {
    async fn reader(
        &self,
        actor: &Binding<'_>,
        mounts: &MountRegistry,
        audit: &mut Audit,
        args: &Value,
    ) -> laravel::Result<Value> {
        let path = path_arg(args, "path", self.definition.name == "vfs_ls").map_err(shell_abort)?;
        let start = Instant::now();
        if self.definition.name == "vfs_ls" {
            let limit = integer(args, "limit", 100, 1000);
            let tokens = Tokens::new(actor, &self.encryption, &path, "avok-direct-list-v1");
            let cursor = args["cursor"].as_str();
            let (_, seen) = tokens.open(cursor).map_err(shell_abort)?;
            let end = seen.saturating_add(limit);
            if end > 10_000 {
                return Err(shell_abort(ShellError::invalid(
                    "Narrow the path to continue this listing.",
                )));
            }
            let listing = host::list(actor, mounts, &path, end + 1).await;
            audit.record(actor, "list", &path, start, listing.as_ref().map(|_| None))?;
            let listing = listing.map_err(shell_abort)?;
            let truncated = listing.len() > end;
            let items: Vec<_> = listing
                .into_iter()
                .skip(seen)
                .take(limit)
                .map(entry_json)
                .collect();
            let next = if truncated {
                Some(tokens.seal(json!({}), end).map_err(shell_abort)?)
            } else {
                None
            };
            return Ok(json!({
                "path": path, "items": items, "count": items.len(), "returned": items.len(),
                "limit": limit, "cursor": cursor, "next_cursor": next, "truncated": truncated,
                "total_count": (!truncated).then_some(seen + items.len()), "count_is_exact": !truncated,
                "seen_before": seen, "scanned": items.len(), "skipped": 0,
            }));
        }
        let stat = host::stat(actor, mounts, &path).await;
        audit.record(actor, "stat", &path, start, stat.as_ref().map(Some))?;
        if self.definition.name == "vfs_exists" {
            return match stat {
                Ok(stat) => Ok(json!({"path": path, "exists": true, "stat": entry_json(stat)})),
                Err(error) if error.code == "not_found" => {
                    Ok(json!({"path": path, "exists": false}))
                }
                Err(error) => Err(shell_abort(error)),
            };
        }
        let stat = stat.map_err(shell_abort)?;
        if self.definition.name == "vfs_stat" {
            return Ok(entry_json(stat));
        }
        if stat.kind == FileKind::Directory {
            return Err(shell_abort(not_readable(&path)));
        }
        let body = self.read_file(actor, mounts, args, &path, &stat).await;
        let failure = body.as_ref().err().cloned();
        audit.record(
            actor,
            "read",
            &path,
            start,
            failure.as_ref().map_or(Ok(Some(&stat)), Err),
        )?;
        let mut result = body.map_err(shell_abort)?;
        result["path"] = json!(path);
        result["canonical_path"] = json!(stat.canonical_path);
        result["capabilities"] = json!(stat.capabilities);
        Ok(result)
    }

    async fn read_file(
        &self,
        actor: &Binding<'_>,
        mounts: &MountRegistry,
        args: &Value,
        path: &str,
        stat: &Entry,
    ) -> Result<Value, ShellError> {
        let cursor = args["cursor"].as_str();
        let reply_budget = if actor.context.staged_vfs.is_some() {
            crate::domains::code_mode::sandbox::CALLBACK_BYTES
        } else {
            (actor.context.budgets.max_output_tokens as usize)
                .saturating_mul(4)
                .max(1)
        };
        let bytes = integer(args, "maxBytes", 50_000, 2_000_000).min(reply_budget);
        if stat
            .metadata
            .get("paged_collection")
            .and_then(Value::as_bool)
            == Some(true)
        {
            if integer(args, "offset", 1, usize::MAX) != 1 {
                return Err(ShellError::invalid("Use a cursor for a paged collection."));
            }
            let tokens = Tokens::new(actor, &self.encryption, path, "avok-direct-read-v1");
            let (state, seen) = tokens.open(cursor)?;
            let entries = integer(args, "limit", 2_000, 2_000);
            let limits = PageLimits {
                bytes,
                entries,
                scanned: entries,
                content: CEILING,
            };
            let (mount, relative) = mounts.resolve(path)?;
            let page = mount
                .page(actor, path, relative, limits, state)
                .await?
                .ok_or_else(|| not_readable(path))?;
            let text = std::str::from_utf8(&page.bytes)
                .map_err(|_| ShellError::invalid("Expected UTF-8 collection content."))?;
            let truncated = page.next.is_some();
            let next = page
                .next
                .or(page.poll)
                .map(|next| tokens.seal(next, seen + page.returned))
                .transpose()?;
            return Ok(json!({
                "content": text, "bytes": page.bytes.len(), "version": stat.version,
                "paged_collection": true, "returned": page.returned, "seen_before": seen,
                "truncated": truncated, "next_cursor": next,
            }));
        }
        if cursor.is_some() {
            return Err(ShellError::invalid("Use offset for a regular text file."));
        }
        let content = host::read(actor, mounts, path, CEILING).await?;
        let text = std::str::from_utf8(&content.bytes)
            .ok()
            .filter(|text| !text.contains('\0'))
            .ok_or_else(|| {
                ShellError::invalid("Expected UTF-8 text. Inspect binary bytes with xxd or base64.")
            })?;
        let mut result = line_page(text, args, bytes)?;
        result["version"] = json!(content.version);
        Ok(result)
    }

    /// Reuse bounded shell walkers for search. Only normalized paths and
    /// literal quoted operands enter the generated command.
    async fn search(
        &self,
        actor: &Binding<'_>,
        mounts: &MountRegistry,
        audit: &mut Audit,
        args: &Value,
        call: &RegistryCall<'_>,
    ) -> laravel::Result<Value> {
        let find = self.definition.name == "vfs_find";
        let paths = args["paths"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|value| path_arg(&json!({"path": value}), "path", false))
            .collect::<Result<Vec<_>, _>>()
            .map_err(shell_abort)?;
        let paths = if paths.is_empty() {
            vec!["/".to_owned()]
        } else {
            paths
        };
        let targets = paths
            .iter()
            .map(|path| quote(path))
            .collect::<Vec<_>>()
            .join(" ");
        let mut command;
        if find {
            command = format!("find {targets}");
            if let Some(name) = args["name"].as_str().filter(|name| !name.is_empty()) {
                command.push_str(&format!(" -name {}", quote(name)));
            }
            if let Some(kind) = args["type"]
                .as_str()
                .filter(|name| !matches!(*name, "" | "any"))
            {
                command.push_str(&format!(" -type {}", quote(kind)));
            }
        } else {
            let pattern = args["pattern"]
                .as_str()
                .ok_or_else(|| shell_abort(ShellError::invalid("A search pattern is required.")))?;
            let command_name = if args["regex"].as_bool() == Some(false) {
                "grep"
            } else {
                "rg"
            };
            let insensitive = if args["ignoreCase"].as_bool() == Some(true) {
                " -i"
            } else {
                ""
            };
            command = format!(
                "{command_name} -Hrn{insensitive} -- {} {targets}",
                quote(pattern)
            );
        }
        let limits = vfs_shell::Limits {
            max_entries: integer(args, "limit", 100, 1000),
            max_matches: integer(args, "maxMatches", 100, 2000),
            max_depth: integer(args, "maxDepth", 3, 16),
            max_files: integer(args, "maxFiles", 100, 2000),
            output_bytes: Some(
                i64::from(actor.context.budgets.max_output_tokens).saturating_mul(4),
            ),
            ..Default::default()
        };
        let host::StagedInvocation {
            result: execution, ..
        } = host::execute(
            actor,
            mounts,
            self.encryption.clone(),
            host::Invocation {
                command,
                session: Default::default(),
                limits,
                cursor: args["cursor"].as_str().map(str::to_owned),
                mode: ExecutionMode::Apply,
                commands: Vec::new(),
            },
            audit,
            call,
        )
        .await?;
        let result = execution.map_err(shell_abort)?;
        let lines = result
            .stdout
            .lines()
            .filter(|line| !line.is_empty() && !line.starts_with("[truncated"));
        if find {
            let mut items = Vec::new();
            for path in lines.take(limits.max_entries) {
                let stat = host::stat(actor, mounts, path).await;
                audit.record(actor, "stat", path, Instant::now(), stat.as_ref().map(Some))?;
                if let Ok(stat) = stat {
                    items.push(entry_json(stat));
                }
            }
            return Ok(json!({
                "paths": paths, "items": items, "count": items.len(), "returned": items.len(),
                "limit": limits.max_entries, "cursor": args["cursor"], "next_cursor": result.next_cursor,
                "seen_before": result.result["seen_before"], "scanned": result.result["scanned"],
                "max_files": limits.max_files, "skipped": result.result["skipped"], "truncated": result.truncated,
            }));
        }
        let backend = if result.result["indexed"] == true {
            "source_index+live"
        } else {
            "live"
        };
        let matches: Vec<_> = lines
            .take(limits.max_matches)
            .map(|line| {
                let mut tail = line;
                while let Some((_, rest)) = tail.split_once(':') {
                    if let Some((number, text)) = rest.split_once(':')
                        && let Ok(number) = number.parse::<u64>()
                    {
                        let path = &line[..line.len() - rest.len() - 1];
                        let canonical = result.result["canonical_paths"][path]
                            .as_str()
                            .unwrap_or(path);
                        return json!({"path": path, "canonical_path": canonical, "line": number,
                                  "text": text, "snippet": text, "backend": backend});
                    }
                    tail = rest;
                }
                json!({"text": line})
            })
            .collect();
        Ok(json!({
            "pattern": args["pattern"], "paths": paths, "matches": matches, "count": matches.len(),
            "returned": matches.len(), "limit": limits.max_matches, "max_files": limits.max_files,
            "backend": backend, "truncated": result.truncated || result.output_truncated,
        }))
    }

    async fn writer(
        &self,
        actor: &Binding<'_>,
        mounts: &MountRegistry,
        audit: &mut Audit,
        args: &Value,
    ) -> laravel::Result<Value> {
        let start = Instant::now();
        let (path, operation) = operation(&self.definition.name, args).map_err(shell_abort)?;
        let class = actor.context.authorized_class().as_str();
        let mode = if args["dry_run"].as_bool() == Some(true) {
            ExecutionMode::DryRun
        } else {
            ExecutionMode::Apply
        };
        let result = if let Some(stage) = actor.context.staged_vfs {
            if args["idempotency_key"].is_string() {
                Err(shell_abort(ShellError::invalid(
                    "Code Mode uses the runtime callback slot for replay. Omit idempotency_key.",
                )))
            } else {
                stage
                    .write(
                        actor,
                        mounts,
                        &self.definition.name,
                        &path,
                        &operation,
                        mode,
                    )
                    .await
            }
        } else {
            match args["idempotency_key"]
                .as_str()
                .filter(|_| mode == ExecutionMode::Apply)
            {
                Some(key) => {
                    self.remember(actor, mounts, &path, &operation, class, key, args)
                        .await
                }
                None => host::apply_write(
                    actor,
                    mounts,
                    self.events,
                    &path,
                    &operation,
                    mode,
                    class,
                    None,
                    None,
                )
                .await
                .map(|applied| applied.output),
            }
        };
        if let Err(error) = &result
            && let Some(error) = error.downcast_ref::<ShellError>()
        {
            audit.failure(
                actor,
                operation.operation(),
                &path,
                start,
                Some(class),
                error,
            )?;
        }
        result
    }

    /// The replay check, the domain mutation, the audit and the receipt share
    /// the workspace write lock and commit in the same transaction.
    #[allow(clippy::too_many_arguments)]
    async fn remember(
        &self,
        actor: &Binding<'_>,
        mounts: &MountRegistry,
        path: &str,
        write: &Write,
        class: &str,
        key: &str,
        args: &Value,
    ) -> laravel::Result<Value> {
        if key.is_empty() || key.len() > 191 || key.contains('\0') {
            return Err(shell_abort(ShellError::invalid("Invalid idempotency key.")));
        }
        let mut normalized = json!([self.definition.name, actor.represented(), path, args]);
        normalized.sort_all_objects();
        let signature = hex::encode(Sha256::digest(normalized.to_string()));
        WorkspaceScope::transaction(|| {
            Box::pin(async move {
                Box::pin(actor.scope().serialize(async || {
                    if !actor.context.checkpoint().await? {
                        return Err(laravel::Error::msg("VFS run ownership was lost."));
                    }
                    if let Some(receipt) = store::replay(actor.scope(), actor.agent, key).await? {
                        if receipt["signature"] != signature {
                            return Err(shell_abort(ShellError::new(
                                "conflict",
                                "This key already belongs to a different mutation.",
                                json!([]),
                            )));
                        }
                        // Recheck target visibility before releasing metadata from
                        // a previously committed run.
                        let saved = receipt["output"]["canonical_path"].as_str().unwrap_or(path);
                        let trash = (receipt["output"]["status"] == "trashed")
                            .then(|| {
                                saved
                                    .strip_prefix("/docs/by-id/")
                                    .map(|id| format!("/docs/.trash/{id}"))
                            })
                            .flatten();
                        host::stat(actor, mounts, trash.as_deref().unwrap_or(saved))
                            .await
                            .map_err(shell_abort)?;
                        return Ok(receipt["output"].clone());
                    }
                    let applied = host::apply_write(
                        actor,
                        mounts,
                        self.events,
                        path,
                        write,
                        ExecutionMode::Apply,
                        class,
                        None,
                        Some(format!("vfs:write:{}", laravel::str::Uuid::new_v4())),
                    )
                    .await?;
                    store::remember(
                        actor.scope(),
                        actor.agent,
                        key,
                        write.operation(),
                        path,
                        json!({"signature": signature, "output": applied.output}),
                    )
                    .await?;
                    Ok(applied.output)
                }))
                .await
            })
        })
        .await
    }
}

fn operation(name: &str, args: &Value) -> Result<(String, Write), ShellError> {
    let version = args["version"].as_str().map(str::to_owned);
    let path = || path_arg(args, "path", false);
    let op = match name {
        "vfs_write" => {
            let text = args["content"]
                .as_str()
                .ok_or_else(|| ShellError::invalid("Content is required."))?;
            if text.len() > CEILING {
                return Err(ShellError::invalid("Content exceeds the write budget."));
            }
            let mode = match args["mode"].as_str() {
                Some("overwrite") => WriteMode::Overwrite,
                Some("append") => WriteMode::Append,
                _ => WriteMode::Create,
            };
            (
                path()?,
                Write::Content {
                    text: text.into(),
                    version,
                    mode,
                },
            )
        }
        "vfs_patch" => {
            let source = args["patch"]
                .as_str()
                .ok_or_else(|| ShellError::invalid("Patch text is required."))?;
            (
                path()?,
                Write::Patch {
                    source: source.into(),
                    version,
                },
            )
        }
        "vfs_edit" => {
            let edits = serde_json::from_value(args["edits"].clone())
                .map_err(|_| ShellError::invalid("Expected a list of text edits."))?;
            (
                path()?,
                Write::Edits {
                    version,
                    edits,
                    preview: args["dry_run"].as_bool() == Some(true),
                },
            )
        }
        "vfs_mkdir" => (path()?, Write::Directory),
        "vfs_rm" => (path()?, Write::Remove { recursive: false }),
        "vfs_cp" => (
            path_arg(args, "destination", false)?,
            Write::Copy {
                source: path_arg(args, "source", false)?,
            },
        ),
        "vfs_mv" => (
            path_arg(args, "source", false)?,
            Write::Move {
                destination: path_arg(args, "destination", false)?,
                replace: false,
            },
        ),
        _ => {
            return Err(ShellError::unsupported(
                "This VFS operation is unavailable.",
            ));
        }
    };
    Ok(op)
}

/// Encode a literal in the compatibility lexer's POSIX quote syntax.
fn quote(text: &str) -> String {
    format!("'{}'", text.replace('\'', "'\\''"))
}

fn path_arg(args: &Value, key: &str, root_default: bool) -> Result<String, ShellError> {
    let text = args[key]
        .as_str()
        .unwrap_or(if root_default { "/" } else { "" })
        .trim();
    if text.is_empty() || text.contains('\0') || text.len() > 4096 {
        return Err(ShellError::invalid("Expected a virtual path."));
    }
    let path = vfs_shell::normalize_path(text, "/");
    if !valid_path(&path) {
        return Err(ShellError::invalid("Expected a normalized virtual path."));
    }
    Ok(path)
}

fn shell_abort(error: ShellError) -> laravel::Error {
    laravel::Error::new(422, error)
}

fn integer(args: &Value, field: &str, default: usize, cap: usize) -> usize {
    args[field]
        .as_i64()
        .map(|value| usize::try_from(value).unwrap_or(1).clamp(1, cap))
        .unwrap_or(default)
}

fn entry_json(entry: Entry) -> Value {
    json!({
        "name": entry.name, "path": entry.path, "canonical_path": entry.canonical_path,
        "type": if entry.kind == FileKind::Directory { "directory" } else { "file" },
        "size": entry.size, "version": entry.version, "metadata": entry.metadata,
        "capabilities": entry.capabilities, "backend_type": entry.metadata.get("backend_type"),
        "backend_id": entry.metadata.get("backend_id"),
    })
}

/// Render numbered or raw text while keeping the next byte boundary valid UTF-8.
fn line_page(text: &str, args: &Value, bytes: usize) -> Result<Value, ShellError> {
    let offset = integer(args, "offset", 1, usize::MAX);
    let limit = integer(args, "limit", 2000, 20_000);
    let byte = args["line_byte_offset"]
        .as_u64()
        .and_then(|byte| usize::try_from(byte).ok())
        .unwrap_or_default();
    let raw = args["raw"].as_bool() == Some(true);
    let mut output = String::new();
    let mut spans = text.split_inclusive('\n');
    let total = spans.clone().count();
    let mut returned = 0;
    let mut next = None;
    let mut skipped = 0;
    for line in spans.by_ref().take(offset - 1) {
        skipped += line.len();
    }
    for (index, line) in spans.take(limit).enumerate() {
        let at = if index == 0 { byte } else { 0 };
        let number = offset + index;
        if at != 0 && (at >= line.len() || !line.is_char_boundary(at)) {
            return Err(ShellError::invalid(
                "line_byte_offset must be a UTF-8 boundary inside the line.",
            ));
        }
        let prefix = if raw {
            String::new()
        } else {
            format!("{number:6}\t")
        };
        let line = &line[at..];
        let printable = if raw {
            line
        } else {
            line.trim_end_matches('\n')
        };
        let size = prefix
            .len()
            .saturating_add(printable.len())
            .saturating_add(usize::from(!raw));
        if output.len().saturating_add(size) > bytes {
            if returned == 0 {
                let room = bytes
                    .saturating_sub(prefix.len() + usize::from(!raw))
                    .max(1);
                let mut boundary = room.min(printable.len());
                while !printable.is_char_boundary(boundary) {
                    boundary -= 1;
                }
                if boundary == 0 {
                    boundary = printable.chars().next().map_or(0, char::len_utf8);
                }
                output.push_str(&prefix);
                output.push_str(&printable[..boundary]);
                if !raw {
                    output.push('\n');
                }
                returned += 1;
                if at + boundary < line.len() + at {
                    next = Some((number, at + boundary));
                }
            }
            break;
        }
        output.push_str(&prefix);
        output.push_str(printable);
        if !raw {
            output.push('\n');
        }
        returned += 1;
    }
    let truncated = next.is_some() || offset.saturating_sub(1).saturating_add(returned) < total;
    let mut result = json!({
        "offset": offset, "total_lines": total, "content": output, "bytes": output.len(),
        "returned_lines": returned, "truncated": truncated,
    });
    if byte > 0 && skipped < text.len() {
        result["line_byte_offset"] = json!(byte);
    }
    if let Some((line, byte)) = next {
        result["line_cut"] = json!(true);
        result["next_offset"] = json!(line);
        result["next_line_byte_offset"] = json!(byte);
    } else if truncated {
        result["next_offset"] = json!(offset + returned);
    }
    Ok(result)
}

struct Tokens<'a> {
    key: &'a Encrypter,
    adapter: &'static str,
    path: &'a str,
    scope: String,
}

impl<'a> Tokens<'a> {
    fn new(actor: &Binding<'_>, key: &'a Encrypter, path: &'a str, adapter: &'static str) -> Self {
        Self {
            key,
            path,
            adapter,
            scope: hex::encode(Sha256::digest(
                json!([actor.scope().id(), actor.agent, actor.represented()]).to_string(),
            )),
        }
    }

    fn binding(&self) -> CursorBinding<'_> {
        CursorBinding {
            adapter: self.adapter,
            path: self.path,
            scope: &self.scope,
        }
    }

    fn open(&self, token: Option<&str>) -> Result<(Option<Value>, usize), ShellError> {
        let Some(token) = token else {
            return Ok((None, 0));
        };
        let bad = || ShellError::invalid("Invalid VFS cursor.");
        if token.len() > 64 * 1024 {
            return Err(bad());
        }
        let plain = self.key.decrypt_string(token).map_err(|_| bad())?;
        let decoded = CursorPayload::decode(serde_json::from_str(&plain).map_err(|_| bad())?)?;
        let (state, seen) = decoded.bind(&self.binding())?;
        Ok((
            Some(state.clone()),
            usize::try_from(seen).map_err(|_| bad())?,
        ))
    }

    fn seal(&self, state: Value, seen: usize) -> Result<String, ShellError> {
        let payload = CursorPayload::new(&self.binding(), state, seen as u64)?;
        let text = serde_json::to_string(&payload)
            .map_err(|_| ShellError::invalid("Could not encode cursor."))?;
        self.key
            .encrypt_string(&text)
            .map_err(|_| ShellError::invalid("Could not seal cursor."))
    }
}

#[cfg(test)]
mod tests {
    use super::{json, line_page, quote};

    #[test]
    fn search_arguments_do_not_become_shell_syntax() {
        let input = "agent's notes; rm /docs/* | $HOME";
        let parsed =
            vfs_shell::parse(&format!("find /docs -name {}", quote(input))).expect("quoted token");
        assert_eq!(parsed.len(), 1);
        assert_eq!(parsed[0].pipeline.len(), 1);
        assert_eq!(parsed[0].pipeline[0].words[3], input);
    }

    #[test]
    fn continued_text_preserves_multibyte_data() {
        let page = line_page("école\nnext", &json!({"raw": true}), 1).expect("first page");
        assert_eq!(page["content"], "é");
        assert_eq!(page["next_offset"], 1);
        assert_eq!(page["next_line_byte_offset"], 2);
        let tail = line_page(
            "école\nnext",
            &json!({"raw": true, "line_byte_offset": 2}),
            100,
        )
        .expect("tail");
        assert_eq!(tail["content"], "cole\nnext");
        assert_eq!(tail["total_lines"], 2);
    }
}
