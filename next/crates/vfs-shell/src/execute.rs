//! Virtual command dispatch and per-line execution state. File access,
//! permissions and approval requests always go through the app facade.

use crate::printf::escapes;
use crate::redirect::Descriptors;
use crate::{
    Command, CommandSpec, Connector, DisplayBudget, Filesystem, RedirectAuthorization,
    RedirectMode, Reference, STATUS_PLACEHOLDER, ShellError, Stream, normalize_path, parse,
    parse_options, reference, shell_printf,
};
use serde::Serialize;
use serde_json::{Value, json};

type Result<T> = std::result::Result<T, ShellError>;

/// Byte limits used by the executor.
#[derive(Clone, Copy, Debug)]
pub struct Limits {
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
    /// The aggregate display cap discarded bytes.
    pub output_truncated: bool,
    /// Command-specific metadata.
    pub result: Value,
}

/// Execute a command line against the app's workspace-bound VFS.
/// This entry point rejects commands whose dispatcher implementation is
/// pending, even in a conditional branch that would not run.
pub fn execute(
    filesystem: &mut impl Filesystem,
    source: &str,
    cwd: &str,
    limits: Limits,
) -> Result<Execution> {
    filesystem.assert_bound_workspace()?;
    let groups = parse(source)?;
    let registry = reference()?;
    // Invariant: validate every branch before any file operation.
    for command in groups.iter().flat_map(|group| &group.pipeline) {
        preflight(command, registry)?;
    }
    let mut run = Run {
        filesystem,
        cwd: normalize_path(cwd, "/"),
        source,
        limits,
        display: DisplayBudget::new(
            limits.output_bytes,
            limits.configured_output_bytes,
            limits.read_bytes.min(i64::MAX as usize) as i64,
        ),
        stderr: String::new(),
        status: 0,
        class: "browse",
        truncated: false,
    };
    let mut pending: Option<ShellError> = None;
    let mut metadata = json!([]);
    for group in groups {
        if matches!(group.operator, Some(Connector::OnSuccess)) && run.status != 0
            || matches!(group.operator, Some(Connector::OnFailure)) && run.status == 0
        {
            continue;
        }
        if let Some(error) = pending.take() {
            run.push_stderr(&error.message);
        }
        match run.pipeline(&group.pipeline, registry) {
            Ok(pipeline) => {
                pending = pipeline.error;
                metadata = pipeline.result;
                run.display.append(&pipeline.stdout);
            }
            Err(error) => return Err(run.with_output(error)),
        }
    }
    if let Some(error) = pending {
        return Err(run.with_output(error));
    }
    let (stdout, output_truncated) = run.display.finish();
    Ok(Execution {
        ok: true,
        exit_code: run.status,
        cwd: run.cwd,
        class: run.class,
        stdout: display_text(stdout)?,
        stderr: run.stderr,
        truncated: run.truncated,
        output_truncated,
        result: metadata,
    })
}

fn preflight(command: &Command, registry: &Reference) -> Result<()> {
    let (name, spec) = resolve(registry, &command.words[0])?;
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
    if !matches!(name, "echo" | "printf") {
        parse_options(name, spec, words, &command.literal[1..], &command.glob[1..])?;
    }
    if !matches!(
        name,
        "pwd" | "cd" | "echo" | "printf" | "cat" | "wc" | "true" | "false"
    ) {
        return Err(ShellError::new(
            "unsupported",
            format!("The Rust VFS shell does not implement {name} yet."),
            json!({ "command": name, "status": "unported" }),
        ));
    }
    if matches!(name, "cat" | "wc") && command.glob[1..].iter().any(|&active| active) {
        return Err(ShellError::unsupported(
            "Path globbing is not yet implemented in the Rust VFS shell.",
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

struct Run<'a, F> {
    filesystem: &'a mut F,
    cwd: String,
    source: &'a str,
    limits: Limits,
    display: DisplayBudget,
    stderr: String,
    status: u8,
    class: &'static str,
    truncated: bool,
}

struct Segment {
    stdout: Vec<u8>,
    stderr: String,
    status: u8,
    truncated: bool,
    result: Value,
}

impl Default for Segment {
    fn default() -> Self {
        Self {
            stdout: Vec::new(),
            stderr: String::new(),
            status: 0,
            truncated: false,
            result: json!([]),
        }
    }
}

struct Pipeline {
    stdout: Vec<u8>,
    error: Option<ShellError>,
    result: Value,
}

impl<F: Filesystem> Run<'_, F> {
    /// Earlier segment errors become diagnostics. The last status alone
    /// controls the next list group.
    fn pipeline(&mut self, commands: &[Command], registry: &Reference) -> Result<Pipeline> {
        let mut pipeline = Pipeline {
            stdout: Vec::new(),
            error: None,
            result: json!([]),
        };
        for (i, command) in commands.iter().enumerate() {
            let last = i + 1 == commands.len();
            let words: Vec<_> = command
                .words
                .iter()
                .map(|word| word.replace(STATUS_PLACEHOLDER, &self.status.to_string()))
                .collect();
            let redirects: Vec<_> = command
                .redirections
                .iter()
                .cloned()
                .map(|mut redirect| {
                    if redirect.mode != RedirectMode::Merge {
                        redirect.path = normalize_path(&redirect.path, &self.cwd);
                    }
                    redirect
                })
                .collect();
            let descriptor = Descriptors::resolve(&redirects);
            let input = match redirects.iter().rfind(|r| r.stream == Stream::Stdin) {
                Some(r) if r.path == "/dev/null" => Ok(Vec::new()),
                Some(r) => self.read(&r.path).map(|file| file.bytes),
                None => Ok(command.stdin.as_ref().map_or_else(
                    || std::mem::take(&mut pipeline.stdout),
                    |text| text.as_bytes().to_vec(),
                )),
            };
            let (name, spec) = resolve(registry, &words[0])?;
            let result = input.and_then(|stdin| {
                self.dispatch(
                    name,
                    spec,
                    command,
                    &words[1..],
                    &stdin,
                    last && descriptor.shows_stdout(),
                )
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
                self.class = match name {
                    "cat" | "wc" => "read",
                    "cd" | "pwd" => "browse",
                    _ => "read-transform",
                };
                self.status = if command.negate {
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

    fn dispatch(
        &mut self,
        name: &str,
        spec: &CommandSpec,
        command: &Command,
        words: &[String],
        stdin: &[u8],
        display: bool,
    ) -> Result<Segment> {
        let mut result = Segment::default();
        match name {
            "pwd" => result.stdout = format!("{}\n", self.cwd).into_bytes(),
            "cd" => {
                if words.len() > 1 {
                    return Err(ShellError::invalid("cd: too many arguments."));
                }
                let path = normalize_path(words.first().map_or("/", String::as_str), &self.cwd);
                self.filesystem.check_directory(&path).map_err(|error| {
                    if error.code == "not_readable" {
                        ShellError::new(
                            "invalid_request",
                            format!("cd: {path}: Not a directory"),
                            json!({ "path": path }),
                        )
                    } else {
                        error
                    }
                })?;
                self.cwd = path;
            }
            "echo" => result.stdout = echo(words, &command.literal[1..]),
            "printf" => result.stdout = shell_printf(words)?,
            "true" => {}
            "false" => result.status = 1,
            "wc" => {
                let args =
                    parse_options(name, spec, words, &command.literal[1..], &command.glob[1..])?;
                return self.wc(&args, stdin);
            }
            "cat" => {
                let args =
                    parse_options(name, spec, words, &command.literal[1..], &command.glob[1..])?;
                return self.cat(&args, stdin, display);
            }
            _ => return Err(ShellError::unsupported(format!("Cannot execute {name}."))),
        }
        Ok(result)
    }

    /// Keep a full read separate from a display read so pipeline or redirected
    /// content never contains display truncation text.
    fn cat(&mut self, args: &crate::Options<'_>, stdin: &[u8], display: bool) -> Result<Segment> {
        let mut segment = Segment::default();
        let mut successes = 0;
        let mut errors = Vec::new();
        if args.operands.is_empty() {
            segment.stdout.extend_from_slice(stdin);
        }
        for &operand in &args.operands {
            let mut chunk = if operand == "-" {
                stdin.to_vec()
            } else {
                let path = normalize_path(operand, &self.cwd);
                match self.read(&path) {
                    Ok(file) => file.bytes,
                    Err(error) if args.operands.len() == 1 || fatal(&error) => return Err(error),
                    Err(error) => {
                        errors.push(error);
                        continue;
                    }
                }
            };
            let limit = self.limits.read_bytes.clamp(1, 2_000_000);
            if display && operand != "-" && chunk.len() > limit {
                segment.truncated |= limit_display_read(&mut chunk, limit);
            }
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
        let fallback = ["-"];
        let operands = if args.operands.is_empty() {
            &fallback[..]
        } else {
            &args.operands
        };
        let mut rows = Vec::new();
        let mut totals = vec![0usize; options.len()];
        for &operand in operands {
            let path = normalize_path(operand, &self.cwd);
            let content = if operand == "-" {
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
            rows.push((row, (operand != "-").then_some(path)));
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
        let subject = self
            .source
            .trim_matches([' ', '\t', '\n', '\r', '\0', '\x0b']);
        self.filesystem.authorize_redirect(RedirectAuthorization {
            command: self.source,
            subject,
            path,
        })?;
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

    fn push_stderr(&mut self, text: &str) {
        if !text.is_empty() {
            self.stderr.push_str(text.trim_end_matches('\n'));
            self.stderr.push('\n');
        }
    }

    fn with_output(self, mut error: ShellError) -> ShellError {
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
            data.insert("exit_code".into(), json!(2));
        }
        error.context = Value::Object(data);
        error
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
fn limit_display_read(bytes: &mut Vec<u8>, limit: usize) -> bool {
    const SUFFIX: &[u8] = b"\n[... truncated]";
    if limit < SUFFIX.len() {
        *bytes = SUFFIX[..limit].to_vec();
        return false;
    }
    let total = bytes.len();
    let shown = limit - SUFFIX.len();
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
