//! Virtual command dispatch and per-line execution state. File access,
//! permissions and approval requests always go through the app facade.

mod archive;
mod arithmetic;
mod batch;
mod binary;
mod browse;
mod compare;
mod discovery;
mod filters;
mod find;
mod glob;
mod metadata;
mod mutation;
mod path_commands;
mod read;
mod registry;
mod search;
mod transforms;

pub use registry::{Command as RuntimeCommand, CommandContext, CommandHelp, CommandRegistry};

use crate::budget::ScriptBudget;
use crate::printf::escapes;
use crate::redirect::Descriptors;
use crate::{
    CommandSpec, Connector, DisplayBudget, Filesystem, RedirectMode, Reference, STATUS_PLACEHOLDER,
    Session, ShellError, SimpleCommand as Command, Stream, WriteAuthorization, normalize_path,
    parse_options, parse_script, reference,
};
use crate::{ExecutionMode, ExecutionOptions, IntendedChange, ItemReceipt};
use serde::Serialize;
use serde_json::{Map, Value, json};
use std::collections::BTreeSet;

type Result<T> = std::result::Result<T, ShellError>;

/// Byte limits used by the executor.
#[derive(Clone, Copy, Debug)]
pub struct Limits {
    /// Maximum executor steps across the script.
    pub max_steps: usize,
    /// Monotonic time allowed between execution checkpoints.
    pub wall_time: std::time::Duration,
    /// Maximum records returned by a page.
    pub max_entries: usize,
    /// Maximum matching lines rendered by a search.
    pub max_matches: usize,
    /// Maximum depth for recursive glob expansion.
    pub max_depth: usize,
    /// Maximum files considered by each bounded recursive operation.
    pub max_files: usize,
    /// Display cap on one file read.
    pub read_bytes: usize,
    /// Hard ceiling for a full read or intermediate pipe.
    pub content_bytes: usize,
    /// Default aggregate display cap.
    pub configured_output_bytes: i64,
    /// Explicit aggregate display cap, when supplied.
    pub output_bytes: Option<i64>,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            max_steps: 20_000,
            wall_time: std::time::Duration::from_secs(30),
            max_entries: 100,
            max_matches: 100,
            max_depth: 3,
            max_files: 100,
            read_bytes: 100_000,
            content_bytes: 20 * 1024 * 1024,
            configured_output_bytes: 100_000,
            output_bytes: None,
        }
    }
}

/// A completed command line. A nonzero command exit status can still produce
/// this success envelope when the shell handled the error.
#[derive(Debug, Serialize)]
pub struct Execution {
    /// True for a completed execution.
    pub ok: bool,
    /// Exit status of the last pipeline.
    pub exit_code: u8,
    /// Final working directory.
    pub cwd: String,
    /// Class of the last command.
    pub class: &'static str,
    /// Aggregate displayed output.
    pub stdout: String,
    /// Diagnostics from recovered failures and stderr redirections.
    pub stderr: String,
    /// A command truncated its own output.
    pub truncated: bool,
    /// First continuation token produced by a pageable command.
    pub next_cursor: Option<String>,
    /// The aggregate display cap discarded bytes.
    pub output_truncated: bool,
    /// Command-specific metadata.
    pub result: Value,
    /// Full preview changes when dry-run was selected.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub intended_changes: Option<Vec<IntendedChange>>,
    /// Outcomes of items run through the batch interface.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub receipts: Vec<ItemReceipt>,
}

/// Execute a command line against the app's workspace-bound VFS.
/// This entry point rejects commands whose dispatcher implementation is
/// pending, even in a conditional branch that would not run.
pub fn execute(
    filesystem: &mut dyn Filesystem,
    source: &str,
    session: &mut Session,
    limits: Limits,
) -> Result<Execution> {
    execute_with_cursor(filesystem, source, session, limits, None)
}

/// Execute a command line with an opaque continuation for the first eligible
/// pageable command. Mounts own cursor validation and authentication.
pub fn execute_with_cursor(
    filesystem: &mut dyn Filesystem,
    source: &str,
    session: &mut Session,
    limits: Limits,
    cursor: Option<&str>,
) -> Result<Execution> {
    execute_registered(
        filesystem,
        source,
        session,
        limits,
        cursor,
        &CommandRegistry::default(),
    )
}

/// Execute using commands supplied by the app as well as the built-in registry.
pub fn execute_registered(
    filesystem: &mut dyn Filesystem,
    source: &str,
    session: &mut Session,
    limits: Limits,
    cursor: Option<&str>,
    commands: &CommandRegistry<'_>,
) -> Result<Execution> {
    execute_with_options(
        filesystem,
        source,
        session,
        limits,
        commands,
        ExecutionOptions {
            cursor,
            ..ExecutionOptions::default()
        },
    )
}

/// Execute with mode and authenticated resume receipts supplied by the host.
pub fn execute_with_options(
    filesystem: &mut dyn Filesystem,
    source: &str,
    session: &mut Session,
    limits: Limits,
    commands: &CommandRegistry<'_>,
    options: ExecutionOptions<'_>,
) -> Result<Execution> {
    filesystem.assert_bound_workspace()?;
    let mut preview_session;
    let session = if options.mode == ExecutionMode::DryRun {
        preview_session = session.clone();
        &mut preview_session
    } else {
        session
    };
    session.cwd = normalize_path(&session.cwd, "/");
    let budget = ScriptBudget::new(limits.max_steps, limits.wall_time);
    let script = parse_script(source)?;
    let registry = reference()?;
    // Invariant: validate every branch before any file operation.
    for stage in script
        .pipelines
        .iter()
        .flat_map(|pipeline| &pipeline.stages)
    {
        budget.check_time()?;
        preflight(stage.simple(), registry, commands, options.mode)?;
    }
    filesystem.begin_execution(options.mode)?;
    let run = Run {
        mode: options.mode,
        action_class: crate::effect::declared_action_class(&script, registry),
        successful_items: options
            .resume
            .iter()
            .filter(|receipt| receipt.proves_success())
            .map(|receipt| receipt.key.as_str())
            .collect(),
        seen_items: BTreeSet::new(),
        receipts: Vec::new(),
        item_key: None,
        filesystem,
        budget,
        session,
        source,
        limits,
        display: DisplayBudget::new(
            limits.output_bytes,
            limits.configured_output_bytes,
            limits.read_bytes.min(i64::MAX as usize) as i64,
        ),
        stderr: String::new(),
        class: "browse",
        truncated: false,
        glob_was_cut: false,
        pending_cursor: options.cursor.filter(|cursor| !cursor.is_empty()),
        next_cursor: None,
    };
    let result = run_script(run, script, registry, commands);
    if options.mode == ExecutionMode::DryRun {
        filesystem.discard_preview();
    }
    result
}

fn run_script(
    mut run: Run<'_>,
    script: crate::Script,
    registry: &Reference,
    commands: &CommandRegistry<'_>,
) -> Result<Execution> {
    let mut pending: Option<ShellError> = None;
    let mut metadata = json!([]);
    for (group_index, group) in script.pipelines.into_iter().enumerate() {
        if matches!(group.operator, Some(Connector::OnSuccess)) && run.session.last_status != 0
            || matches!(group.operator, Some(Connector::OnFailure)) && run.session.last_status == 0
        {
            continue;
        }
        if let Some(error) = pending.take() {
            run.push_stderr(&error.message);
        }
        match run.pipeline(&group.stages, registry, commands, group_index) {
            Ok(pipeline) => {
                pending = pipeline.error;
                metadata = pipeline.result;
                run.display.append(&pipeline.stdout);
            }
            Err(error) => {
                pending = Some(error);
                break;
            }
        }
    }
    let changes = run.collect_changes();
    let intended_changes = match (pending, changes) {
        (Some(error), changes) => return Err(run.with_output(error, changes)),
        (None, Err(error)) => return Err(run.with_output(error, Ok(None))),
        (None, Ok(changes)) => changes,
    };
    let (stdout, output_truncated) = run.display.finish();
    let stdout = match display_text(stdout) {
        Ok(text) => text,
        Err(mut error) => {
            if let Some(data) = error.context.as_object_mut() {
                add_run_artifacts(data, &run.receipts, Ok(intended_changes));
            }
            return Err(error);
        }
    };
    Ok(Execution {
        ok: true,
        exit_code: run.session.last_status,
        cwd: run.session.cwd.clone(),
        class: run.class,
        stdout,
        stderr: run.stderr,
        truncated: run.truncated,
        next_cursor: run.next_cursor,
        output_truncated,
        result: metadata,
        intended_changes,
        receipts: run.receipts,
    })
}

fn preflight(
    command: &Command,
    registry: &Reference,
    commands: &CommandRegistry<'_>,
    mode: ExecutionMode,
) -> Result<()> {
    if let Some(registered) = commands.app_command(&command.words[0]) {
        let wants_help = discovery::wanted(&command.words[1..], &command.literal[1..]);
        if mode == ExecutionMode::DryRun && !wants_help && !registered.supports_dry_run() {
            return Err(ShellError::unsupported(
                "This command cannot run in dry-run mode.",
            ));
        }
        return registered.preflight(&command.words[1..]);
    }
    let (name, spec) = resolve(registry, registry::bin_name(&command.words[0]))?;
    if discovery::wanted(&command.words[1..], &command.literal[1..]) {
        return Ok(());
    }
    if spec.status != "implemented" {
        return Err(ShellError::new(
            "unsupported",
            spec.unsupported_reason
                .clone()
                .unwrap_or_else(|| format!("Unsupported VFS command: {name}")),
            json!({
                "command": name, "status": spec.status,
                "suggestion": spec.suggestion.as_deref().unwrap_or("Run `help` to list commands."),
            }),
        ));
    }
    let words = &command.words[1..];
    if name == "cd" && words.iter().any(|word| word == "-") {
        return Err(ShellError::new(
            "unsupported",
            "cd - (previous directory) is not supported.",
            json!({ "command": name, "suggestion": "cd to an explicit path." }),
        ));
    }
    if name == "sed" {
        for (word, literal) in words.iter().zip(&command.literal[1..]) {
            if !literal && let Some(suffix) = sed_backup_suffix(word) {
                return Err(ShellError::new(
                    "unsupported",
                    format!("sed -i with a backup suffix ({suffix}) is not supported."),
                    json!({
                        "command": name,
                        "suggestion": "Use plain -i; every governed write is versioned, or copy the file first with cp.",
                    }),
                ));
            }
        }
    }
    if name == "tail"
        && words
            .iter()
            .zip(&command.literal[1..])
            .take_while(|(word, _)| word.as_str() != "--")
            .any(|(word, literal)| {
                !literal
                    && (word == "--follow"
                        || word.strip_prefix('-').is_some_and(|flags| {
                            flags.bytes().all(|byte| byte.is_ascii_alphabetic())
                                && (flags.contains('f') || flags.contains('F'))
                        }))
            })
    {
        return Err(ShellError::new(
            "unsupported",
            "tail -f/--follow is not supported by bounded VFS exec.",
            json!({ "command": "tail", "suggestion": "Re-run tail later to see new content." }),
        ));
    }
    if name == "ln" || name == "touch" {
        mutation::validate_options(name, words, &command.literal[1..])?;
    }
    if name == "xargs" {
        batch::validate(command, commands, mode)?;
    }
    if name == "find" {
        find::validate(words)?;
    }
    if name == "rg" {
        if let Some(normalized) =
            search::normalize_rg(words, &command.literal[1..], &command.glob[1..], spec)?
        {
            parse_options(
                name,
                spec,
                &normalized.words,
                &normalized.literal,
                &normalized.glob,
            )?;
        } else {
            parse_options(name, spec, words, &command.literal[1..], &command.glob[1..])?;
        }
    }
    if name == "seq" {
        arithmetic::seq_options(spec, words, &command.literal[1..])?;
    }
    if !matches!(
        name,
        "echo"
            | "printf"
            | "command"
            | "true"
            | "false"
            | "cd"
            | "test"
            | "env"
            | "printenv"
            | "find"
            | "xargs"
            | "rg"
            | "seq"
            | "expr"
            | "bc"
    ) {
        parse_options(name, spec, words, &command.literal[1..], &command.glob[1..])?;
    }
    if registry::builtin(name).is_none() {
        return Err(ShellError::new(
            "unsupported",
            format!("The Rust VFS shell does not implement {name} yet."),
            json!({ "command": name, "status": "unported" }),
        ));
    }
    Ok(())
}

fn resolve<'a>(registry: &'a Reference, name: &str) -> Result<(&'a str, &'a CommandSpec)> {
    registry.resolve(name).ok_or_else(|| ShellError::new(
        "unsupported",
        format!("Unknown VFS command: {name}. Run `help` to list commands."),
        json!({
            "command": name, "status": "unknown",
            "suggestion": "Run `help` for the command list, or use vfs_edit/vfs_patch/vfs_write for edits and Code Mode (code_exec) for scripting.",
        }),
    ))
}

struct Run<'a> {
    mode: ExecutionMode,
    action_class: &'static str,
    successful_items: BTreeSet<&'a str>,
    seen_items: BTreeSet<String>,
    receipts: Vec<ItemReceipt>,
    item_key: Option<String>,
    filesystem: &'a mut dyn Filesystem,
    budget: ScriptBudget,
    session: &'a mut Session,
    source: &'a str,
    limits: Limits,
    display: DisplayBudget,
    stderr: String,
    class: &'static str,
    truncated: bool,
    glob_was_cut: bool,
    pending_cursor: Option<&'a str>,
    next_cursor: Option<String>,
}

/// Output returned by a registered command before stream routing.
pub struct Segment {
    /// Byte-preserving standard output.
    pub stdout: Vec<u8>,
    /// Diagnostics on standard error.
    pub stderr: String,
    /// Command exit status.
    pub status: u8,
    /// Whether the command was truncated by a limit.
    pub truncated: bool,
    /// Command-specific metadata.
    pub result: Value,
    /// Optional class override.
    pub class: Option<&'static str>,
}

impl Default for Segment {
    fn default() -> Self {
        Self {
            stdout: Vec::new(),
            stderr: String::new(),
            status: 0,
            truncated: false,
            result: json!([]),
            class: None,
        }
    }
}

struct Pipeline {
    stdout: Vec<u8>,
    error: Option<ShellError>,
    result: Value,
}

impl Run<'_> {
    /// Earlier segment errors become diagnostics. The last status alone
    /// controls the next list group.
    fn pipeline(
        &mut self,
        stages: &[crate::Stage],
        registry: &Reference,
        commands: &CommandRegistry<'_>,
        group_index: usize,
    ) -> Result<Pipeline> {
        let mut pipeline = Pipeline {
            stdout: Vec::new(),
            error: None,
            result: json!([]),
        };
        for (i, stage) in stages.iter().enumerate() {
            self.budget.step()?;
            let command = stage.simple();
            let last = i + 1 == stages.len();
            let words: Vec<_> = command
                .words
                .iter()
                .map(|word| word.replace(STATUS_PLACEHOLDER, &self.session.last_status.to_string()))
                .collect();
            let mut redirects: Vec<_> = command
                .redirections
                .iter()
                .cloned()
                .map(|mut redirect| {
                    if redirect.mode != RedirectMode::Merge {
                        redirect.path = normalize_path(&redirect.path, &self.session.cwd);
                    }
                    redirect
                })
                .collect();
            let displaying = last && Descriptors::resolve(&redirects).shows_stdout();
            let input = match redirects.iter().rfind(|r| r.stream == Stream::Stdin) {
                Some(r) if r.path == "/dev/null" => Ok(Vec::new()),
                Some(r) => self.read(&r.path).map(|file| file.bytes),
                None => Ok(command.stdin.as_ref().map_or_else(
                    || std::mem::take(&mut pipeline.stdout),
                    |text| text.as_bytes().to_vec(),
                )),
            };
            let invocation = registry::bin_name(&words[0]);
            let (name, spec, command_impl) =
                if let Some(registered) = commands.app_command(invocation) {
                    (invocation, None, Some(registered))
                } else {
                    let (name, spec) = resolve(registry, invocation)?;
                    (name, Some(spec), registry::builtin(name))
                };
            self.glob_was_cut = false;
            let result = input.and_then(|stdin| {
                if spec.is_some() && discovery::wanted(&words[1..], &command.literal[1..]) {
                    return discovery::dispatch(commands, name, &words[1..], true);
                }
                if let Some(help) = commands
                    .help(name)
                    .filter(|_| discovery::wanted(&words[1..], &command.literal[1..]))
                {
                    return Ok(Segment {
                        stdout: help.markdown.as_bytes().to_vec(),
                        class: Some("browse"),
                        ..Segment::default()
                    });
                }
                let command_impl = command_impl
                    .ok_or_else(|| ShellError::unsupported(format!("Cannot execute {name}.")))?;
                if self.mode == ExecutionMode::DryRun
                    && spec.is_none()
                    && !command_impl.supports_dry_run()
                {
                    return Err(ShellError::unsupported(
                        "This command cannot run in dry-run mode.",
                    ));
                }
                command_impl.run(&mut CommandContext {
                    run: self,
                    commands,
                    name,
                    invocation,
                    spec,
                    argv: &words[1..],
                    literal: &command.literal[1..],
                    glob: &command.glob[1..],
                    stdin: &stdin,
                    has_stdin: i > 0
                        || command.stdin.is_some()
                        || redirects.iter().any(|r| r.stream == Stream::Stdin),
                    displaying,
                    stage: (group_index, i),
                    redirects: Some(&mut redirects),
                })
            });
            let (segment, mut error) = match result {
                Ok(segment) => (segment, None),
                Err(error) if fatal(&error) => return Err(error),
                Err(error) => (
                    Segment {
                        status: 2,
                        ..Segment::default()
                    },
                    Some(error),
                ),
            };
            self.budget.check_time()?;
            let descriptor = Descriptors::resolve(&redirects);
            let delivery = descriptor.deliver(
                &segment.stdout,
                &segment.stderr,
                error.as_ref().map(|error| error.message.as_str()),
                &redirects,
            );
            for write in delivery.writes {
                if error.is_none() || !write.bytes.is_empty() {
                    self.write_redirect(write.path, write.mode, &write.bytes)?;
                }
            }
            if descriptor.handles_error() {
                error = None;
            } else if !last && let Some(error) = error.take() {
                self.push_stderr(&error.message);
            }
            self.push_stderr(&delivery.stderr);
            if !last {
                self.check_pipe(delivery.stdout.len())?;
            }
            self.truncated |= segment.truncated;
            if last {
                self.class = segment.class.unwrap_or(match name {
                    "cat" | "wc" | "head" | "tail" => "read",
                    "cd" | "pwd" => "browse",
                    _ => "read-transform",
                });
                self.session.last_status = if command.negate {
                    u8::from(segment.status == 0)
                } else {
                    segment.status
                };
            }
            pipeline.stdout = delivery.stdout;
            pipeline.result = segment.result;
            pipeline.error = error;
        }
        Ok(pipeline)
    }

    /// Keep a full read separate from a display read so pipeline or redirected
    /// content never contains display truncation text.
    fn cat(&mut self, args: &crate::Options<'_>, stdin: &[u8], display: bool) -> Result<Segment> {
        let mut segment = Segment::default();
        let mut successes = 0;
        let mut errors = Vec::new();
        let paths = self.paths(args, 0)?;
        if paths.is_empty() {
            segment.stdout.extend_from_slice(stdin);
        }
        let cursor = (display && paths.len() == 1)
            .then(|| self.pending_cursor.take())
            .flatten();
        for path in &paths {
            let input = match (path.as_str(), display) {
                ("-", _) => Ok((stdin.to_vec(), false)),
                (_, true) => self.cat_page(path, cursor),
                (_, false) => self.read(path).map(|file| (file.bytes, false)),
            };
            let (chunk, truncated) = match input {
                Ok(content) => content,
                Err(error) if paths.len() == 1 || fatal(&error) => return Err(error),
                Err(error) => {
                    errors.push(error);
                    continue;
                }
            };
            segment.truncated |= truncated;
            if !segment.stdout.is_empty() && !segment.stdout.ends_with(b"\n") {
                segment.stdout.push(b'\n');
            }
            segment.stdout.extend(chunk);
            successes += 1;
        }
        if successes == 0 && !errors.is_empty() {
            return Err(errors.remove(0));
        }
        if args.has("-n") {
            segment.stdout = number_lines(&segment.stdout);
        }
        if !errors.is_empty() {
            segment.status = 1;
            segment.stderr = errors
                .into_iter()
                .map(|e| e.message)
                .collect::<Vec<_>>()
                .join("\n");
        }
        segment.result = json!({ "truncated": segment.truncated });
        Ok(segment)
    }

    fn page_limits(&self) -> crate::PageLimits {
        crate::PageLimits {
            entries: self.limits.max_entries.clamp(1, 1_000),
            bytes: self.limits.read_bytes.clamp(1, 2_000_000),
            scanned: self.limits.max_files.clamp(1, 2_000),
            content: self.limits.content_bytes.max(1),
        }
    }

    fn cat_page(&mut self, path: &str, cursor: Option<&str>) -> Result<(Vec<u8>, bool)> {
        let limits = self.page_limits();
        let mut page = self
            .filesystem
            .read_page(path, limits, cursor)
            .map_err(|error| {
                if error.code == "not_readable" {
                    let mut context = error.context.as_object().cloned().unwrap_or_default();
                    context.entry("path").or_insert_with(|| json!(path));
                    context
                        .entry("hint")
                        .or_insert_with(|| json!(format!("Use ls {path} to list it.")));
                    ShellError::new(
                        "not_readable",
                        format!("{path}: Is a directory (or not readable as text)."),
                        Value::Object(context),
                    )
                } else {
                    error
                }
            })?;
        if let Some(token) = page.next_cursor {
            let shown = page.seen_before.saturating_add(page.returned);
            if !page.bytes.is_empty() && !page.bytes.ends_with(b"\n") {
                page.bytes.push(b'\n');
            }
            page.bytes
                .extend(listing_truncation(shown, "records", Some(&token)).bytes());
            page.bytes.push(b'\n');
            if self.next_cursor.is_none() {
                self.next_cursor = Some(token);
            }
            return Ok((page.bytes, true));
        }
        if self.next_cursor.is_none() {
            self.next_cursor = page.poll_cursor;
        }
        let clipped =
            page.clipped && limit_display_read(&mut page.bytes, limits.bytes, page.total_bytes);
        Ok((page.bytes, clipped))
    }

    /// Count byte or text properties, preserving input order and total widths.
    fn wc(&mut self, args: &crate::Options<'_>, stdin: &[u8]) -> Result<Segment> {
        let options: Vec<_> = ["-l", "-w", "-m", "-c", "-L"]
            .into_iter()
            .filter(|option| args.has(option))
            .collect();
        let options = if options.is_empty() {
            vec!["-l", "-w", "-c"]
        } else {
            options
        };
        let mut paths = self.paths(args, 0)?;
        if paths.is_empty() {
            paths.push("-".to_owned());
        }
        let mut rows = Vec::new();
        let mut totals = vec![0usize; options.len()];
        for path in paths {
            let content = if path == "-" {
                stdin.to_vec()
            } else {
                self.read(&path)?.bytes
            };
            let mut row = Vec::new();
            for (index, &option) in options.iter().enumerate() {
                let count = count_input(&content, option);
                if option == "-L" {
                    totals[index] = totals[index].max(count);
                } else {
                    totals[index] += count;
                }
                row.push(count);
            }
            rows.push((row, (path != "-").then_some(path)));
        }
        if rows.len() > 1 {
            rows.push((totals, Some("total".into())));
        }
        let width = if rows.len() == 1 && options.len() == 1 {
            0
        } else {
            rows.iter()
                .flat_map(|(counts, _)| counts)
                .map(|n| n.to_string().len())
                .max()
                .unwrap_or(0)
        };
        let mut result = Segment::default();
        for (row, path) in rows {
            let fields: Vec<_> = row.iter().map(|n| format!("{n:>width$}")).collect();
            result.stdout.extend(fields.join(" ").bytes());
            if let Some(path) = path {
                result.stdout.push(b' ');
                result.stdout.extend(path.bytes());
            }
            result.stdout.push(b'\n');
        }
        Ok(result)
    }

    /// Run one sed program across the chosen input streams or through versioned
    /// in-place edits. A change to a document is a governed text patch.
    fn sed(&mut self, args: &crate::Options<'_>, stdin: &[u8]) -> Result<Segment> {
        let (scripts, offset) = if let Some(scripts) = args.values.get("-e") {
            (scripts.as_slice(), 0)
        } else {
            let script = args.operands.first().ok_or_else(|| {
                ShellError::invalid("sed requires a script, e.g. sed 's/old/new/g' file.")
            })?;
            (std::slice::from_ref(script), 1)
        };
        let mut paths = self.paths(args, offset)?;
        let program = crate::SedProgram::parse(scripts, args.has("-E") || args.has("-r"))?;
        let quiet = args.has("-n");
        let ceiling = self.limits.content_bytes.max(1);
        if args.has("-i") {
            if paths.is_empty() || paths.iter().any(|path| path == "-") {
                return Err(ShellError::invalid(
                    "sed -i requires file paths (it cannot edit stdin).",
                ));
            }
            let mut edited = Vec::new();
            for path in paths {
                if self.sed_in_place(&program, &path, quiet, ceiling)? {
                    edited.push(path);
                }
            }
            return Ok(Segment {
                class: Some("write"),
                result: json!({ "edited": edited }),
                ..Segment::default()
            });
        }
        let mut output = Vec::new();
        if paths.is_empty() {
            paths.push("-".to_owned());
        }
        for path in paths {
            let body = if path == "-" {
                std::borrow::Cow::Borrowed(stdin)
            } else {
                std::borrow::Cow::Owned(self.read(&path)?.bytes)
            };
            if args.has("-s") {
                output.extend(program.run(
                    &body,
                    quiet,
                    ceiling.saturating_sub(output.len()).max(1),
                )?);
            } else {
                if !output.is_empty() && !output.ends_with(b"\n") {
                    output.push(b'\n');
                }
                self.check_pipe(output.len().saturating_add(body.len()))?;
                output.extend(body.as_ref());
            }
        }
        if !args.has("-s") {
            output = program.run(&output, quiet, ceiling)?;
        }
        Ok(Segment {
            stdout: output,
            ..Segment::default()
        })
    }

    fn sed_in_place(
        &mut self,
        program: &crate::SedProgram,
        path: &str,
        quiet: bool,
        ceiling: usize,
    ) -> Result<bool> {
        let plain_file = self.filesystem.is_plain_file_path(path);
        if plain_file {
            self.authorize(path)?;
        } else {
            let root = path.split('/').nth(1).unwrap_or_default();
            if !matches!(root, "docs" | "agents") {
                return Err(ShellError::new(
                    "unsupported",
                    format!(
                        "sed -i cannot edit /{root} paths: they are structured records, not text files."
                    ),
                    json!({
                        "path": path,
                        "suggestion": "Use vfs_edit/vfs_patch with a structured patch for records (tasks, lists, table rows), or sed without -i to preview.",
                    }),
                ));
            }
        }
        let old = self.read(path)?;
        let new = program.run(&old.bytes, quiet, ceiling)?;
        if new == old.bytes {
            return Ok(false);
        }
        if plain_file {
            self.filesystem
                .overwrite(path, &new, old.version.as_deref())?;
        } else {
            if old.bytes.is_empty() {
                return Err(ShellError::new(
                    "unsupported",
                    format!("sed -i cannot edit the empty document {path}."),
                    json!({ "path": path, "suggestion": "Write the first content with vfs_write or vfs_edit." }),
                ));
            }
            let (search, replace) = text_patch(&old.bytes, &new)?;
            #[derive(Serialize)]
            struct Patch<'a> {
                search: &'a str,
                replace: &'a str,
            }
            let encoded = serde_json::to_string(&Patch { search, replace })
                .map_err(|error| ShellError::invalid(error.to_string()))?;
            self.filesystem
                .patch_text(path, &encoded, old.version.as_deref())?;
        }
        Ok(true)
    }

    fn read(&mut self, path: &str) -> Result<crate::Content> {
        let ceiling = self.limits.content_bytes.max(1);
        let content = self.filesystem.read_content(path, ceiling)?;
        if content.bytes.len() > ceiling {
            return Err(ShellError::new(
                "invalid_request",
                format!(
                    "{path} is too large to edit through the VFS ({} bytes; limit {ceiling}).",
                    content.bytes.len()
                ),
                json!({
                    "path": path, "bytes": content.bytes.len(), "max_content_bytes": ceiling,
                    "hint": "Edit a smaller file, or split this content into several files.",
                }),
            ));
        }
        Ok(content)
    }

    fn check_pipe(&self, len: usize) -> Result<()> {
        let ceiling = self.limits.content_bytes.max(1);
        if len <= ceiling {
            return Ok(());
        }
        Err(ShellError::new(
            "invalid_request",
            format!("Pipeline data exceeded the VFS content limit ({ceiling} bytes)."),
            json!({
                "bytes": len, "max_content_bytes": ceiling,
                "hint": "Filter earlier in the pipeline (grep, head, sed -n) or process fewer files per command.",
            }),
        ))
    }

    /// Gate writes before the append read or any storage mutation. Appends
    /// pass back the version from the exact content read.
    fn write_redirect(&mut self, path: &str, mode: RedirectMode, bytes: &[u8]) -> Result<()> {
        self.authorize(path)?;
        if mode == RedirectMode::Append {
            match self.read(path) {
                Ok(mut current) => {
                    if bytes.is_empty() && current.version.is_some() {
                        return Ok(());
                    }
                    current.bytes.extend_from_slice(bytes);
                    return self.filesystem.overwrite(
                        path,
                        &current.bytes,
                        current.version.as_deref(),
                    );
                }
                Err(error) if error.code == "not_found" => {}
                Err(error) => return Err(error),
            }
        }
        self.filesystem.overwrite(path, bytes, None)
    }

    fn authorize(&mut self, path: &str) -> Result<()> {
        self.budget.check_time()?;
        if self.glob_was_cut {
            return Err(ShellError::new(
                "invalid_request",
                "A glob in this command matched more paths than the VFS expands at once, so the write was refused instead of acting on a partial set.",
                json!({
                    "command": self.source,
                    "hint": "Narrow the pattern, or list the matches (ls/find) and mutate them in batches with xargs.",
                }),
            ));
        }
        let subject = self
            .source
            .trim_matches([' ', '\t', '\n', '\r', '\0', '\x0b']);
        self.filesystem.authorize_write(WriteAuthorization {
            mode: self.mode,
            item_key: self.item_key.as_deref(),
            command: self.source,
            subject,
            action_class: self.action_class,
            path,
        })
    }

    fn push_stderr(&mut self, text: &str) {
        if !text.is_empty() {
            self.stderr.push_str(text.trim_end_matches('\n'));
            self.stderr.push('\n');
        }
    }

    fn collect_changes(&mut self) -> Result<Option<Vec<IntendedChange>>> {
        if self.mode == ExecutionMode::DryRun {
            return self.filesystem.intended_changes().map(Some);
        }
        Ok(None)
    }

    fn with_output(
        self,
        mut error: ShellError,
        changes: Result<Option<Vec<IntendedChange>>>,
    ) -> ShellError {
        let (bytes, _) = self.display.finish();
        let stdout = String::from_utf8(bytes).unwrap_or_default();
        let mut data = error.context.as_object().cloned().unwrap_or_default();
        if !stdout.is_empty() {
            data.insert("stdout".into(), json!(stdout));
        }
        if !self.stderr.is_empty() {
            data.insert("stderr".into(), json!(self.stderr));
        }
        if error.code == "approval_required" {
            data.insert("status".into(), json!("pending_approval"));
        } else {
            self.session.last_status = 2;
            data.insert("exit_code".into(), json!(2));
        }
        if let Some(cursor) = self.next_cursor {
            data.insert("next_cursor".into(), Value::String(cursor));
        }
        add_run_artifacts(&mut data, &self.receipts, changes);
        error.context = Value::Object(data);
        error
    }
}

/// Preserve batch and preview progress even when a command or display fails.
fn add_run_artifacts(
    data: &mut Map<String, Value>,
    receipts: &[ItemReceipt],
    changes: Result<Option<Vec<IntendedChange>>>,
) {
    if !receipts.is_empty() {
        data.insert("receipts".into(), json!(receipts));
    }
    match changes {
        Ok(Some(changes)) => {
            data.insert("intended_changes".into(), json!(changes));
        }
        Err(preview_error) => {
            data.insert("preview_error".into(), json!(preview_error));
        }
        Ok(None) => {}
    }
}

fn fatal(error: &ShellError) -> bool {
    matches!(error.code, "approval_required" | "unsupported")
}

/// Echo only recognizes leading n/e/E clusters that started unquoted.
fn echo(args: &[String], literal: &[bool]) -> Vec<u8> {
    let mut newline = true;
    let mut expand = false;
    let mut first = 0;
    for (index, arg) in args.iter().enumerate() {
        let Some(flags) = arg.strip_prefix('-') else {
            break;
        };
        if literal.get(index).copied().unwrap_or(false)
            || flags.is_empty()
            || !flags.bytes().all(|byte| matches!(byte, b'n' | b'e' | b'E'))
        {
            break;
        }
        newline &= !flags.contains('n');
        expand = (expand || flags.contains('e')) && !flags.contains('E');
        first = index + 1;
    }
    let raw = args[first..].join(" ").into_bytes();
    let (mut output, stopped) = if expand {
        escapes(&raw, true)
    } else {
        (raw, false)
    };
    if newline && !stopped {
        output.push(b'\n');
    }
    output
}

/// Return whether the full VFS display marker fit inside the budget.
fn limit_display_read(bytes: &mut Vec<u8>, limit: usize, total_bytes: Option<usize>) -> bool {
    const SUFFIX: &[u8] = b"\n[... truncated]";
    let total = total_bytes.map_or_else(|| "more".to_owned(), |len| len.to_string());
    // At very small budgets PHP displays a fragment of its internal marker
    // and fails to report truncation. Preserve the actual prefix in this case
    // and put the complete diagnostic on a separate line.
    let prefix_limit = limit.checked_sub(SUFFIX.len()).unwrap_or(limit);
    let shown = prefix_limit.min(bytes.len());
    bytes.truncate(shown);
    if !bytes.ends_with(b"\n") {
        bytes.push(b'\n');
    }
    bytes.extend(format!("[truncated at {shown} bytes of {total} — use vfs_read with offset or head/tail/sed -n]\n").bytes());
    true
}

fn number_lines(bytes: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    if bytes.is_empty() {
        return out;
    }
    let bytes = bytes.strip_suffix(b"\n").unwrap_or(bytes);
    for (index, line) in bytes.split(|byte| *byte == b'\n').enumerate() {
        out.extend(format!("{:>6}\t", index + 1).bytes());
        out.extend(line.strip_suffix(b"\r").unwrap_or(line));
        out.push(b'\n');
    }
    out
}

/// NUL-separated text may be displayed. Other binary stdout fails loudly.
fn display_text(bytes: Vec<u8>) -> Result<String> {
    let length = bytes.len();
    let text = String::from_utf8(bytes).ok().filter(|text| {
        !text.trim_matches('\0').contains('\0')
            || !text.bytes().any(|byte| matches!(byte, 1..=8 | 14..=31))
    });
    text.ok_or_else(|| ShellError::new(
        "invalid_request",
        format!("Command output is binary or not valid UTF-8 text ({length} bytes), so it cannot be shown."),
        json!({
            "bytes": length, "stdout": "",
            "hint": "Redirect it to a /files path (> /files/out.bin), or view it with base64 or xxd (e.g. ... | base64, xxd -l 256 file).",
        }),
    ))
}

fn count_input(bytes: &[u8], option: &str) -> usize {
    match option {
        "-l" => bytes.iter().filter(|&&byte| byte == b'\n').count(),
        "-w" => {
            if let Ok(text) = std::str::from_utf8(bytes) {
                text.split_whitespace().count()
            } else {
                bytes
                    .split(u8::is_ascii_whitespace)
                    .filter(|word| !word.is_empty())
                    .count()
            }
        }
        "-m" => std::str::from_utf8(bytes).map_or(bytes.len(), |text| text.chars().count()),
        "-L" => String::from_utf8_lossy(bytes)
            .lines()
            .map(|line| line.chars().count())
            .max()
            .unwrap_or(0),
        _ => bytes.len(),
    }
}

fn sed_backup_suffix(word: &str) -> Option<&str> {
    if let Some(suffix) = word.strip_prefix("--in-place=") {
        return Some(suffix);
    }
    let word = word.strip_prefix('-')?;
    let suffix = word
        .trim_start_matches(['n', 'E', 'r', 's'])
        .strip_prefix('i')?;
    (!suffix.is_empty() && !suffix.bytes().all(|byte| b"nErs".contains(&byte))).then_some(suffix)
}

/// Choose the smallest line-aligned search anchor that occurs once.
fn text_patch<'a>(old: &'a [u8], new: &'a [u8]) -> Result<(&'a str, &'a str)> {
    let common = old.iter().zip(new).take_while(|(a, b)| a == b).count();
    let suffix = old[common..]
        .iter()
        .rev()
        .zip(new[common..].iter().rev())
        .take_while(|(a, b)| a == b)
        .count();
    let mut start = old[..common]
        .iter()
        .rposition(|&byte| byte == b'\n')
        .map_or(0, |i| i + 1);
    let mut end = line_end(old, old.len() - suffix);
    loop {
        let anchor = &old[start..end];
        let tail = old.len() - end;
        if !anchor.is_empty() && unique_bytes(old, anchor) {
            return Ok((
                patch_text(anchor)?,
                patch_text(&new[start..new.len() - tail])?,
            ));
        }
        if start == 0 && end == old.len() {
            return Ok((patch_text(old)?, patch_text(new)?));
        }
        if start > 0 {
            start = old[..start - 1]
                .iter()
                .rposition(|&byte| byte == b'\n')
                .map_or(0, |i| i + 1);
        }
        if end < old.len() {
            end = line_end(old, end);
        }
    }
}

fn line_end(bytes: &[u8], start: usize) -> usize {
    bytes[start..]
        .iter()
        .position(|&byte| byte == b'\n')
        .map_or(bytes.len(), |i| start + i + 1)
}

fn patch_text(bytes: &[u8]) -> Result<&str> {
    std::str::from_utf8(bytes)
        .map_err(|_| ShellError::invalid("sed -i patch must contain UTF-8 text."))
}

fn unique_bytes(haystack: &[u8], needle: &[u8]) -> bool {
    let Some(first) = haystack
        .windows(needle.len())
        .position(|slice| slice == needle)
    else {
        return false;
    };
    !haystack[first + needle.len()..]
        .windows(needle.len())
        .any(|slice| slice == needle)
}

fn listing_truncation(shown: usize, noun: &str, cursor: Option<&str>) -> String {
    let more = shown.saturating_add(1);
    let hint = cursor.map_or_else(
        || "raise maxEntries or narrow the path".to_owned(),
        |cursor| format!("pass cursor \"{cursor}\" or raise maxEntries / narrow the path"),
    );
    format!("[truncated: showed {shown} of ≥{more} {noun} — {hint}]")
}
