//! Model-facing shell tool. Descriptors come from the recorded PHP reference,
//! and invocation shares runtime tool validation, policy and claim handling.

use std::{sync::Arc, time::Instant};

use async_trait::async_trait;
use laravel::crypt::Encrypter;
use opencompany_ai::ToolDefinition;
use opencompany_authz::policy::ActionClass;
use serde_json::{Value, json};
use vfs_shell::{Execution, ExecutionMode, Limits, Session, ShellError};

use crate::{
    domains::{
        events::EventLog,
        runtime::tools::{
            ComposedPolicy, GateNotice, ParkedTool, RegistryCall, Tool, ToolContext, ToolRegistry,
            ToolSource, ToolSpec,
        },
    },
    models::{
        runtime::{self, RuntimeApproval},
        vfs as store,
    },
};

use super::{
    Binding,
    audit::Audit,
    change_set::{ChangeSet, Publication},
    docs::DocsMount,
    host,
    mounts::{MountRegistry, domain_error},
};

/// Register the workspace VFS through the same gate as other runtime tools.
pub fn register_tools(
    registry: &mut ToolRegistry,
    events: EventLog,
    encryption: Encrypter,
) -> laravel::Result<()> {
    let descriptor = &vfs_shell::reference()
        .map_err(|error| laravel::Error::msg(error.message))?
        .tools["vfs_exec"];
    let mut schema = descriptor["schema"].clone();
    schema["properties"]["dry_run"] =
        json!({"type": "boolean", "description": "Preview changes without committing them."});
    let description = descriptor["description"]
        .as_str()
        .ok_or_else(|| laravel::Error::msg("Missing shell description."))?;
    let mounts = data_mounts()?;
    super::direct::register(registry, &mounts, events, &encryption)?;
    super::php_tools::register(registry, events)?;
    registry.register(Arc::new(ShellTool {
        events,
        encryption,
        mounts,
        definition: ToolDefinition {
            name: "vfs_exec".into(),
            description: description.into(),
            parameters: schema,
        },
    }))
}

/// Mount every kind of company data. Runs and the agent's settings page share
/// this registry, so the page cannot list a path that a run does not have.
pub(super) fn data_mounts() -> laravel::Result<MountRegistry> {
    let mut mounts = MountRegistry::default();
    mounts
        .register("/docs", DocsMount)
        .map_err(|error| laravel::Error::msg(error.message))?;
    mounts
        .register("/channels", super::channels::ChannelsMount)
        .map_err(|error| laravel::Error::msg(error.message))?;
    for (prefix, home) in [("/agents", false), ("/me", true)] {
        mounts
            .register(prefix, super::agents::AgentsMount { home })
            .map_err(|error| laravel::Error::msg(error.message))?;
    }
    mounts
        .register("/tables", super::tables::TablesMount)
        .map_err(|error| laravel::Error::msg(error.message))?;
    mounts
        .register("/lists", super::lists::ListsMount)
        .map_err(|error| laravel::Error::msg(error.message))?;
    mounts
        .register("/files", super::files::FilesMount)
        .map_err(|error| laravel::Error::msg(error.message))?;
    mounts
        .register("/tasks", super::tasks::TasksMount)
        .map_err(|error| laravel::Error::msg(error.message))?;
    mounts
        .register("/routines", super::routines::RoutinesMount)
        .map_err(|error| laravel::Error::msg(error.message))?;
    for (path, pending) in [("/approvals", false), ("/me/pending", true)] {
        mounts
            .register(path, super::approvals::ApprovalsMount { pending })
            .map_err(|error| laravel::Error::msg(error.message))?;
    }
    // The change feed can stat every data mount. Register it last to keep
    // the registry it captures free of references back to the feed itself.
    let workspace = super::workspace::WorkspaceMount(mounts.clone());
    mounts
        .register("/workspace", workspace)
        .map_err(|error| laravel::Error::msg(error.message))?;
    Ok(mounts)
}

struct ShellTool {
    events: EventLog,
    encryption: Encrypter,
    mounts: MountRegistry,
    definition: ToolDefinition,
}

#[async_trait]
impl Tool for ShellTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            definition: self.definition.clone(),
            action_class: ActionClass::Read,
            source: ToolSource::BuiltIn,
            model_visible: true,
            definition_revision: None,
        }
    }

    fn composed_policy(&self, arguments: &Value) -> Option<ComposedPolicy> {
        let class = match vfs_shell::write_action(arguments["command"].as_str()?)? {
            "delete" => ActionClass::Delete,
            "structural" => ActionClass::Structural,
            "governance" => ActionClass::Governance,
            _ => ActionClass::ReversibleEdit,
        };
        Some(ComposedPolicy {
            name: "vfs_write",
            class,
            preview: arguments["dry_run"].as_bool() == Some(true),
        })
    }

    fn stages_approval(&self, arguments: &Value) -> bool {
        self.composed_policy(arguments)
            .is_some_and(|policy| !policy.preview)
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
        let start = Instant::now();
        let command = args["command"].as_str().unwrap_or_default().trim();
        if command.is_empty() {
            return Ok(failure(ShellError::invalid(
                "command is required, e.g. \"ls /\".",
            )));
        }
        // A shell preview mutates its own private view and discards it. It
        // cannot borrow a Code Mode journal that a later callback may publish.
        if context.staged_vfs.is_some() && args["dry_run"] == true {
            return Ok(failure(ShellError::unsupported(
                "Shell previews require the standalone VFS tool.",
            )));
        }
        let actor = Binding::new(
            context,
            self.events,
            vfs_shell::write_action(command).is_some(),
        )
        .map_err(|error| laravel::Error::msg(error.message))?;
        if let Some(approval) = call.approved_change_set().await? {
            let ciphertext = approval
                .change_set()
                .and_then(|set| set["ciphertext"].as_str())
                .ok_or_else(|| laravel::Error::msg("Missing approved VFS journal."))?;
            let frozen: FrozenShell =
                serde_json::from_str(&self.encryption.decrypt_string(ciphertext)?)?;
            if approval.change_set().and_then(|set| set["id"].as_str())
                != Some(frozen.changes.id.to_string().as_str())
            {
                return Err(laravel::Error::msg(
                    "Approved VFS journal does not match the card.",
                ));
            }
            return self
                .publish_shell(&actor, &call, frozen, Some(approval))
                .await;
        }
        let definitions = call.discover().await?;
        let executable: Vec<_> = definitions
            .iter()
            .filter(|definition| {
                context.staged_vfs.is_none()
                    && definition.name != "vfs_exec"
                    && !definition.name.starts_with("code_")
                    && !super::data_commands::NAMES.contains(&definition.name.as_str())
                    && vfs_shell::reference()
                        .is_ok_and(|reference| reference.resolve(&definition.name).is_none())
            })
            .cloned()
            .collect();
        let mut mounts = self.mounts.clone();
        mounts
            .register(
                "/tools",
                super::catalog::CatalogMount::tools(&definitions)
                    .map_err(|error| laravel::Error::msg(error.message))?,
            )
            .map_err(|error| laravel::Error::msg(error.message))?;
        mounts
            .register(
                "/bin",
                super::catalog::CatalogMount::bin(&executable)
                    .map_err(|error| laravel::Error::msg(error.message))?,
            )
            .map_err(|error| laravel::Error::msg(error.message))?;
        // Script shell capabilities share the VFS view but never read or save
        // the conversational shell session.
        let stored = if context.staged_vfs.is_none() {
            store::session(actor.scope(), context.run.id, actor.agent).await?
        } else {
            None
        };
        let first = context.staged_vfs.is_none() && stored.is_none();
        let mut session = match stored {
            Some(ciphertext) => {
                let data = self.encryption.decrypt_string(&ciphertext)?;
                serde_json::from_str(&data)?
            }
            None => Session::default(),
        };
        if let Some(cwd) = args["cwd"].as_str().filter(|cwd| !cwd.is_empty()) {
            session.cwd = vfs_shell::normalize_path(cwd, &session.cwd);
        }
        let mode = if args["dry_run"].as_bool().unwrap_or(false) {
            ExecutionMode::DryRun
        } else {
            ExecutionMode::Apply
        };
        let mut audit = Audit::default();
        let mut budget = limits(context, &args);
        if mode == ExecutionMode::DryRun {
            budget.wall_time = std::time::Duration::from_secs(3);
        }
        let input = host::Invocation {
            command: command.to_owned(),
            session,
            limits: budget,
            cursor: args["cursor"].as_str().map(str::to_owned),
            mode,
            commands: executable,
        };
        let host::StagedInvocation {
            session,
            result,
            changes,
        } = host::execute(
            &actor,
            &mounts,
            self.encryption.clone(),
            input,
            &mut audit,
            &call,
        )
        .await?;
        audit.record(
            &actor,
            "vfs_exec",
            &session.cwd,
            start,
            result.as_ref().map(|_| None),
        )?;
        audit.flush(actor.scope(), self.events).await?;
        let primary = command
            .split(|c: char| c.is_whitespace() || "|;&".contains(c))
            .next()
            .unwrap_or_default();
        let reference =
            vfs_shell::reference().map_err(|error| laravel::Error::msg(error.message))?;
        let name = reference.resolve(primary).map(|(name, _)| name);
        let mut output = match result {
            Ok(execution) => {
                let titles = if vfs_shell::write_action(command).is_none() {
                    search_titles(&actor, &mounts, name, &execution).await
                } else {
                    Default::default()
                };
                let mut output = success(
                    execution,
                    args["responseFormat"].as_str() == Some("structured"),
                    name,
                );
                if !titles.is_empty() {
                    output["titles"] = json!(titles);
                }
                output
            }
            Err(error) => failure(error),
        };
        if let Some(name) = name.filter(|_| args["includeCommandSpec"].as_bool() == Some(true)) {
            output["diagnostics"] = json!({"command_spec": reference.command_entry(name)});
        }
        if first {
            output["orientation"] = json!(
                "Run `ls /` to see workspace mounts and `help` for commands. Your working directory persists for this run."
            );
        }
        if let Some(changes) = changes {
            return self
                .publish_shell(
                    &actor,
                    &call,
                    FrozenShell {
                        changes,
                        session,
                        output,
                    },
                    None,
                )
                .await;
        }
        if context.staged_vfs.is_none() && mode == ExecutionMode::Apply {
            self.save_session(&actor, &session).await?;
        }
        Ok(output)
    }
}

/// Private shell state preserved with the staged set. Approval never reparses
/// the source, replays a registered read, or re-resolves a target path.
#[derive(serde::Serialize, serde::Deserialize)]
struct FrozenShell {
    changes: ChangeSet,
    session: Session,
    output: Value,
}

impl ShellTool {
    async fn publish_shell(
        &self,
        actor: &Binding<'_>,
        call: &RegistryCall<'_>,
        frozen: FrozenShell,
        approval: Option<RuntimeApproval>,
    ) -> laravel::Result<Value> {
        let FrozenShell {
            changes,
            mut session,
            mut output,
        } = frozen;
        let id = changes.id;
        let items = changes.items();
        let approval_id = approval.as_ref().map(|row| row.id.clone());
        match Box::pin(changes.publish(
            actor,
            self.events,
            "vfs_exec",
            call.review_required(),
            approval,
        ))
        .await
        {
            Ok(Publication::NeedsApproval(changes)) => {
                let frozen = FrozenShell {
                    changes: *changes,
                    session,
                    output,
                };
                let ciphertext = self
                    .encryption
                    .encrypt_string(&serde_json::to_string(&frozen)?)?;
                let approval = call
                    .park_change_set(json!({
                        "id": id, "items": items, "ciphertext": ciphertext,
                    }))
                    .await?;
                return Err(laravel::Error::new(422, ParkedTool::ChangeSet(approval)));
            }
            Ok(Publication::Applied(receipt)) => {
                output["change_set"] = receipt;
            }
            Err(error) => {
                let error = domain_error("/", error);
                let receipts = runtime::change_set_receipts(&items, "aborted", Some(error.code));
                let mut audit = Audit::default();
                audit.failure(actor, "commit", "/", Instant::now(), None, &error)?;
                audit.flush(actor.scope(), self.events).await?;
                if let Some(approval) = approval_id {
                    actor
                        .scope()
                        .serialize(async || {
                            if !actor.context.checkpoint().await? {
                                return Err(laravel::Error::msg("VFS run ownership was lost."));
                            }
                            let mut row = runtime::find_approval(actor.scope(), &approval)
                                .await?
                                .ok_or_else(|| laravel::abort(404))?;
                            runtime::complete_change_set(actor.scope(), &mut row, receipts.clone())
                                .await
                        })
                        .await?;
                }
                let mut failure = failure(error);
                failure["stdout"] = std::mem::take(&mut output["stdout"]);
                if let Some(receipts) = output.get_mut("receipts") {
                    host::abort_batch_receipts(receipts);
                    failure["receipts"] = std::mem::take(receipts);
                }
                failure["change_set"] = json!({"id": id, "receipts": receipts});
                session.last_status = 1;
                output = failure;
            }
        }
        self.save_session(actor, &session).await?;
        Ok(output)
    }

    async fn save_session(&self, actor: &Binding<'_>, session: &Session) -> laravel::Result<()> {
        let ciphertext = self
            .encryption
            .encrypt_string(&serde_json::to_string(session)?)?;
        actor
            .scope()
            .serialize(async || {
                if !actor.context.checkpoint().await? {
                    return Err(laravel::Error::msg("VFS run ownership was lost."));
                }
                store::save(actor.scope(), actor.context.run.id, actor.agent, ciphertext).await
            })
            .await
    }
}

/// Search keeps PHP's pipeable friendly paths and stdout bytes. Supply the
/// exact stored labels of visible document hits alongside that output so a
/// model can quote a title without guessing capitalization from a slug.
async fn search_titles(
    actor: &Binding<'_>,
    mounts: &MountRegistry,
    command: Option<&str>,
    execution: &Execution,
) -> std::collections::BTreeMap<String, Value> {
    let mut titles = std::collections::BTreeMap::new();
    if !matches!(command, Some("rg" | "grep" | "find")) {
        return titles;
    }
    let mut remaining = 2048_usize;
    // Search result metadata contains authorized canonical paths. For find,
    // a bare output line is itself the path and stat rechecks visibility.
    let mut candidates = std::collections::BTreeSet::new();
    for line in execution.stdout.lines() {
        let path = line.split_once(':').map_or(line, |(path, _)| path);
        if path.starts_with("/docs/") {
            candidates.insert(path);
        }
    }
    for path in candidates.into_iter().take(32) {
        if let Ok(stat) = host::stat(actor, mounts, path).await
            && stat.kind == vfs_shell::FileKind::File
            && let Some(title) = stat.metadata.get("title").and_then(Value::as_str)
        {
            let cost = path.len() + title.len();
            if cost > remaining {
                break;
            }
            remaining -= cost;
            titles.insert(path.to_owned(), json!(title));
        }
    }
    titles
}

fn limits(context: &ToolContext<'_>, args: &Value) -> Limits {
    let read = |key: &str, default, cap| {
        args[key]
            .as_i64()
            .map(|value| value.clamp(1, cap) as usize)
            .unwrap_or(default)
    };
    let defaults = Limits::default();
    Limits {
        max_steps: defaults
            .max_steps
            .min(context.budgets.max_steps as usize * 100),
        max_entries: read("maxEntries", defaults.max_entries, 1000),
        max_depth: args["maxDepth"]
            .as_i64()
            .map_or(defaults.max_depth, |depth| depth.clamp(0, 25) as usize),
        max_files: read("maxFiles", defaults.max_files, 2000),
        max_matches: read("maxMatches", defaults.max_matches, 2000),
        read_bytes: read("maxBytes", defaults.read_bytes, 2_000_000),
        output_bytes: Some(i64::from(context.budgets.max_output_tokens).saturating_mul(4)),
        ..defaults
    }
}

fn success(execution: Execution, structured: bool, command: Option<&str>) -> Value {
    let mut output = json!({
        "ok": execution.ok, "stdout": execution.stdout, "cwd": execution.cwd, "exit_code": execution.exit_code,
    });
    if !execution.stderr.is_empty() {
        output["stderr"] = json!(execution.stderr);
    }
    if let Some(cursor) = execution.next_cursor {
        output["next_cursor"] = json!(cursor);
    }
    if execution.truncated {
        output["truncated"] = json!(true);
    }
    if execution.output_truncated {
        output["output_truncated"] = json!(true);
    }
    if execution.truncated || execution.output_truncated {
        output["hint"] = json!(if output.get("next_cursor").is_some() {
            "More output exists: repeat the same command with cursor=next_cursor, or narrow the path."
        } else {
            "Output was cut by a budget (maxEntries, maxBytes, maxMatches, maxFiles); raise it or narrow the path. A cut listing is not a complete count."
        });
    }
    if structured {
        let mut data = execution.result.as_object().cloned().unwrap_or_default();
        for field in ["stdout", "stderr", "error"] {
            data.remove(field);
        }
        if let Some(command) = command {
            data.insert("command".into(), json!(command));
            let lines = execution
                .stdout
                .lines()
                .filter(|line| !line.is_empty())
                .collect::<Vec<_>>();
            match command {
                "ls" | "find" => {
                    data.insert("paths".into(), json!(lines));
                }
                "grep" | "rg" | "zgrep" => {
                    data.insert("matches_text".into(), json!(lines));
                }
                "stat" => {
                    if let Ok(stat) = serde_json::from_str(&execution.stdout) {
                        data.insert("stat".into(), stat);
                    }
                }
                _ => {}
            }
        }
        output["data"] = if data.is_empty() {
            Value::Null
        } else {
            Value::Object(data)
        };
    }
    if let Some(changes) = execution.intended_changes {
        output["intended_changes"] = json!(changes);
    }
    if !execution.receipts.is_empty() {
        output["receipts"] = json!(execution.receipts);
    }
    output
}

fn failure(mut error: ShellError) -> Value {
    let mut details = error.context.as_object_mut();
    let mut take = |field: &str| {
        details
            .as_deref_mut()
            .and_then(|object| object.remove(field))
    };
    let exit_code = take("exit_code").unwrap_or_else(|| {
        json!(if matches!(error.code, "invalid_request" | "unsupported") {
            2
        } else {
            1
        })
    });
    let stdout = take("stdout").unwrap_or_else(|| json!(""));
    let stderr = take("stderr");
    let receipts = take("receipts");
    let change_set = take("change_set");
    let mut output = json!({"ok": false, "exit_code": exit_code, "stdout": stdout, "error": error});
    if let Some(stderr) =
        stderr.filter(|stderr| stderr.as_str().is_some_and(|text| !text.is_empty()))
    {
        output["stderr"] = stderr;
    }
    if let Some(receipts) =
        receipts.filter(|items| items.as_array().is_some_and(|items| !items.is_empty()))
    {
        output["receipts"] = receipts;
    }
    if let Some(change_set) = change_set {
        output["change_set"] = change_set;
    }
    output
}
