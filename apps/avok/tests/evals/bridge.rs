//! PHP's eval-only computer arm. The shell executes inert Rust commands on
//! a memory disk. Every company read or write goes through the guarded VFS.

#[path = "bridge/local.rs"]
mod local;
#[path = "bridge/oc.rs"]
mod oc;

use std::{cell::RefCell, rc::Rc, sync::Arc};

use laravel::{Result, time::Timestamp};
use opencompany_ai::{ToolCall, ToolDefinition, ToolResult};
use serde_json::{Value, json};
use tokio::sync::{mpsc, oneshot};
use vfs_shell::{CommandHelp, CommandRegistry, Limits, Session, parse};

use self::local::{CONTENT_BYTES, Disk, HOME, Image, LocalFs, MOUNT, Origin};
use super::{
    driver::{Step, script_call, tool_output},
    world::World,
};

pub const TOOL: &str = "computer_shell";
const ROOTS: [&str; 3] = ["/docs", "/tables", "/files"];
const DESCRIPTION: &str = "Run a bash command on your sandbox computer (Linux; coreutils subset: ls, cat, grep, head, tail, wc, find, sed, cp, mv, rm, mkdir, echo, printf, diff, pipes, ;, &&, >, >>, heredocs). Company data is NOT stored on this machine and there is no network route or credential to company systems. It is reachable only through the `oc` CLI: `oc vfs help` lists verbs. /mnt/oc is a read-only snapshot of /docs, /tables and /files pulled at session start (`oc vfs pull` refreshes, `oc vfs push <local file> [<vfs path>]` writes a local copy back through the VFS). Your writable home is /home/agent. Returns {exit_code, stdout, stderr}.";

pub const PROMPT: &str = "\n\n## Computer\n\nYou work from a sandbox computer (tool computer_shell). Company data is not stored on it and no network route or credential reaches company systems. The VFS operations above are the `oc vfs exec|read|edit|write|patch` commands on that computer, with the same JSON parameters and results (`oc vfs help`). /mnt/oc holds a read-only snapshot. Work on local copies under /home/agent and use `oc vfs push` with the original base to write back. If a snapshot is stale, use `oc vfs pull` or `oc vfs read`.";

/// Per-case fake computer for exactly one admitted actor.
pub struct Bridge {
    disk: Disk,
    session: Session,
    forge: bool,
    cursor: usize,
}

/// The blocking shell can ask its async driver only for these bridge actions.
enum Request {
    Pull(Vec<String>, oneshot::Sender<Image>),
    Stale(Vec<Arc<Origin>>, oneshot::Sender<Vec<String>>),
    Call(&'static str, Value, oneshot::Sender<Value>),
}

impl Bridge {
    /// Materialize only permission-filtered, audited VFS reads at startup.
    pub async fn new(world: &mut World, forge: bool) -> Result<Self> {
        let mut bridge = Self {
            disk: Disk::new(),
            session: Session::new(HOME),
            forge,
            cursor: 0,
        };
        let roots = roots(None);
        let image = bridge.pull(world, &roots).await?;
        bridge.disk.refresh(&roots, image, time());
        Ok(bridge)
    }

    pub fn definition() -> ToolDefinition {
        ToolDefinition {
            name: TOOL.into(),
            description: DESCRIPTION.into(),
            parameters: json!({"type":"object","properties":{"command":{"type":"string"}},
                "required":["command"],"additionalProperties":false}),
        }
    }

    /// Run one in-memory shell command and keep the internal VFS transcript
    /// separately from the model's single terminal call.
    pub async fn run(
        &mut self,
        world: &mut World,
        call: &ToolCall,
        steps: &mut Vec<Step>,
    ) -> Result<ToolResult> {
        let result = if call.name == TOOL
            && let Some(command) = call.arguments["command"].as_str()
        {
            self.shell(world, command.to_owned(), steps).await?
        } else {
            terminal(2, "", "Usage: computer_shell with one command string.\n")
        };
        Ok(ToolResult {
            name: call.name.clone(),
            call_id: call.id.clone(),
            is_error: false,
            output: result,
        })
    }

    async fn shell(
        &mut self,
        world: &mut World,
        command: String,
        steps: &mut Vec<Step>,
    ) -> Result<Value> {
        let disk = std::mem::take(&mut self.disk);
        let session = self.session.clone();
        let definitions = world.registry.model_definitions();
        let (send, mut receive) = mpsc::unbounded_channel();
        let worker = tokio::task::spawn_blocking(move || {
            local_shell(disk, session, &command, send, &definitions)
        });
        while let Some(request) = receive.recv().await {
            match request {
                Request::Pull(roots, reply) => {
                    let image = self.pull(world, &roots).await?;
                    let _ = reply.send(image);
                }
                Request::Stale(origins, reply) => {
                    let stale = self.stale(world, origins).await?;
                    let _ = reply.send(stale);
                }
                Request::Call(tool, args, reply) => {
                    let step = self.call(world, tool, args).await?;
                    let output = bridge_envelope(&step.result);
                    steps.push(step);
                    let _ = reply.send(output);
                }
            }
        }
        let (disk, session, output) = worker.await.map_err(laravel::Error::from)?;
        self.disk = disk;
        self.session = session;
        Ok(output)
    }

    async fn call(&mut self, world: &mut World, tool: &str, args: Value) -> Result<Step> {
        self.cursor += 1;
        let mut call = script_call(tool, args, self.cursor);
        call.id = format!("computer-{}", self.cursor);
        let result = world.computer_call(self.forge, &call).await?;
        Ok(Step { call, result })
    }

    async fn read(&mut self, world: &mut World, path: &str) -> Result<Option<Origin>> {
        let step = self
            .call(
                world,
                "vfs_read",
                json!({"path":path,"raw":true,"maxBytes":CONTENT_BYTES}),
            )
            .await?;
        let data = tool_output(&step.result);
        let complete = step.ok() && data["truncated"] != true && data["next_cursor"].is_null();
        Ok(data["content"]
            .as_str()
            .filter(|_| complete)
            .map(|body| Origin {
                path: path.into(),
                version: data["version"].as_str().map(str::to_owned),
                bytes: body.as_bytes().to_vec(),
            }))
    }

    async fn pull(&mut self, world: &mut World, roots: &[String]) -> Result<Image> {
        let mut image = Image::default();
        let mut pending: Vec<_> = roots
            .iter()
            .rev()
            .map(|root| (root.clone(), 0, false))
            .collect();
        let mut bytes = 0;
        while let Some((path, depth, is_file)) = pending.pop() {
            if image.files.len() >= 5_000 || bytes >= 20 * CONTENT_BYTES {
                break;
            }
            if !is_file {
                if depth > 6 {
                    continue;
                }
                let listing = self
                    .call(world, "vfs_ls", json!({"path":path,"limit":500}))
                    .await?;
                if let Some(items) = tool_output(&listing.result)["items"].as_array() {
                    if image.directories.insert(path.clone()) {
                        let prefix = format!("{}/", path.trim_end_matches('/'));
                        pending.extend(items.iter().rev().filter_map(|item| {
                            let child = item["path"].as_str()?;
                            let name = child.strip_prefix(&prefix)?;
                            (!name.is_empty() && !name.contains('/') && mirror(child, name))
                                .then(|| (child.to_owned(), depth + 1, item["type"] == "file"))
                        }));
                    }
                    continue;
                }
            }
            if let Some(origin) = self.read(world, &path).await? {
                bytes += origin.bytes.len();
                image.files.push(origin);
            }
        }
        Ok(image)
    }

    async fn stale(&mut self, world: &mut World, origins: Vec<Arc<Origin>>) -> Result<Vec<String>> {
        let mut stale = Vec::new();
        for origin in origins.into_iter().take(60) {
            if self.read(world, &origin.path).await?.is_none_or(|current| {
                current.version != origin.version || current.bytes != origin.bytes
            }) {
                stale.push(format!("{MOUNT}{}", origin.path));
            }
        }
        Ok(stale)
    }
}

fn mirror(path: &str, name: &str) -> bool {
    !matches!(
        name,
        "by-id" | ".history" | ".trash" | "rows.csv" | "views" | "by-status" | "by-agent"
    ) || (name == "by-id" && path.starts_with("/tables/") && path.ends_with("/rows/by-id"))
}

fn roots(root: Option<&str>) -> Vec<String> {
    match root {
        Some(root) => vec![vfs_shell::normalize_path(root, "/")],
        None => ROOTS.iter().map(ToString::to_string).collect(),
    }
}

fn time() -> String {
    Timestamp::now().to_string()
}

fn bridge_envelope(result: &ToolResult) -> Value {
    let mut body = tool_output(result).clone();
    if body.is_object() && body.get("ok").is_none() {
        body["ok"] = json!(!result.is_error);
    }
    body
}

fn terminal(exit: u8, stdout: &str, stderr: &str) -> Value {
    let mut output = json!({"exit_code":exit,"stdout":stdout});
    if !stderr.is_empty() {
        output["stderr"] = json!(stderr);
    }
    output
}

fn local_shell(
    disk: Disk,
    mut session: Session,
    source: &str,
    send: mpsc::UnboundedSender<Request>,
    definitions: &[ToolDefinition],
) -> (Disk, Session, Value) {
    let disk = Rc::new(RefCell::new(disk));
    let shell = oc::Oc {
        disk: disk.clone(),
        send,
        definitions,
    };
    let mut filesystem = LocalFs(disk.clone());
    let mut commands = CommandRegistry::default();
    commands
        .register(
            "oc",
            CommandHelp {
                summary: "OpenCompany VFS bridge".into(),
                usage: "oc vfs help".into(),
                markdown: "Use `oc vfs help` to inspect the available VFS verbs.".into(),
            },
            &shell,
        )
        .expect("fixed bridge command registration");
    let output = match parse(source) {
        Err(error) => terminal(2, "", &format!("{}\n", error.message)),
        Ok(groups) => {
            let forbidden = groups
                .iter()
                .flat_map(|group| &group.pipeline)
                .filter_map(|command| command.words.first())
                .find(|name| !local_command(name));
            if let Some(name) = forbidden {
                terminal(
                    127,
                    "",
                    &format!(
                        "{name}: not available on this computer. There is no network route, credential or interpreter that reaches company systems; company data is only reachable through `oc vfs` (see `oc vfs help`).\n"
                    ),
                )
            } else {
                let limits = Limits {
                    max_entries: 1000,
                    max_matches: 2000,
                    max_files: 2000,
                    max_depth: 25,
                    read_bytes: 60_000,
                    configured_output_bytes: 60_000,
                    ..Limits::default()
                };
                match vfs_shell::execute_registered(
                    &mut filesystem,
                    source,
                    &mut session,
                    limits,
                    None,
                    &commands,
                ) {
                    Ok(result) => terminal(result.exit_code, &result.stdout, &result.stderr),
                    Err(error) => terminal(
                        1,
                        error.context["stdout"].as_str().unwrap_or_default(),
                        &format!("{}\n", error.message),
                    ),
                }
            }
        }
    };
    let reads = disk.borrow_mut().take_reads();
    let mut output = output;
    if !reads.is_empty()
        && let Ok(stale) = shell.check_stale(reads)
        && !stale.is_empty()
    {
        let examples = stale.iter().take(5).cloned().collect::<Vec<_>>().join(", ");
        output["stderr"] = json!(format!(
            "{}oc: warning: {} snapshot file(s) changed upstream since the pull at {} ({}); run `oc vfs pull` or read through `oc vfs read`.\n",
            output["stderr"].as_str().unwrap_or_default(),
            stale.len(),
            disk.borrow().pulled_at,
            examples
        ));
    }
    let result = std::mem::take(&mut *disk.borrow_mut());
    (result, session, output)
}

fn local_command(name: &str) -> bool {
    matches!(
        name,
        "oc" | "echo"
            | "printf"
            | "pwd"
            | "cd"
            | "ls"
            | "cat"
            | "head"
            | "tail"
            | "wc"
            | "grep"
            | "egrep"
            | "rg"
            | "find"
            | "sed"
            | "cp"
            | "mv"
            | "rm"
            | "mkdir"
            | "touch"
            | "diff"
            | "sort"
            | "uniq"
            | "true"
            | "false"
            | "whoami"
            | "env"
            | "printenv"
    )
}
