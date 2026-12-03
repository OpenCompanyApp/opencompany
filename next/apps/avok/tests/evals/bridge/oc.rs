//! The only local command with a route to company data. The async driver
//! forwards its requests to the production runtime registry.

use std::{cell::RefCell, rc::Rc, sync::Arc};

use opencompany_ai::ToolDefinition;
use serde_json::{Map, Value, json};
use tokio::sync::{mpsc, oneshot};
use vfs_shell::{Command, CommandContext, CommandOutput, ShellError};

use super::{
    Request,
    local::{Disk, MOUNT, Origin, path},
    roots, time,
};

type Result<T> = std::result::Result<T, ShellError>;

const VERBS: [(&str, &str); 5] = [
    ("exec", "vfs_exec"),
    ("read", "vfs_read"),
    ("edit", "vfs_edit"),
    ("write", "vfs_write"),
    ("patch", "vfs_patch"),
];

pub(super) struct Oc<'a> {
    pub disk: Rc<RefCell<Disk>>,
    pub send: mpsc::UnboundedSender<Request>,
    pub definitions: &'a [ToolDefinition],
}

impl Command for Oc<'_> {
    fn run(&self, cx: &mut CommandContext<'_, '_>) -> Result<CommandOutput> {
        let argv = cx.argv().to_vec();
        let [vfs, tail @ ..] = argv.as_slice() else {
            return Ok(usage());
        };
        if vfs != "vfs" {
            return Ok(usage());
        }
        let (verb, args) = tail
            .split_first()
            .map_or(("help", &[][..]), |(v, a)| (v.as_str(), a));
        match verb {
            "help" | "--help" => Ok(output(0, self.help(), String::new())),
            "pull" => self.pull(args.first().map(String::as_str)),
            "status" => self.status(),
            "push" => self.push(args, &cx.session().cwd),
            _ => self.forward(verb, args),
        }
    }
}

impl Oc<'_> {
    fn bridge<T>(&self, request: impl FnOnce(oneshot::Sender<T>) -> Request) -> Result<T> {
        let (reply, result) = oneshot::channel();
        self.send.send(request(reply)).map_err(|_| disconnected())?;
        result.blocking_recv().map_err(|_| disconnected())
    }

    pub fn check_stale(&self, files: Vec<Arc<Origin>>) -> Result<Vec<String>> {
        self.bridge(|reply| Request::Stale(files, reply))
    }

    fn call(&self, tool: &'static str, args: Value) -> Result<Value> {
        self.bridge(|reply| Request::Call(tool, args, reply))
    }

    fn help(&self) -> String {
        let mut lines = vec!["oc vfs: OpenCompany virtual filesystem bridge. Every call runs as you, with your permissions, approvals and audit.".into(), String::new()];
        for (verb, slug) in VERBS {
            let Some(definition) = self.definitions.iter().find(|def| def.name == slug) else {
                continue;
            };
            let parameters = &definition.parameters;
            let required = parameters["required"].as_array();
            let parameters = parameters["properties"]
                .as_object()
                .into_iter()
                .flat_map(|fields| fields.keys())
                .map(|name| {
                    if required.is_some_and(|fields| fields.iter().any(|field| field == name)) {
                        name.clone()
                    } else {
                        format!("{name}?")
                    }
                })
                .collect::<Vec<_>>()
                .join(", ");
            lines.extend([
                format!("oc vfs {verb} '<json: {parameters}>'"),
                format!("  {}", definition.description),
                String::new(),
            ]);
        }
        lines.extend([
            "Shorthands: oc vfs exec <command line> | oc vfs read <path> [--offset N --limit N --cursor C --raw]".into(),
            "oc vfs pull [<vfs path>]   refresh the read-only snapshot under /mnt/oc".into(),
            "oc vfs status              list snapshot files that changed upstream".into(),
            "oc vfs push <local file> [<vfs path>]   write a version-checked local copy back through the VFS; table row JSON sends only changed columns with base".into(),
        ]);
        lines.join("\n") + "\n"
    }

    fn pull(&self, path: Option<&str>) -> Result<CommandOutput> {
        let roots = roots(path);
        let image = self.bridge(|reply| Request::Pull(roots.clone(), reply))?;
        let count = image.files.len();
        let time = time();
        self.disk.borrow_mut().refresh(&roots, image, time.clone());
        Ok(output(
            0,
            format!("pulled {count} files into {MOUNT} at {time}\n"),
            String::new(),
        ))
    }

    fn status(&self) -> Result<CommandOutput> {
        let files = self.disk.borrow().snapshot().take(60).collect();
        let stale = self.check_stale(files)?;
        let time = self.disk.borrow().pulled_at.clone();
        let status = if stale.is_empty() {
            "up to date\n".into()
        } else {
            format!("changed upstream since pull:\n  {}\n", stale.join("\n  "))
        };
        Ok(output(
            0,
            format!("snapshot pulled at {time}\n{status}"),
            String::new(),
        ))
    }

    fn forward(&self, verb: &str, args: &[String]) -> Result<CommandOutput> {
        let Some((_, slug)) = VERBS.into_iter().find(|(name, _)| *name == verb) else {
            return Ok(complaint(
                2,
                format!("oc vfs: unknown verb {verb}; run `oc vfs help`"),
            ));
        };
        let parsed = match arguments(verb, args) {
            Ok(value) => value,
            Err(error) => return Ok(complaint(2, format!("oc vfs {verb}: {error}"))),
        };
        let data = self.call(slug, parsed)?;
        let status = u8::from(data["ok"] != true);
        if verb == "exec"
            && let Some(mut fields) = data.as_object().cloned()
        {
            let stdout = fields
                .remove("stdout")
                .and_then(|v| v.as_str().map(str::to_owned))
                .unwrap_or_default();
            let exit = fields
                .remove("exit_code")
                .and_then(|v| v.as_u64())
                .map_or(status, |n| n as u8);
            fields.remove("cwd");
            fields.remove("ok");
            let stderr = if fields.is_empty() {
                String::new()
            } else {
                format!("oc: {}\n", Value::Object(fields))
            };
            return Ok(output(exit, stdout, stderr));
        }
        Ok(output(status, format!("{data}\n"), String::new()))
    }

    fn push(&self, args: &[String], cwd: &str) -> Result<CommandOutput> {
        let Some(local) = args.first().map(|name| path(name, cwd)) else {
            return Ok(complaint(1, "oc vfs push: no such local file"));
        };
        let Some(file) = self.disk.borrow().current(&local) else {
            return Ok(complaint(1, "oc vfs push: no such local file"));
        };
        let target = args
            .get(1)
            .map(String::as_str)
            .or_else(|| file.origin.as_ref().map(|origin| origin.path.as_str()));
        let Some(target) = target else {
            return Ok(complaint(
                2,
                format!("oc vfs push: {local} has no VFS origin; pass the destination path"),
            ));
        };
        let target = vfs_shell::normalize_path(target, "/");
        let base = file.origin.filter(|base| base.path == target).or_else(|| {
            self.disk
                .borrow()
                .current(&format!("{MOUNT}{target}"))
                .and_then(|file| file.origin)
        });
        let data = if is_row(&target) {
            let Some(base) = base else {
                return Ok(complaint(
                    2,
                    "oc vfs push: pull the row before changing its columns",
                ));
            };
            let Some(before) = row(&base.bytes) else {
                return Ok(complaint(2, "oc vfs push: pulled row is not valid JSON"));
            };
            let Some(after) = row(&file.bytes) else {
                return Ok(complaint(
                    2,
                    format!("oc vfs push: {local} is not valid row JSON"),
                ));
            };
            let mut changed = Map::new();
            let mut compared = Map::new();
            for (name, value) in after {
                let original = before.get(&name);
                if original != Some(&value) {
                    changed.insert(name.clone(), value);
                    if let Some(original) = original {
                        compared.insert(name, original.clone());
                    }
                }
            }
            if changed.is_empty() {
                return Ok(output(
                    0,
                    "nothing to push: no columns changed\n".into(),
                    String::new(),
                ));
            }
            self.call(
                "vfs_patch",
                json!({"path":target,"patch":json!({"data":changed,"base":compared}).to_string()}),
            )?
        } else {
            let Ok(content) = String::from_utf8(file.bytes) else {
                return Ok(complaint(2, "oc vfs push: expected a text file"));
            };
            let version = base.and_then(|base| base.version.clone());
            let mut args = json!({"path":target,"content":content,"mode":"create"});
            if let Some(version) = version {
                args["mode"] = json!("overwrite");
                args["version"] = json!(version);
            }
            self.call("vfs_write", args)?
        };
        Ok(output(
            u8::from(data["ok"] != true),
            format!("{data}\n"),
            String::new(),
        ))
    }
}

fn row(bytes: &[u8]) -> Option<Map<String, Value>> {
    let mut row: Map<String, Value> = serde_json::from_slice(bytes).ok()?;
    if let Some(Value::Object(fields)) = row.remove("data") {
        Some(fields)
    } else {
        Some(row)
    }
}

fn is_row(target: &str) -> bool {
    target.starts_with("/tables/")
        && target
            .rsplit_once("/rows/by-id/")
            .is_some_and(|(_, name)| name.ends_with(".json") && !name.contains('/'))
}

fn arguments(verb: &str, args: &[String]) -> std::result::Result<Value, &'static str> {
    let joined = args.join(" ");
    if joined.is_empty() {
        return Err("missing arguments; pass a JSON object or run `oc vfs help`");
    }
    if joined.starts_with('{') {
        return serde_json::from_str::<Map<String, Value>>(&joined)
            .map(Value::Object)
            .map_err(|_| "arguments are not valid JSON");
    }
    match verb {
        "exec" => Ok(json!({"command":joined})),
        "read" => {
            let mut parsed = json!({"path":args[0]});
            let mut flags = args[1..].iter().map(String::as_str);
            while let Some(flag) = flags.next() {
                let flag = flag.trim_start_matches('-');
                if flag == "raw" {
                    parsed[flag] = json!(true);
                }
                if matches!(flag, "offset" | "limit" | "cursor" | "maxBytes")
                    && let Some(arg) = flags.next()
                {
                    parsed[flag] = arg
                        .parse::<u64>()
                        .map_or_else(|_| json!(arg), |value| json!(value));
                }
            }
            Ok(parsed)
        }
        _ => Err("pass one JSON object with the tool parameters (see `oc vfs help`)"),
    }
}

fn output(status: u8, stdout: String, stderr: String) -> CommandOutput {
    CommandOutput {
        status,
        stdout: stdout.into_bytes(),
        stderr,
        ..Default::default()
    }
}

fn complaint(status: u8, text: impl std::fmt::Display) -> CommandOutput {
    output(status, String::new(), format!("{text}\n"))
}

fn usage() -> CommandOutput {
    complaint(
        2,
        "usage: oc vfs <help|exec|read|edit|write|patch|pull|push|status> ...",
    )
}

fn disconnected() -> ShellError {
    ShellError::invalid("The computer bridge lost its guarded VFS invocation.")
}
