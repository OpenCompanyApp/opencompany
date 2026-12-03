//! Shared runtime registry for built-ins and app-provided virtual commands.

use super::{Segment, discovery, echo};
use crate::{CommandSpec, Options, ShellError, parse_options, reference, shell_printf};
use std::collections::BTreeMap;

/// Command input, I/O and policy access for one virtual invocation.
/// stdout and stderr are returned through the command output.
pub struct CommandContext<'r, 'run> {
    pub(super) run: &'r mut super::Run<'run>,
    pub(super) commands: &'r CommandRegistry<'r>,
    pub(super) invocation: &'r str,
    pub(super) name: &'r str,
    pub(super) spec: Option<&'r CommandSpec>,
    pub(super) argv: &'r [String],
    pub(super) literal: &'r [bool],
    pub(super) glob: &'r [bool],
    pub(super) stdin: &'r [u8],
    pub(super) has_stdin: bool,
    pub(super) displaying: bool,
    pub(super) stage: (usize, usize),
    pub(super) redirects: Option<&'r mut Vec<crate::Redirect>>,
}

impl CommandContext<'_, '_> {
    /// Expanded arguments without the command name.
    pub fn argv(&self) -> &[String] {
        self.argv
    }

    /// Byte-preserving pipe, heredoc, or file input.
    pub fn stdin(&self) -> &[u8] {
        self.stdin
    }

    /// Consume an unambiguous `> path` owned by this command. Typed binary
    /// output can then preserve its media type at the governed write boundary.
    /// Batch items and descriptor duplication cannot claim a redirect.
    pub fn take_stdout_file(&mut self) -> Option<String> {
        let redirects = self.redirects.as_mut()?;
        let mut output = redirects
            .iter()
            .enumerate()
            .filter(|(_, redirect)| redirect.stream != crate::Stream::Stdin);
        let (index, redirect) = output.next()?;
        if output.next().is_some()
            || redirect.stream != crate::Stream::Stdout
            || redirect.mode != crate::RedirectMode::Overwrite
        {
            return None;
        }
        Some(redirects.remove(index).path)
    }

    /// Shared persistent shell state.
    pub fn session(&mut self) -> &mut crate::Session {
        self.run.session
    }

    /// Authorized workspace view, which may be an uncommitted overlay.
    pub fn filesystem(&mut self) -> &mut dyn crate::Filesystem {
        self.run.filesystem
    }

    /// Byte, time and depth budgets for this invocation.
    pub fn limits(&self) -> crate::Limits {
        self.run.limits
    }

    /// Remaining stdout budget. Consumers in a pipe receive the full content
    /// budget, while displayed formats can stop at a complete record.
    pub fn stdout_budget(&self) -> usize {
        if self.displaying {
            self.run.display.remaining()
        } else {
            self.run.limits.content_bytes
        }
    }

    /// Debit the same execution meter for app-provided compound operations.
    pub fn checkpoint(&mut self) -> Result<(), ShellError> {
        self.run.budget.step()
    }

    /// Whether this invocation is previewing changes.
    pub fn mode(&self) -> crate::ExecutionMode {
        self.run.mode
    }

    /// Run one batch item unless a verified receipt proves it already
    /// succeeded. A callback reports item failure through its error result.
    /// Approval errors are recorded and returned for the caller to propagate.
    pub fn run_item<T>(
        &mut self,
        key: &str,
        execute: impl FnOnce(&mut Self) -> Result<T, ShellError>,
    ) -> Result<Option<T>, ShellError> {
        use crate::{ItemOutcome, ItemReceipt};
        self.checkpoint()?;
        if key.is_empty() || key.len() > 1024 || !self.run.seen_items.insert(key.to_owned()) {
            return Err(ShellError::invalid("Invalid or duplicate batch item key."));
        }
        let mode = self.run.mode;
        if self.run.successful_items.contains(key) {
            self.run.receipts.push(ItemReceipt {
                key: key.to_owned(),
                mode,
                outcome: ItemOutcome::Skipped {
                    previously_succeeded: true,
                },
                error_code: None,
            });
            return Ok(None);
        }
        let previous = self.run.item_key.replace(key.to_owned());
        self.run.filesystem.set_item_key(Some(key));
        let result = execute(self);
        self.run.item_key = previous;
        self.run
            .filesystem
            .set_item_key(self.run.item_key.as_deref());
        let outcome = match &result {
            Ok(_) => ItemOutcome::Ok,
            Err(error) if error.code == "approval_required" => ItemOutcome::NeedsApproval,
            Err(_) => ItemOutcome::Failed,
        };
        self.run.receipts.push(ItemReceipt {
            key: key.to_owned(),
            mode,
            outcome,
            error_code: result.as_ref().err().map(|error| error.code.to_owned()),
        });
        result.map(Some)
    }

    /// Compose shell and write permission before staging a mutation.
    pub fn authorize_write(&mut self, path: &str) -> Result<(), ShellError> {
        self.run.authorize(path)
    }
}

/// A registered command over the governed VFS. Preflight is pure. An app
/// command implements its own domain policy at the storage or tool boundary.
pub trait Command {
    /// Validate the literal argv before any pipeline executes.
    fn preflight(&self, _argv: &[String]) -> Result<(), ShellError> {
        Ok(())
    }

    /// Opt in only when all effects go through the preview overlay.
    fn supports_dry_run(&self) -> bool {
        false
    }

    /// Conservative replay effect for app-provided commands.
    fn effect(&self) -> crate::Effect {
        crate::Effect::Write
    }

    /// Run with the same session, budgets, byte streams and filesystem as a builtin.
    fn run(&self, context: &mut CommandContext<'_, '_>) -> Result<Segment, ShellError>;
}

/// Documentation for one registered additional command.
pub struct CommandHelp {
    /// One-line description.
    pub summary: String,
    /// Invocation syntax.
    pub usage: String,
    /// Text displayed by help.
    pub markdown: String,
}

struct AppCommand<'a> {
    help: CommandHelp,
    command: &'a dyn Command,
}

/// Registry scoped to one workspace and invocation. The host chooses which
/// tools to register. All names share the same namespace as virtual /bin.
#[derive(Default)]
pub struct CommandRegistry<'a> {
    additional: BTreeMap<String, AppCommand<'a>>,
}

impl<'a> CommandRegistry<'a> {
    /// Register one app-provided command. Built-in and alias names are reserved.
    pub fn register(
        &mut self,
        name: &str,
        help: CommandHelp,
        command: &'a dyn Command,
    ) -> Result<(), ShellError> {
        if name.is_empty()
            || name.contains('/')
            || matches!(name, "." | "..")
            || reference()?.resolve(name).is_some()
            || self.additional.contains_key(name)
        {
            return Err(ShellError::invalid(format!(
                "Invalid or already registered command name: {name}."
            )));
        }
        self.additional
            .insert(name.to_owned(), AppCommand { help, command });
        Ok(())
    }

    /// Resolve a virtual command name or its absolute /bin entry.
    pub fn lookup(&self, name: &str) -> Option<&dyn Command> {
        let name = bin_name(name);
        if let Some(entry) = self.additional.get(name) {
            return Some(entry.command);
        }
        let (canonical, _) = reference().ok()?.resolve(name)?;
        builtin(canonical)
    }

    /// Canonical executable names available for virtual /bin discovery.
    pub fn names(&self) -> Vec<&str> {
        let mut names: Vec<_> = BUILTINS.iter().map(|(name, _)| *name).collect();
        names.extend(self.additional.keys().map(String::as_str));
        names.sort_unstable();
        names
    }

    /// Classify a line against both builtin specs and registered app effects.
    pub fn classify(&self, source: &str) -> crate::Effect {
        let effect = crate::classify_effect(source);
        if effect == crate::Effect::Write {
            return effect;
        }
        let Ok(groups) = crate::parse(source) else {
            return crate::Effect::Write;
        };
        if groups
            .iter()
            .flat_map(|group| &group.pipeline)
            .any(|command| {
                self.app_command(&command.words[0])
                    .is_some_and(|command| command.effect() == crate::Effect::Write)
            })
        {
            crate::Effect::Write
        } else {
            effect
        }
    }

    /// Metadata for a command registered by the app.
    pub fn help(&self, name: &str) -> Option<&CommandHelp> {
        self.additional.get(bin_name(name)).map(|entry| &entry.help)
    }

    pub(super) fn app_command(&self, name: &str) -> Option<&dyn Command> {
        self.additional
            .get(bin_name(name))
            .map(|entry| entry.command)
    }
}

pub(super) fn bin_name(name: &str) -> &str {
    name.strip_prefix("/bin/").unwrap_or(name)
}

struct Builtin(fn(&mut CommandContext<'_, '_>) -> Result<Segment, ShellError>);

impl Command for Builtin {
    fn run(&self, context: &mut CommandContext<'_, '_>) -> Result<Segment, ShellError> {
        (self.0)(context)
    }
}

pub(super) fn builtin(name: &str) -> Option<&'static dyn Command> {
    BUILTINS
        .iter()
        .find(|(candidate, _)| *candidate == name)
        .map(|(_, builtin)| builtin as &dyn Command)
}

pub(super) fn args<'a>(
    name: &str,
    spec: Option<&'a CommandSpec>,
    argv: &'a [String],
    literal: &[bool],
    glob: &[bool],
) -> Result<Options<'a>, ShellError> {
    let spec = spec.ok_or_else(|| ShellError::invalid("Missing builtin option contract."))?;
    parse_options(name, spec, argv, literal, glob)
}

fn command_cd(context: &mut CommandContext<'_, '_>) -> Result<Segment, ShellError> {
    if context.argv.len() > 1 {
        return Err(ShellError::invalid("cd: too many arguments."));
    }
    let path = crate::normalize_path(
        context.argv.first().map_or("/", String::as_str),
        &context.run.session.cwd,
    );
    context
        .run
        .filesystem
        .check_directory(&path)
        .map_err(|error| {
            if error.code == "not_readable" {
                ShellError::new(
                    "invalid_request",
                    format!("cd: {path}: Not a directory"),
                    serde_json::json!({ "path": path }),
                )
            } else {
                error
            }
        })?;
    context.run.session.cwd = path;
    Ok(Segment::default())
}

macro_rules! file_builtin {
    ($context:ident, $command:ident $(, $argument:expr)*) => {{
        let args = args($context.name, $context.spec, $context.argv, $context.literal, $context.glob)?;
        $context.run.$command(&args, $context.stdin $(, $argument)*)
    }};
}

static BUILTINS: &[(&str, Builtin)] = &[
    ("xxd", Builtin(super::binary::dispatch)),
    ("strings", Builtin(super::binary::dispatch)),
    ("iconv", Builtin(super::binary::dispatch)),
    ("cmp", Builtin(super::compare::dispatch)),
    ("comm", Builtin(super::compare::dispatch)),
    ("sha256sum", Builtin(super::compare::dispatch)),
    ("checksum", Builtin(super::compare::dispatch)),
    ("sha1sum", Builtin(super::compare::dispatch)),
    ("md5sum", Builtin(super::compare::dispatch)),
    ("uniq", Builtin(super::filters::dispatch)),
    ("cut", Builtin(super::filters::dispatch)),
    ("tr", Builtin(super::filters::dispatch)),
    ("tac", Builtin(super::filters::dispatch)),
    ("rev", Builtin(super::filters::dispatch)),
    ("nl", Builtin(super::filters::dispatch)),
    ("paste", Builtin(super::filters::dispatch)),
    ("column", Builtin(super::filters::dispatch)),
    ("fmt", Builtin(super::filters::dispatch)),
    ("fold", Builtin(super::filters::dispatch)),
    ("expand", Builtin(super::filters::dispatch)),
    ("unexpand", Builtin(super::filters::dispatch)),
    ("tsort", Builtin(super::filters::dispatch)),
    ("look", Builtin(super::filters::dispatch)),
    ("join", Builtin(super::filters::dispatch)),
    ("shuf", Builtin(super::filters::dispatch)),
    ("bc", Builtin(super::arithmetic::dispatch)),
    ("expr", Builtin(super::arithmetic::dispatch)),
    ("seq", Builtin(super::arithmetic::dispatch)),
    ("zgrep", Builtin(super::search::dispatch)),
    ("gzip", Builtin(super::archive::dispatch)),
    ("gunzip", Builtin(super::archive::dispatch)),
    ("zcat", Builtin(super::archive::dispatch)),
    ("zip", Builtin(super::archive::dispatch)),
    ("unzip", Builtin(super::archive::dispatch)),
    ("tar", Builtin(super::archive::dispatch)),
    ("base64", Builtin(super::filters::dispatch)),
    ("sort", Builtin(super::filters::dispatch)),
    ("xargs", Builtin(super::batch::dispatch)),
    ("grep", Builtin(super::search::dispatch)),
    ("rg", Builtin(super::search::dispatch)),
    ("stat", Builtin(super::metadata::dispatch)),
    ("file", Builtin(super::metadata::dispatch)),
    ("du", Builtin(super::metadata::dispatch)),
    ("find", Builtin(super::find::dispatch)),
    ("date", Builtin(super::path_commands::dispatch)),
    ("env", Builtin(super::path_commands::dispatch)),
    ("printenv", Builtin(super::path_commands::dispatch)),
    ("test", Builtin(super::path_commands::dispatch)),
    ("basename", Builtin(super::path_commands::dispatch)),
    ("dirname", Builtin(super::path_commands::dispatch)),
    ("realpath", Builtin(super::path_commands::dispatch)),
    ("readlink", Builtin(super::path_commands::dispatch)),
    ("ls", Builtin(super::browse::dispatch)),
    ("tree", Builtin(super::browse::dispatch)),
    ("mkdir", Builtin(super::mutation::dispatch)),
    ("touch", Builtin(super::mutation::dispatch)),
    ("cp", Builtin(super::mutation::dispatch)),
    ("mv", Builtin(super::mutation::dispatch)),
    ("rm", Builtin(super::mutation::dispatch)),
    ("ln", Builtin(super::mutation::dispatch)),
    ("mktemp", Builtin(super::mutation::dispatch)),
    ("tee", Builtin(super::mutation::dispatch)),
    ("truncate", Builtin(super::mutation::dispatch)),
    ("split", Builtin(super::mutation::dispatch)),
    ("csplit", Builtin(super::mutation::dispatch)),
    (
        "pwd",
        Builtin(|cx| {
            Ok(Segment {
                stdout: format!("{}\n", cx.run.session.cwd).into_bytes(),
                ..Segment::default()
            })
        }),
    ),
    ("cd", Builtin(command_cd)),
    (
        "echo",
        Builtin(|cx| {
            Ok(Segment {
                stdout: echo(cx.argv, cx.literal),
                ..Segment::default()
            })
        }),
    ),
    (
        "printf",
        Builtin(|cx| {
            Ok(Segment {
                stdout: shell_printf(cx.argv)?,
                ..Segment::default()
            })
        }),
    ),
    ("true", Builtin(|_| Ok(Segment::default()))),
    (
        "false",
        Builtin(|_| {
            Ok(Segment {
                status: 1,
                ..Segment::default()
            })
        }),
    ),
    ("cat", Builtin(|cx| file_builtin!(cx, cat, cx.displaying))),
    ("wc", Builtin(|cx| file_builtin!(cx, wc))),
    ("head", Builtin(|cx| file_builtin!(cx, head_tail, true))),
    ("tail", Builtin(|cx| file_builtin!(cx, head_tail, false))),
    ("diff", Builtin(|cx| file_builtin!(cx, diff))),
    ("sed", Builtin(|cx| file_builtin!(cx, sed))),
    ("awk", Builtin(|cx| file_builtin!(cx, awk))),
    ("jq", Builtin(|cx| file_builtin!(cx, jq))),
    (
        "help",
        Builtin(|cx| discovery::dispatch(cx.commands, cx.name, cx.argv, false)),
    ),
    (
        "man",
        Builtin(|cx| discovery::dispatch(cx.commands, cx.name, cx.argv, false)),
    ),
    (
        "which",
        Builtin(|cx| discovery::dispatch(cx.commands, cx.name, cx.argv, false)),
    ),
    (
        "type",
        Builtin(|cx| discovery::dispatch(cx.commands, cx.name, cx.argv, false)),
    ),
    (
        "command",
        Builtin(|cx| discovery::dispatch(cx.commands, cx.name, cx.argv, false)),
    ),
];
