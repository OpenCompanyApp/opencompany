//! Quote-aware lexer for virtual command lists, pipelines, and redirections.

use crate::{
    Connector, Group, Redirect, RedirectMode, ShellError, SimpleCommand as Command, Stream,
};
use serde_json::json;
use std::mem;

/// Marker for the previous pipeline's status, substituted by execution.
pub const STATUS_PLACEHOLDER: &str = "\0VFS_STATUS\0";
const CODE_MODE_HINT: &str =
    "Use literal values, xargs for loops, or Code Mode (code_exec) for scripting.";
const TARGET_HINT: &str = "Write the target directly after the operator, e.g. > /files/out.txt.";
const BACKTICK_ERROR: &str = "Backtick command substitution is not supported in VFS commands.";

type Result<T> = std::result::Result<T, ShellError>;

/// Parse a UTF-8 command line without consulting either filesystem.
///
/// Malformed supported syntax produces an invalid-request error. Syntax that
/// would require a host interpreter produces an unsupported-feature error.
pub fn parse(input: &str) -> Result<Vec<Group>> {
    Lexer {
        input,
        ..Lexer::default()
    }
    .run()
}

/// Parser state for a simple command that can still receive words and stdin.
#[derive(Default)]
struct Draft {
    words: Vec<String>,
    literal: Vec<bool>,
    glob: Vec<bool>,
    redirections: Vec<Redirect>,
    stdin: Option<String>,
    negate: bool,
    herd: Option<usize>,
}

impl Draft {
    fn is_empty(&self) -> bool {
        self.words.is_empty()
            && self.redirections.is_empty()
            && self.stdin.is_none()
            && !self.negate
    }
}

/// A word still being collected. An empty quoted span starts a real word.
#[derive(Default)]
struct Word {
    bytes: Vec<u8>,
    started: bool,
    literal: bool,
    glob: bool,
}

impl Word {
    fn extend(&mut self, bytes: &[u8], literal: bool) {
        if !self.started {
            self.started = true;
            self.literal = literal;
        }
        self.bytes.extend_from_slice(bytes);
    }
}

/// An operator waiting for its target.
enum Target {
    Path(Stream, RedirectMode, &'static str),
    HereString,
    Heredoc { strip_tabs: bool },
}

/// Heredoc input is queued until the next unquoted newline. Owners are looked
/// up by slot because a command can close before its body starts.
struct Heredoc {
    delimiter: String,
    strip_tabs: bool,
    slot: usize,
}

#[derive(Default)]
struct Lexer<'a> {
    input: &'a str,
    position: usize,
    command_start: usize,
    groups: Vec<Group>,
    pipeline: Vec<Command>,
    group_operator: Option<Connector>,
    awaiting_command: Option<&'static str>,
    draft: Draft,
    word: Word,
    pending: Option<Target>,
    redirect_both: bool,
    heredocs: Vec<Heredoc>,
    owners: Vec<Option<(usize, usize)>>,
}

impl Lexer<'_> {
    /// Scan bytewise to preserve source spans and the PHP quote masks.
    fn run(mut self) -> Result<Vec<Group>> {
        while let Some(byte) = self.peek(0) {
            match byte {
                b' ' | b'\t' | b'\r' => {
                    self.finish_word()?;
                    self.position += 1;
                }
                b'\n' => {
                    self.finish_word()?;
                    self.position += 1;
                    self.read_heredocs()?;
                    // An operator at end of line continues on the next line.
                    if self.awaiting_command.is_none() || !self.draft.is_empty() {
                        self.end_group(Some(Connector::Always))?;
                    }
                }
                b'#' if !self.word.started => {
                    let remainder = &self.input[self.position..];
                    self.position += remainder.find('\n').unwrap_or(remainder.len());
                }
                b'\\' => self.read_escape()?,
                b'\'' => self.read_single_quote()?,
                b'"' => self.read_double_quote()?,
                b'`' => {
                    return Err(ShellError::suggestion(
                        BACKTICK_ERROR,
                        format!(
                            "Run the inner command first and use its output literally, or pipe it with xargs. {CODE_MODE_HINT}"
                        ),
                    ));
                }
                b'$' if self.read_dollar(false)? => {}
                b';' => {
                    if self.peek(1) == Some(b';') {
                        return Err(ShellError::hint(
                            "Syntax error near `;;` (an empty command between separators).",
                            "Use a single ; between commands.",
                        ));
                    }
                    self.finish_word()?;
                    self.position += 1;
                    self.end_group(Some(Connector::Always))?;
                }
                b'&' => self.read_ampersand()?,
                b'|' => self.read_pipe()?,
                b'(' | b')' => {
                    return Err(ShellError::suggestion(
                        "Subshell syntax is not supported in VFS commands.",
                        format!(
                            "Use ; or && to sequence commands, quote literal parentheses, or escape them (find \\( ... \\)). {CODE_MODE_HINT}"
                        ),
                    ));
                }
                b'<' | b'>' => self.read_redirection(byte)?,
                _ => {
                    self.word.glob |= matches!(byte, b'*' | b'?' | b'[');
                    self.word.extend(&[byte], false);
                    self.position += 1;
                }
            }
        }
        self.finish_word()?;
        if let Some(first) = self.heredocs.first() {
            return Err(ShellError::hint(
                format!(
                    "Heredoc body is missing: put the content on the lines after the command and end it with a line containing only {}.",
                    first.delimiter
                ),
                "Example: cat <<'EOF' > /files/note.md (newline) text (newline) EOF",
            ));
        }
        if let Some(operator) = self.awaiting_command.filter(|_| self.draft.is_empty()) {
            return Err(missing_after(operator));
        }
        self.end_group(None)?;
        Ok(self.groups)
    }

    fn peek(&self, ahead: usize) -> Option<u8> {
        self.input.as_bytes().get(self.position + ahead).copied()
    }

    fn read_escape(&mut self) -> Result<()> {
        let next = self.peek(1).ok_or_else(|| {
            ShellError::hint(
                "Trailing backslash at end of command.",
                r#"Remove the backslash or quote it as "\\"."#,
            )
        })?;
        self.position += 2;
        if next != b'\n' {
            self.word.extend(&[next], true);
        }
        Ok(())
    }

    fn read_single_quote(&mut self) -> Result<()> {
        let start = self.position + 1;
        let remainder = &self.input[start..];
        let length = remainder.find('\'').ok_or_else(|| {
            ShellError::hint(
                "Unterminated single quote.",
                "Close the quote, or use double quotes when the text itself contains a single quote.",
            )
        })?;
        self.word.extend(&remainder.as_bytes()[..length], true);
        self.position = start + length + 1;
        Ok(())
    }

    /// Within double quotes, only the shell-specific escapes lose their slash.
    fn read_double_quote(&mut self) -> Result<()> {
        self.word.extend(&[], true);
        self.position += 1;
        while let Some(byte) = self.peek(0) {
            match byte {
                b'"' => {
                    self.position += 1;
                    return Ok(());
                }
                b'\\' => match self.peek(1) {
                    Some(b'\n') => self.position += 2,
                    Some(next @ (b'"' | b'\\' | b'$' | b'`')) => {
                        self.word.bytes.push(next);
                        self.position += 2;
                    }
                    _ => {
                        self.word.bytes.push(byte);
                        self.position += 1;
                    }
                },
                b'`' => return Err(ShellError::suggestion(BACKTICK_ERROR, CODE_MODE_HINT)),
                b'$' if self.read_dollar(true)? => {}
                _ => {
                    self.word.bytes.push(byte);
                    self.position += 1;
                }
            }
        }
        Err(ShellError::hint(
            "Unterminated double quote.",
            r#"Close the quote; escape literal double quotes inside it as \"."#,
        ))
    }

    /// Only the status parameter expands. A dollar before punctuation or a
    /// digit can still be literal text.
    fn read_dollar(&mut self, quoted: bool) -> Result<bool> {
        match self.peek(1) {
            Some(b'?') => {
                self.word.extend(STATUS_PLACEHOLDER.as_bytes(), quoted);
                self.position += 2;
                Ok(true)
            }
            Some(b'(') => Err(ShellError::suggestion(
                "Command substitution $(...) is not supported in VFS commands.",
                format!(
                    "Run the inner command first and use its output literally, or pipe it into xargs. {CODE_MODE_HINT}"
                ),
            )),
            Some(b'{' | b'_' | b'A'..=b'Z' | b'a'..=b'z') => Err(ShellError::suggestion(
                "Shell variables are not supported in VFS commands.",
                format!(
                    "{CODE_MODE_HINT} Quote the text with single quotes if the $ is literal (e.g. awk '{{print $1}}')."
                ),
            )),
            _ => Ok(false),
        }
    }

    fn read_ampersand(&mut self) -> Result<()> {
        match self.peek(1) {
            Some(b'&') => {
                self.finish_word()?;
                self.position += 2;
                self.end_group(Some(Connector::OnSuccess))
            }
            Some(b'>') => {
                self.finish_word()?;
                let append = self.peek(2) == Some(b'>');
                self.position += if append { 3 } else { 2 };
                self.pending = Some(if append {
                    Target::Path(Stream::Stdout, RedirectMode::Append, "&>>")
                } else {
                    Target::Path(Stream::Stdout, RedirectMode::Overwrite, "&>")
                });
                self.redirect_both = true;
                Ok(())
            }
            _ => Err(ShellError::suggestion(
                "Background execution with & is not supported in VFS commands.",
                "Commands run synchronously; drop the trailing &.",
            )),
        }
    }

    fn read_pipe(&mut self) -> Result<()> {
        self.finish_word()?;
        match self.peek(1) {
            Some(b'|') => {
                self.position += 2;
                return self.end_group(Some(Connector::OnFailure));
            }
            Some(b'&') => {
                self.merge(Stream::Stderr, "1");
                self.position += 2;
            }
            _ => self.position += 1,
        }
        self.end_command("|")?;
        self.awaiting_command = Some("|");
        Ok(())
    }

    /// A descriptor is only recognized when adjacent and completely unquoted.
    fn read_redirection(&mut self, operator: u8) -> Result<()> {
        let fd = if self.word.started
            && !self.word.literal
            && !self.word.bytes.is_empty()
            && self.word.bytes.iter().all(u8::is_ascii_digit)
        {
            let digits = mem::take(&mut self.word).bytes;
            Some(
                std::str::from_utf8(&digits)
                    .ok()
                    .and_then(|digits| digits.parse::<i64>().ok())
                    .unwrap_or(i64::MAX),
            )
        } else {
            self.finish_word()?;
            None
        };
        if self.pending.is_some() {
            return Err(ShellError::hint(
                "Redirection requires a target path.",
                TARGET_HINT,
            ));
        }
        if operator == b'<' {
            self.read_input_redirect(fd.unwrap_or(0))
        } else {
            self.read_output_redirect(fd.unwrap_or(1))
        }
    }

    fn read_input_redirect(&mut self, fd: i64) -> Result<()> {
        if fd != 0 {
            return Err(ShellError::suggestion(
                format!("Unsupported file descriptor redirection: {fd}<"),
                "Only stdin (<), stdout (>, 1>), and stderr (2>) are supported.",
            ));
        }
        let (target, consumed) = match (self.peek(1), self.peek(2)) {
            (Some(b'('), _) => {
                return Err(ShellError::suggestion(
                    "Process substitution is not supported in VFS commands.",
                    format!(
                        "Write intermediate output to a /files path first, then compare files. {CODE_MODE_HINT}"
                    ),
                ));
            }
            (Some(b'<'), Some(b'<')) => (Target::HereString, 3),
            (Some(b'<'), Some(b'-')) => (Target::Heredoc { strip_tabs: true }, 3),
            (Some(b'<'), _) => (Target::Heredoc { strip_tabs: false }, 2),
            (Some(b'&'), _) => {
                return Err(ShellError::unsupported(
                    "Input descriptor duplication (<&) is not supported in VFS commands.",
                ));
            }
            _ => (Target::Path(Stream::Stdin, RedirectMode::Read, "<"), 1),
        };
        self.pending = Some(target);
        self.position += consumed;
        Ok(())
    }

    fn read_output_redirect(&mut self, fd: i64) -> Result<()> {
        if fd > 2 {
            return Err(ShellError::suggestion(
                format!("Unsupported file descriptor redirection: {fd}>"),
                "Only stdout (>, 1>) and stderr (2>) can be redirected.",
            ));
        }
        let stream = if fd == 2 {
            Stream::Stderr
        } else {
            Stream::Stdout
        };
        match self.peek(1) {
            Some(b'&') => self.read_descriptor_duplication(fd, stream),
            Some(b'>') => {
                self.position += 2;
                let spelling = if fd == 2 { "2>>" } else { ">>" };
                self.pending = Some(Target::Path(stream, RedirectMode::Append, spelling));
                Ok(())
            }
            next => {
                self.position += if next == Some(b'|') { 2 } else { 1 };
                let spelling = if fd == 2 { "2>" } else { ">" };
                self.pending = Some(Target::Path(stream, RedirectMode::Overwrite, spelling));
                Ok(())
            }
        }
    }

    fn read_descriptor_duplication(&mut self, fd: i64, stream: Stream) -> Result<()> {
        self.position += 2;
        let start = self.position;
        while self.peek(0).is_some_and(|byte| byte.is_ascii_digit()) {
            self.position += 1;
        }
        let target = &self.input[start..self.position];
        match target {
            "" if self.peek(0) == Some(b'-') => Err(ShellError::unsupported(
                "Closing descriptors (>&-) is not supported in VFS commands.",
            )),
            "" => {
                self.pending = Some(Target::Path(Stream::Stdout, RedirectMode::Overwrite, ">&"));
                self.redirect_both = true;
                Ok(())
            }
            "1" | "2" => {
                if fd.to_string() != target {
                    self.merge(stream, target);
                }
                Ok(())
            }
            _ => Err(ShellError::suggestion(
                format!("Unsupported file descriptor redirection: {fd}>&{target}"),
                "Use 2>&1 to merge stderr into stdout or >&2 to send stdout to stderr.",
            )),
        }
    }

    fn merge(&mut self, stream: Stream, descriptor: &str) {
        self.draft.redirections.push(Redirect {
            stream,
            mode: RedirectMode::Merge,
            path: format!("&{descriptor}"),
        });
    }

    /// Bind a completed word to its pending redirection or to argv.
    fn finish_word(&mut self) -> Result<()> {
        if !self.word.started {
            return Ok(());
        }
        let word = mem::take(&mut self.word);
        let text = String::from_utf8(word.bytes)
            .map_err(|_| ShellError::invalid("Command word is not valid UTF-8."))?;
        match self.pending.take() {
            Some(Target::HereString) => {
                self.draft.stdin = Some(format!("{text}\n"));
                self.draft.herd = None;
            }
            Some(Target::Heredoc { strip_tabs }) => {
                let slot = self.owners.len();
                self.heredocs.push(Heredoc {
                    delimiter: text,
                    strip_tabs,
                    slot,
                });
                self.owners.push(None);
                self.draft.herd = Some(slot);
                self.draft.stdin = Some(String::new());
            }
            Some(Target::Path(stream, mode, _)) => {
                self.draft.redirections.push(Redirect {
                    stream,
                    mode,
                    path: text,
                });
                if mem::take(&mut self.redirect_both) {
                    self.merge(Stream::Stderr, "1");
                }
            }
            None => {
                if self.draft.words.is_empty() && !word.literal {
                    if text == "!" && !self.draft.negate {
                        self.draft.negate = true;
                        return Ok(());
                    }
                    assert_supported_command_word(&text)?;
                }
                self.draft.words.push(text);
                self.draft.literal.push(word.literal);
                self.draft.glob.push(word.glob);
                self.awaiting_command = None;
            }
        }
        Ok(())
    }

    fn assert_no_pending(&self) -> Result<()> {
        match self.pending {
            Some(Target::Path(_, _, spelling)) => Err(ShellError::hint(
                format!("Redirection {spelling} requires a target path."),
                TARGET_HINT,
            )),
            Some(Target::Heredoc { .. }) => Err(ShellError::invalid(
                "Heredoc << requires a delimiter word, e.g. <<'EOF'.",
            )),
            Some(Target::HereString) => Err(ShellError::invalid(
                "Here-string <<< requires a word, e.g. <<< \"text\".",
            )),
            None => Ok(()),
        }
    }

    /// Close a simple command and associate its queued input, if any.
    fn end_command(&mut self, terminator: &str) -> Result<()> {
        self.assert_no_pending()?;
        if self.draft.is_empty() {
            return Err(ShellError::invalid(format!(
                "Missing command before {terminator}."
            )));
        }
        if self.draft.words.is_empty() {
            return Err(ShellError::hint(
                "Redirection without a command.",
                "Use `cat <<EOF > path` or `printf \"\" > path` to write a file.",
            ));
        }
        let Draft {
            words,
            literal,
            glob,
            redirections,
            stdin,
            negate,
            herd,
        } = mem::take(&mut self.draft);
        let source = self.input[self.command_start..self.position]
            .trim_matches([' ', '\t', '\n', '\r', '\0', '\x0b'])
            .trim_end_matches([' ', '\t', '\n', '|', '&', ';'])
            .to_owned();
        self.command_start = self.position;
        if let Some(owner) = herd.and_then(|slot| self.owners.get_mut(slot)) {
            *owner = Some((self.groups.len(), self.pipeline.len()));
        }
        self.pipeline.push(Command {
            words,
            literal,
            glob,
            redirections,
            stdin: if herd.is_some() { None } else { stdin },
            negate,
            source,
        });
        Ok(())
    }

    /// Blank statements end only unconditional lists. A conditional operator
    /// must have commands on both sides.
    fn end_group(&mut self, next: Option<Connector>) -> Result<()> {
        self.assert_no_pending()?;
        if self.draft.is_empty() {
            if let Some(operator) = self.awaiting_command {
                return Err(missing_after(operator));
            }
            if self.pipeline.is_empty() {
                if let Some(operator @ (Connector::OnSuccess | Connector::OnFailure)) = next {
                    return Err(ShellError::invalid(format!(
                        "Missing command before {}.",
                        operator.token()
                    )));
                }
                self.command_start = self.position;
                return Ok(());
            }
        } else {
            self.end_command(next.map_or(";", Connector::token))?;
        }
        self.groups.push(Group {
            operator: self.group_operator,
            pipeline: mem::take(&mut self.pipeline),
        });
        self.group_operator = next;
        if let Some(operator @ (Connector::OnSuccess | Connector::OnFailure)) = next {
            self.awaiting_command = Some(operator.token());
        }
        Ok(())
    }

    /// Consume heredocs in declaration order. The terminator comparison is
    /// exact after CR removal and optional leading-tab removal.
    fn read_heredocs(&mut self) -> Result<()> {
        for heredoc in mem::take(&mut self.heredocs) {
            let mut body = String::new();
            loop {
                let remainder = &self.input[self.position..];
                if remainder.is_empty() {
                    return Err(ShellError::new(
                        "invalid_request",
                        format!(
                            "Heredoc is not terminated: add a line containing only {}.",
                            heredoc.delimiter
                        ),
                        json!({ "delimiter": heredoc.delimiter }),
                    ));
                }
                let line = if let Some(end) = remainder.find('\n') {
                    self.position += end + 1;
                    &remainder[..end]
                } else {
                    self.position = self.input.len();
                    remainder
                };
                let line = line.trim_end_matches('\r');
                let text = if heredoc.strip_tabs {
                    line.trim_start_matches('\t')
                } else {
                    line
                };
                if text == heredoc.delimiter {
                    break;
                }
                body.push_str(text);
                body.push('\n');
            }
            self.attach_heredoc(heredoc.slot, body);
        }
        Ok(())
    }

    fn attach_heredoc(&mut self, slot: usize, body: String) {
        if self.draft.herd == Some(slot) {
            self.draft.herd = None;
            self.draft.stdin = Some(body);
            return;
        }
        if let Some((group, segment)) = self.owners.get(slot).copied().flatten() {
            let pipeline = if group == self.groups.len() {
                Some(&mut self.pipeline)
            } else {
                self.groups.get_mut(group).map(|group| &mut group.pipeline)
            };
            if let Some(command) = pipeline.and_then(|pipeline| pipeline.get_mut(segment)) {
                command.stdin = Some(body);
            }
        }
    }
}

fn missing_after(operator: &str) -> ShellError {
    ShellError::invalid(format!("Missing command after {operator}."))
}

/// Reject syntax the virtual shell cannot execute before dispatch sees it.
fn assert_supported_command_word(word: &str) -> Result<()> {
    match word {
        "if" | "then" | "else" | "elif" | "fi" | "for" | "while" | "until" | "do" | "done"
        | "case" | "esac" | "function" | "select" => Err(ShellError::suggestion(
            format!("Shell control flow ({word}) is not supported in VFS commands."),
            "Chain commands with && / || / ;, loop with `... | xargs -I{} cmd {}`, test conditions with `test` or `[ ]`, or use Code Mode (code_exec) for real scripts.",
        )),
        "{" | "}" | "[[" => Err(ShellError::suggestion(
            format!("Shell grouping ({word}) is not supported in VFS commands."),
            format!("Use ; or && to sequence commands and `[ ... ]` for tests. {CODE_MODE_HINT}"),
        )),
        _ if word.split_once('=').is_some_and(|(name, _)| {
            let mut bytes = name.bytes();
            bytes
                .next()
                .is_some_and(|byte| byte.is_ascii_alphabetic() || byte == b'_')
                && bytes.all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
        }) =>
        {
            Err(ShellError::suggestion(
                "Shell variable assignment is not supported in VFS commands.",
                CODE_MODE_HINT,
            ))
        }
        _ => Ok(()),
    }
}
