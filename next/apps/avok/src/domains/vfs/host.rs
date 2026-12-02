//! Drive the synchronous, CPU-bound shell on the blocking pool. Its only
//! access to async application work is the request channel drained by the
//! original task, preserving Laravel's request and transaction context.

use std::time::Instant;

use crate::domains::runtime::tools::{Invocation as ToolInvocation, ParkedShell, RegistryCall};
use laravel::crypt::Encrypter;
use opencompany_ai::{ToolCall, ToolDefinition};
use serde_json::json;
use sha2::{Digest, Sha256};
use tokio::sync::{mpsc, oneshot};
use vfs_shell::{
    ChangeDetail, Content, CursorBinding, CursorPayload, Entry, Execution, ExecutionMode,
    ExecutionOptions, FileKind, Filesystem, IntendedChange, ItemOutcome, Limits, ListPage,
    LiteralSearch, Mutation, MutationResult, PageLimits, ReadPage, Session, ShellError,
    WriteAuthorization,
};

use super::{
    Binding,
    audit::Audit,
    mounts::{MountRegistry, ReadChunk, Write, entry, not_found, not_readable, not_writable},
};

type Reply<T> = oneshot::Sender<Result<T, ShellError>>;

/// Typed requests from the shell. Virtual paths and output limits are supplied
/// by the executor. The async side alone owns the scoped actor and services.
enum Request {
    Check(Reply<()>),
    Invoke(ToolCall, Reply<serde_json::Value>),
    Write(String, Write, Option<String>, Reply<Applied>),
    Stat(String, Reply<Entry>),
    List(String, usize, Reply<Vec<Entry>>),
    Read(String, usize, Reply<Content>),
    Search(String, LiteralSearch, Reply<Vec<Entry>>),
    Page(
        String,
        PageLimits,
        Option<serde_json::Value>,
        Reply<Option<ReadChunk>>,
    ),
}

/// Sync Filesystem adapter. Closing either end wakes the other and makes
/// cancelled tools stop at their next filesystem or budget checkpoint.
struct Bridge {
    requests: mpsc::Sender<Request>,
    encrypter: Encrypter,
    workspace: String,
    agent: String,
    cursor_scope: String,
    writable: bool,
    item_key: Option<String>,
    previews: Vec<IntendedChange>,
}

impl Bridge {
    fn call<T>(&self, request: impl FnOnce(Reply<T>) -> Request) -> Result<T, ShellError> {
        let closed = || {
            ShellError::new(
                "internal_error",
                "VFS execution was interrupted.",
                json!([]),
            )
        };
        let (send, receive) = oneshot::channel();
        self.requests
            .blocking_send(request(send))
            .map_err(|_| closed())?;
        receive.blocking_recv().map_err(|_| closed())?
    }
}

impl Filesystem for Bridge {
    fn literal_candidates(&mut self, path: &str, search: LiteralSearch) -> Vec<Entry> {
        self.call(|reply| Request::Search(path.to_owned(), search, reply))
            .unwrap_or_default()
    }

    fn begin_execution(&mut self, _: ExecutionMode) -> Result<(), ShellError> {
        Ok(())
    }

    fn intended_changes(&mut self) -> Result<Vec<IntendedChange>, ShellError> {
        Ok(std::mem::take(&mut self.previews))
    }

    fn assert_bound_workspace(&mut self) -> Result<(), ShellError> {
        self.call(Request::Check)
    }

    fn stat(&mut self, path: &str) -> Result<Entry, ShellError> {
        self.call(|reply| Request::Stat(path.to_owned(), reply))
    }

    fn check_directory(&mut self, path: &str) -> Result<(), ShellError> {
        if self.stat(path)?.kind != FileKind::Directory {
            return Err(not_readable(path));
        }
        Ok(())
    }

    fn list_bounded(
        &mut self,
        path: &str,
        max_entries: usize,
        max_scanned: usize,
    ) -> Result<Vec<Entry>, ShellError> {
        self.call(|reply| Request::List(path.to_owned(), max_entries.min(max_scanned), reply))
    }

    fn list_page(
        &mut self,
        path: &str,
        limits: PageLimits,
        cursor: Option<&str>,
    ) -> Result<ListPage, ShellError> {
        let scope = self.cursor_scope.clone();
        let binding = CursorBinding {
            path,
            adapter: "avok-mount-list-v1",
            scope: &scope,
        };
        let seen_before = if let Some(cursor) = cursor {
            let payload = self.open_cursor(cursor)?;
            let (_, offset) = payload.bind(&binding)?;
            usize::try_from(offset).map_err(|_| bad_cursor())?
        } else {
            0
        };
        let through = seen_before.saturating_add(limits.entries);
        if through > 10_000 {
            return Err(ShellError::invalid(
                "Narrow the path to continue this listing.",
            ));
        }
        let mut entries =
            self.call(|reply| Request::List(path.to_owned(), through.saturating_add(1), reply))?;
        let next_cursor = if entries.len() > through {
            entries.truncate(through);
            let payload = CursorPayload::new(&binding, json!({}), through as u64)?;
            Some(self.seal_cursor(&payload)?)
        } else {
            None
        };
        Ok(ListPage {
            entries: entries.into_iter().skip(seen_before).collect(),
            next_cursor,
            seen_before,
        })
    }

    fn read_content(&mut self, path: &str, ceiling: usize) -> Result<Content, ShellError> {
        self.call(|reply| Request::Read(path.to_owned(), ceiling, reply))
    }

    fn read_page(
        &mut self,
        path: &str,
        limits: PageLimits,
        cursor: Option<&str>,
    ) -> Result<ReadPage, ShellError> {
        let scope = self.cursor_scope.clone();
        let binding = CursorBinding {
            path,
            adapter: "avok-mount-read-v1",
            scope: &scope,
        };
        let (state, seen_before) = if let Some(cursor) = cursor {
            let payload = self.open_cursor(cursor)?;
            let (state, seen) = payload.bind(&binding)?;
            (
                Some(state.clone()),
                usize::try_from(seen).map_err(|_| bad_cursor())?,
            )
        } else {
            (None, 0)
        };
        if let Some(page) =
            self.call(|reply| Request::Page(path.to_owned(), limits, state, reply))?
        {
            let has_more = page.next.is_some();
            let cursor = page
                .next
                .or(page.poll)
                .map(|next| {
                    let payload = CursorPayload::new(
                        &binding,
                        next,
                        seen_before.saturating_add(page.returned) as u64,
                    )?;
                    self.seal_cursor(&payload)
                })
                .transpose()?;
            return Ok(ReadPage {
                bytes: page.bytes,
                next_cursor: if has_more { cursor.clone() } else { None },
                poll_cursor: if has_more { None } else { cursor },
                seen_before,
                returned: page.returned,
                total_bytes: None,
                clipped: false,
            });
        }
        if cursor.is_some() {
            return Err(bad_cursor());
        }
        let mut bytes = self.read_content(path, limits.content)?.bytes;
        let length = bytes.len();
        bytes.truncate(limits.bytes);
        Ok(ReadPage {
            bytes,
            next_cursor: None,
            poll_cursor: None,
            seen_before: 0,
            returned: 1,
            total_bytes: Some(length),
            clipped: length > limits.bytes,
        })
    }

    fn shell_identity(&self) -> Option<(&str, &str)> {
        Some((&self.workspace, &self.agent))
    }

    fn open_cursor(&mut self, cursor: &str) -> Result<CursorPayload, ShellError> {
        if cursor.len() > 64 * 1024 {
            return Err(bad_cursor());
        }
        let plain = self
            .encrypter
            .decrypt_string(cursor)
            .map_err(|_| bad_cursor())?;
        let value: serde_json::Value = serde_json::from_str(&plain).map_err(|_| bad_cursor())?;
        if value["scope_guard"].as_str() != Some(&self.cursor_scope) {
            return Err(bad_cursor());
        }
        CursorPayload::decode(value["cursor"].clone())
    }

    fn seal_cursor(&mut self, payload: &CursorPayload) -> Result<String, ShellError> {
        self.encrypter
            .encrypt_string(
                &json!({"scope_guard": self.cursor_scope, "cursor": payload}).to_string(),
            )
            .map_err(|_| ShellError::invalid("Could not issue a VFS cursor."))
    }

    fn authorize_write(&mut self, request: WriteAuthorization<'_>) -> Result<(), ShellError> {
        if self.writable {
            Ok(())
        } else {
            Err(not_writable(request.path))
        }
    }

    fn set_item_key(&mut self, key: Option<&str>) {
        self.item_key = key.map(str::to_owned);
    }

    fn overwrite(
        &mut self,
        path: &str,
        bytes: &[u8],
        version: Option<&str>,
    ) -> Result<(), ShellError> {
        self.write(
            path,
            Write::Overwrite {
                bytes: bytes.to_vec(),
                version: version.map(str::to_owned),
            },
        )
        .map(|_| ())
    }

    fn patch_text(
        &mut self,
        path: &str,
        patch: &str,
        version: Option<&str>,
    ) -> Result<(), ShellError> {
        self.write(
            path,
            Write::Patch {
                source: patch.to_owned(),
                version: version.map(str::to_owned),
            },
        )
        .map(|_| ())
    }

    fn mutate(&mut self, operation: Mutation<'_>) -> Result<MutationResult, ShellError> {
        let (path, write) = match operation {
            Mutation::Directory(path) => (path, Write::Directory),
            Mutation::Create(path) => (path, Write::Create),
            Mutation::Touch(path) => (path, Write::Touch),
            Mutation::Truncate(path) => (path, Write::Truncate),
            Mutation::Remove { path, recursive } => (path, Write::Remove { recursive }),
            Mutation::Copy {
                source,
                destination,
            } => (
                destination,
                Write::Copy {
                    source: source.to_owned(),
                },
            ),
            Mutation::Move {
                source,
                destination,
                replace,
            } => (
                source,
                Write::Move {
                    destination: destination.to_owned(),
                    replace,
                },
            ),
        };
        self.write(path, write)
    }
}

impl Bridge {
    fn write(&mut self, path: &str, operation: Write) -> Result<MutationResult, ShellError> {
        if !self.writable {
            return Err(not_writable(path));
        }
        let applied = self.call(|reply| {
            Request::Write(path.to_owned(), operation, self.item_key.clone(), reply)
        })?;
        self.previews.extend(applied.preview);
        Ok(applied.result)
    }
}

pub(super) struct Applied {
    result: MutationResult,
    pub output: serde_json::Value,
    preview: Option<IntendedChange>,
}

fn bad_cursor() -> ShellError {
    ShellError::new(
        "invalid_request",
        "cursor is invalid, expired, or belongs to another listing.",
        json!({"field": "cursor"}),
    )
}

/// Pure invocation inputs. Session and command source stay local to the shell
/// task; arbitrary text is never included in the operation log.
pub(super) struct Invocation {
    pub command: String,
    pub session: Session,
    pub limits: Limits,
    pub cursor: Option<String>,
    pub mode: ExecutionMode,
    pub commands: Vec<ToolDefinition>,
}

/// Drain the shell's operations under the run identity. Recheck the binding
/// before each request and return every read through the audit facade.
pub(super) async fn execute(
    actor: &Binding<'_>,
    registry: &MountRegistry,
    encryption: Encrypter,
    input: Invocation,
    audit: &mut Audit,
    events: crate::domains::events::EventLog,
    tools: &RegistryCall<'_>,
) -> laravel::Result<(Session, Result<Execution, ShellError>)> {
    let (requests, mut receiver) = mpsc::channel(1);
    let cursor_scope = hex::encode(Sha256::digest(
        json!([actor.scope().id(), actor.agent, actor.represented()]).to_string(),
    ));
    let mode = input.mode;
    let action = vfs_shell::write_action(&input.command);
    let standalone = standalone_command(&input.command);
    let mut bridge = Bridge {
        requests,
        encrypter: encryption,
        workspace: actor.scope().id().to_string(),
        agent: actor.agent.to_owned(),
        cursor_scope,
        writable: action.is_some(),
        item_key: None,
        previews: Vec::new(),
    };
    let deadline = tokio::time::Instant::now() + input.limits.wall_time;
    let mut shell = tokio::task::spawn_blocking(move || {
        let mut session = input.session;
        let result = (|| {
            let tools: Vec<_> = input
                .commands
                .into_iter()
                .map(|definition| BinCommand {
                    definition,
                    requests: bridge.requests.clone(),
                })
                .collect();
            let mut registry = vfs_shell::CommandRegistry::default();
            for tool in &tools {
                registry.register(
                    &tool.definition.name,
                    vfs_shell::CommandHelp {
                        summary: tool.definition.description.clone(),
                        usage: format!("{} --json -", tool.definition.name),
                        markdown: super::catalog::command_help(&tool.definition),
                    },
                    tool,
                )?;
            }
            vfs_shell::execute_with_options(
                &mut bridge,
                &input.command,
                &mut session,
                input.limits,
                &registry,
                ExecutionOptions {
                    mode: input.mode,
                    cursor: input.cursor.as_deref(),
                    ..Default::default()
                },
            )
        })();
        (session, result)
    });
    let mut run = Run {
        actor,
        registry,
        audit,
        events,
        tools,
        deadline,
        mode,
        action,
        standalone,
        tool_index: 0,
        change_set_id: laravel::str::Uuid::new_v4(),
        mutations: Vec::new(),
        write_failure: None,
    };
    Box::pin(run.dispatch(&mut receiver, &mut shell)).await
}

type ShellOutcome = (Session, Result<Execution, ShellError>);

/// The private view, buffered audit and shell result all share this lifetime.
struct Run<'a, 'binding> {
    actor: &'a Binding<'binding>,
    registry: &'a MountRegistry,
    audit: &'a mut Audit,
    events: crate::domains::events::EventLog,
    tools: &'a RegistryCall<'a>,
    deadline: tokio::time::Instant,
    mode: ExecutionMode,
    action: Option<&'static str>,
    standalone: Option<String>,
    tool_index: i32,
    change_set_id: laravel::str::Uuid,
    mutations: Vec<crate::domains::events::EventEnvelope>,
    write_failure: Option<ShellError>,
}

impl Run<'_, '_> {
    /// Drain requests without a workspace write lock. Only publication
    /// after the shell has finished may take that lock.
    async fn dispatch(
        &mut self,
        receiver: &mut mpsc::Receiver<Request>,
        shell: &mut tokio::task::JoinHandle<ShellOutcome>,
    ) -> laravel::Result<ShellOutcome> {
        while let Some(request) = receiver.recv().await {
            Box::pin(self.request(request)).await?;
        }
        let (session, result) = shell
            .await
            .map_err(|_| laravel::Error::msg("VFS shell task failed."))?;
        self.finish(session, result).await
    }

    async fn request(&mut self, request: Request) -> laravel::Result<()> {
        let Self {
            actor,
            registry,
            audit,
            tools,
            deadline,
            mode,
            action,
            standalone,
            tool_index,
            change_set_id,
            mutations,
            write_failure,
            ..
        } = self;
        let (deadline, mode, action) = (*deadline, *mode, *action);
        let start = Instant::now();
        let binding = actor.check();
        match request {
            Request::Check(reply) => {
                let _ = reply.send(binding);
            }
            Request::Invoke(mut call, reply) => {
                let can_park = standalone.as_deref() == Some(call.name.as_str());
                let result = if let Err(error) = binding {
                    Err(error)
                } else if mode == ExecutionMode::DryRun {
                    Err(ShellError::unsupported(
                        "Registered tools cannot be invoked in a preview.",
                    ))
                } else if !can_park && !tools.read_only(&call.name) {
                    let error = ShellError::unsupported(
                        "This registered tool has no shell staging adapter.",
                    );
                    write_failure.get_or_insert_with(|| error.clone());
                    Err(error)
                } else if action.is_some() && call.name.starts_with("vfs_") {
                    Err(ShellError::unsupported(
                        "Use shell reads to access the staged workspace view.",
                    ))
                } else {
                    *tool_index += 1;
                    match tokio::time::timeout_at(
                        deadline,
                        tools.invoke(*tool_index, &mut call, can_park),
                    )
                    .await
                    {
                        Ok(Ok(ToolInvocation::Result(result))) if !result.is_error => {
                            Ok(result.output)
                        }
                        Ok(Ok(ToolInvocation::Result(_))) => Err(ShellError::new(
                            "tool_failed",
                            "The registered tool rejected the call.",
                            json!({"tool": call.name}),
                        )),
                        Ok(Ok(ToolInvocation::Parked(id))) => {
                            return Err(laravel::Error::new(422, ParkedShell(id)));
                        }
                        Ok(Ok(ToolInvocation::Inactive)) => {
                            return Err(laravel::Error::msg("VFS run ownership was lost."));
                        }
                        Ok(Err(error)) => return Err(error),
                        Err(_) => {
                            return Err(laravel::Error::msg(
                                "Registered tool exceeded the VFS deadline.",
                            ));
                        }
                    }
                };
                let _ = reply.send(result);
            }
            Request::Write(path, operation, item_key, reply) => {
                let op = operation.operation();
                let operation_class = operation.action_class();
                let result = if let Err(error) = binding {
                    Err(error)
                } else if let Some(class) = action {
                    if matches!(operation, Write::Remove { .. }) && class == "reversible_edit" {
                        Err(not_writable(&path))
                    } else {
                        bounded(deadline, async {
                            let input = WriteInput {
                                path: &path,
                                operation: &operation,
                                mode,
                                class: operation_class,
                                item_key,
                                audit_key: None,
                                change_set_id: Some(*change_set_id),
                            };
                            match path.split('/').nth(1) {
                                Some("docs") => {
                                    let (applied, event) = prepare_write(actor, registry, input)
                                        .await
                                        .map_err(|error| super::mounts::domain_error(&path, error))?;
                                    mutations.extend(event);
                                    Ok(applied)
                                }
                                Some(mount @ ("tables" | "lists")) => Err(ShellError::new(
                                    "not_staged",
                                    format!("Shell writes to /{mount} are not yet staged. Use the {} tools directly.",
                                        if mount == "tables" { "table" } else { "list" }),
                                    json!({"path": path}),
                                )),
                                _ => Err(not_writable(&path)),
                            }
                        })
                        .await
                    }
                } else {
                    Err(not_writable(&path))
                };
                let result = match result {
                    Ok(applied) => Ok(applied),
                    Err(error) => {
                        audit.failure(actor, op, &path, start, Some(operation_class), &error)?;
                        // A shell conditional may handle the error for control
                        // flow. It cannot authorize publication of a partial set.
                        write_failure.get_or_insert_with(|| error.clone());
                        Err(error)
                    }
                };
                let _ = reply.send(result);
            }
            Request::Stat(path, reply) => {
                let result = match binding {
                    Ok(()) => bounded(deadline, stat(actor, registry, &path)).await,
                    Err(error) => Err(error),
                };
                audit.record(actor, "stat", &path, start, result.as_ref().map(Some))?;
                let _ = reply.send(result);
            }
            Request::List(path, limit, reply) => {
                let result = match binding {
                    Ok(()) => bounded(deadline, list(actor, registry, &path, limit)).await,
                    Err(error) => Err(error),
                };
                audit.record(actor, "list", &path, start, result.as_ref().map(|_| None))?;
                let _ = reply.send(result);
            }
            Request::Page(path, limits, state, reply) => {
                let result = match binding {
                    Ok(()) => {
                        bounded(deadline, async {
                            if path == "/README.md" {
                                return Ok(None);
                            }
                            let (mount, relative) = registry.resolve(&path)?;
                            mount.page(actor, &path, relative, limits, state).await
                        })
                        .await
                    }
                    Err(error) => Err(error),
                };
                if !matches!(&result, Ok(None)) {
                    audit.record(actor, "read", &path, start, result.as_ref().map(|_| None))?;
                }
                let _ = reply.send(result);
            }
            Request::Read(path, ceiling, reply) => {
                let result = match binding {
                    Ok(()) => bounded(deadline, read(actor, registry, &path, ceiling)).await,
                    Err(error) => Err(error),
                };
                audit.record(actor, "read", &path, start, result.as_ref().map(|_| None))?;
                let _ = reply.send(result);
            }
            Request::Search(path, search, reply) => {
                let result = match binding {
                    Ok(()) => {
                        bounded(deadline, registry.literal_candidates(actor, &path, search)).await
                    }
                    Err(error) => Err(error),
                };
                audit.record(actor, "search", &path, start, result.as_ref().map(|_| None))?;
                let _ = reply.send(result);
            }
        }
        Ok(())
    }

    /// Compare document bases, publish drafts and append the buffered audit
    /// under one workspace write lock after shell execution.
    async fn finish(
        &mut self,
        mut session: Session,
        mut result: Result<Execution, ShellError>,
    ) -> laravel::Result<ShellOutcome> {
        let actor = self.actor;
        let mode = self.mode;
        let action = self.action;
        let events = self.events;
        if mode == ExecutionMode::Apply {
            let shell_completed = result.is_ok();
            if shell_completed {
                if let Some(error) = self.write_failure.take() {
                    result = Err(aborted(result, error));
                } else if !self.mutations.is_empty() {
                    let change_set_id = self.change_set_id;
                    let drafts = std::mem::take(&mut *actor.drafts.lock().await);
                    let mutations = std::mem::take(&mut self.mutations);
                    let count = mutations.len();
                    let publication = actor
                        .scope()
                        .serialize(async || {
                            if !actor.context.checkpoint().await? {
                                return Err(laravel::Error::msg("VFS run ownership was lost."));
                            }
                            actor.recheck_domain_tools().await?;
                            let docs = crate::domains::docs::Documents::for_agent(
                                actor.scope(),
                                actor.agent,
                                actor.represented(),
                            )
                            .await?
                            .for_run(actor.context.run.id, actor.causality());
                            Box::pin(drafts.publish(&docs)).await?;
                            for event in mutations {
                                events.append_current(actor.scope(), event).await?;
                            }
                            events
                                .append_current(
                                    actor.scope(),
                                    super::audit::change_set(actor, change_set_id, count)?,
                                )
                                .await?;
                            Ok(())
                        })
                        .await;
                    if let Err(error) = publication {
                        let failure = super::mounts::domain_error("/docs", error);
                        self.audit.failure(
                            actor,
                            "commit",
                            "/docs",
                            Instant::now(),
                            action,
                            &failure,
                        )?;
                        result = Err(aborted(result, failure));
                    }
                }
            }
            // Batch receipts created by the interpreter describe staged work. A
            // rolled-back tool must never return a receipt eligible for resumption.
            if let Err(error) = &mut result {
                invalidate_receipts(error);
                if shell_completed {
                    session.last_status = 1;
                }
            }
        }
        Ok((session, result))
    }
}

/// Preserve useful shell output while attributing the result to publication.
fn aborted(result: Result<Execution, ShellError>, mut error: ShellError) -> ShellError {
    if !error.context.is_object() {
        error.context = json!({});
    }
    if let Ok(execution) = result {
        error.context["stdout"] = json!(execution.stdout);
        error.context["stderr"] = json!(execution.stderr);
        error.context["receipts"] = json!(execution.receipts);
    }
    error
}

/// Report any tentative item as rolled back without erasing its original error.
fn invalidate_receipts(error: &mut ShellError) {
    if let Some(receipts) = error
        .context
        .get_mut("receipts")
        .and_then(serde_json::Value::as_array_mut)
    {
        for receipt in receipts {
            if receipt["status"] == json!("ok") {
                *receipt = json!(vfs_shell::ItemReceipt {
                    key: receipt["key"].as_str().unwrap_or_default().into(),
                    mode: ExecutionMode::Apply,
                    outcome: ItemOutcome::Failed,
                    error_code: Some("change_set_aborted".into()),
                });
            }
        }
    }
}

async fn bounded<T>(
    deadline: tokio::time::Instant,
    work: impl Future<Output = Result<T, ShellError>>,
) -> Result<T, ShellError> {
    tokio::time::timeout_at(deadline, work)
        .await
        .map_err(|_| ShellError::invalid("VFS execution exceeded its time budget."))?
}

pub(super) async fn stat(
    actor: &Binding<'_>,
    registry: &MountRegistry,
    path: &str,
) -> Result<Entry, ShellError> {
    if path == "/" {
        return Ok(entry(path, FileKind::Directory));
    }
    if path == "/README.md" {
        return Ok(entry(path, FileKind::File));
    }
    let (mount, relative) = registry.resolve(path)?;
    mount.stat(actor, path, relative).await
}

pub(super) async fn list(
    actor: &Binding<'_>,
    registry: &MountRegistry,
    path: &str,
    limit: usize,
) -> Result<Vec<Entry>, ShellError> {
    if path == "/" {
        return Ok(std::iter::once(entry("/README.md", FileKind::File))
            .chain(registry.roots())
            .take(limit)
            .collect());
    }
    let (mount, relative) = registry.resolve(path)?;
    mount.list(actor, path, relative, limit).await
}

pub(super) async fn read(
    actor: &Binding<'_>,
    registry: &MountRegistry,
    path: &str,
    ceiling: usize,
) -> Result<Content, ShellError> {
    if path == "/README.md" {
        let guide = vfs_shell::reference()?
            .guide
            .get("readme")
            .ok_or_else(|| not_found(path))?;
        return super::mounts::content(path, guide.as_bytes().to_vec(), None, ceiling);
    }
    let (mount, relative) = registry.resolve(path)?;
    mount.read(actor, path, relative, ceiling).await
}

/// Commit an operation and its audit together. A failed operation returns an
/// error through the transaction so nested domain writes are rolled back.
#[allow(clippy::too_many_arguments)]
pub(super) async fn apply_write(
    actor: &Binding<'_>,
    registry: &MountRegistry,
    events: crate::domains::events::EventLog,
    path: &str,
    operation: &Write,
    mode: ExecutionMode,
    class: &str,
    item_key: Option<String>,
    audit_key: Option<String>,
) -> laravel::Result<Applied> {
    apply_single(
        actor,
        registry,
        events,
        WriteInput {
            path,
            operation,
            mode,
            class,
            item_key,
            audit_key,
            change_set_id: None,
        },
    )
    .await
}

struct WriteInput<'a> {
    path: &'a str,
    operation: &'a Write,
    mode: ExecutionMode,
    class: &'a str,
    item_key: Option<String>,
    audit_key: Option<String>,
    change_set_id: Option<laravel::str::Uuid>,
}

/// A direct tool call commits its one operation and audit together.
async fn apply_single(
    actor: &Binding<'_>,
    registry: &MountRegistry,
    events: crate::domains::events::EventLog,
    input: WriteInput<'_>,
) -> laravel::Result<Applied> {
    actor
        .scope()
        .serialize(async || {
            if input.mode == ExecutionMode::Apply && !actor.context.checkpoint().await? {
                return Err(laravel::Error::msg("VFS run ownership was lost."));
            }
            let (applied, event) = Box::pin(prepare_write(actor, registry, input)).await?;
            if let Some(event) = event {
                events.append_current(actor.scope(), event).await?;
            }
            Ok(applied)
        })
        .await
}

/// Obtain the same preview and audit evidence for a draft or direct write.
async fn prepare_write(
    actor: &Binding<'_>,
    registry: &MountRegistry,
    input: WriteInput<'_>,
) -> laravel::Result<(Applied, Option<crate::domains::events::EventEnvelope>)> {
    let WriteInput {
        path,
        operation,
        mode,
        class,
        item_key,
        audit_key,
        change_set_id,
    } = input;
    let start = Instant::now();
    let (mount, relative) = registry.resolve(path).map_err(shell_abort)?;
    let before = mount.stat(actor, path, relative).await.ok();
    let old = if mode == ExecutionMode::DryRun
        && before
            .as_ref()
            .is_some_and(|entry| entry.kind == FileKind::File)
    {
        mount
            .read(actor, path, relative, 4096)
            .await
            .ok()
            .map(|content| content.bytes)
    } else {
        None
    };

    let changed = mount
        .write(actor, path, relative, operation)
        .await
        .map_err(shell_abort)?;
    let preview = if mode == ExecutionMode::DryRun && changed.status != "unchanged" {
        let after = if changed.entry.kind == FileKind::File && changed.status != "trashed" {
            let after_path = changed
                .entry
                .canonical_path
                .as_deref()
                .unwrap_or(&changed.entry.path);
            match registry.resolve(after_path) {
                Ok((mount, relative)) => mount
                    .read(actor, after_path, relative, 4096)
                    .await
                    .ok()
                    .map(|content| content.bytes),
                Err(_) => None,
            }
        } else {
            None
        };
        let description = match (&old, &after) {
            (None, None) => format!("{} {}", changed.status, changed.entry.path),
            (old, after) => {
                let old = old.as_deref().unwrap_or_default();
                let after = after.as_deref().unwrap_or_default();
                match vfs_shell::LineDiff::new(old, after, Default::default()) {
                    Ok(diff) => {
                        String::from_utf8_lossy(&diff.unified(path, &changed.entry.path, 3))
                            .into_owned()
                    }
                    Err(_) => format!("{} {}", changed.status, changed.entry.path),
                }
            }
        };

        Some(IntendedChange {
            path: changed.entry.path.clone(),
            operation: operation.operation().into(),
            item_key,
            detail: ChangeDetail::Diff { text: description },
        })
    } else {
        None
    };
    let event = if mode == ExecutionMode::Apply
        && changed.status != "dry_run"
        && (change_set_id.is_none() || changed.status != "unchanged")
    {
        let mut event = super::audit::mutation(
            actor,
            operation.operation(),
            path,
            class,
            start,
            before.as_ref(),
            &changed,
        )?;
        event.idempotency_key = audit_key;
        if let (Some(id), Some(payload)) = (change_set_id, event.payload.as_mut()) {
            payload["change_set_id"] = json!(id);
        }
        Some(event)
    } else {
        None
    };
    let output = json!({
        "status": changed.status, "path": changed.entry.path,
        "canonical_path": changed.entry.canonical_path, "version": changed.entry.version,
    });
    let mut output = output.as_object().cloned().unwrap_or_default();
    if let Some(detail) = changed.detail.as_object() {
        output.extend(detail.clone());
    }
    Ok((
        Applied {
            result: MutationResult {
                status: changed.status.into(),
                path: changed.entry.path,
            },
            preview,
            output: serde_json::Value::Object(output),
        },
        event,
    ))
}

fn shell_abort(error: ShellError) -> laravel::Error {
    laravel::Error::new(422, error)
}

/// App command dispatch sends typed arguments back to the existing tool guard.
/// Stdin and argv are data and cannot affect the trusted runtime slot.
struct BinCommand {
    definition: ToolDefinition,
    requests: mpsc::Sender<Request>,
}

impl vfs_shell::Command for BinCommand {
    fn run(
        &self,
        context: &mut vfs_shell::CommandContext<'_, '_>,
    ) -> Result<vfs_shell::CommandOutput, ShellError> {
        context.checkpoint()?;
        let arguments = bin_arguments(&self.definition, context.argv(), context.stdin())?;
        let (reply, receive) = oneshot::channel();
        let interrupted = || {
            ShellError::new(
                "internal_error",
                "Registered tool execution was interrupted.",
                json!([]),
            )
        };
        self.requests
            .blocking_send(Request::Invoke(
                ToolCall {
                    name: self.definition.name.clone(),
                    arguments,
                    id: String::new(),
                    signature: None,
                },
                reply,
            ))
            .map_err(|_| interrupted())?;
        let output = receive.blocking_recv().map_err(|_| interrupted())??;
        let mut stdout = serde_json::to_vec(&output)
            .map_err(|_| ShellError::invalid("Could not encode tool output."))?;
        stdout.push(b'\n');
        Ok(vfs_shell::CommandOutput {
            stdout,
            ..Default::default()
        })
    }
}

/// Preserve strings exactly, and use the registered schema to decide which
/// flag values are JSON scalars. The tool guard validates the completed object.
fn bin_arguments(
    definition: &ToolDefinition,
    argv: &[String],
    stdin: &[u8],
) -> Result<serde_json::Value, ShellError> {
    if argv == ["--json", "-"] {
        return serde_json::from_slice(stdin)
            .map_err(|_| ShellError::invalid("Expected JSON arguments on stdin."));
    }
    let mut values = serde_json::Map::new();
    let (pairs, remainder) = argv.as_chunks::<2>();
    for pair in pairs {
        let field = pair[0]
            .strip_prefix("--")
            .ok_or_else(|| ShellError::invalid("Expected --name VALUE flags."))?;
        let property = definition.parameters["properties"]
            .get(field)
            .ok_or_else(|| ShellError::invalid("Unknown tool flag. See --help."))?;
        let value = match property["type"].as_str() {
            Some("boolean" | "integer" | "number") => serde_json::from_str(&pair[1])
                .map_err(|_| ShellError::invalid("Expected a JSON scalar for this option."))?,
            Some("string") => json!(pair[1]),
            _ => {
                return Err(ShellError::invalid(
                    "Pass structured options using --json -.",
                ));
            }
        };
        if values.insert(field.into(), value).is_some() {
            return Err(ShellError::invalid("A tool flag was repeated."));
        }
    }
    if !remainder.is_empty() {
        return Err(ShellError::invalid("A tool flag has no value."));
    }
    Ok(serde_json::Value::Object(values))
}

/// Resuming the parent repeats its shell source. Allow a nested approval
/// pause only for one literal command with no other executable effects.
fn standalone_command(source: &str) -> Option<String> {
    let script = vfs_shell::parse_script(source).ok()?;
    let [pipeline] = script.pipelines.as_slice() else {
        return None;
    };
    let [vfs_shell::Stage::Simple(command)] = pipeline.stages.as_slice() else {
        return None;
    };
    let name = command.words.first()?;
    if pipeline.operator.is_some() || !command.redirections.is_empty() {
        return None;
    }
    Some(name.strip_prefix("/bin/").unwrap_or(name).to_owned())
}

#[cfg(test)]
mod tests {
    use super::standalone_command;

    #[test]
    fn only_a_single_effect_free_prefix_can_pause() {
        assert_eq!(
            standalone_command("/bin/tool --json -").as_deref(),
            Some("tool")
        );
        for compound in [
            "tool | cat",
            "cd /docs && tool",
            "tool > /docs/out",
            "tool; pwd",
        ] {
            assert!(standalone_command(compound).is_none());
        }
        assert_ne!(standalone_command("xargs tool").as_deref(), Some("tool"));
    }
}
