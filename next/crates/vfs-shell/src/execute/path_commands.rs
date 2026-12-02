//! Virtual path, environment, clock and predicate commands. All observations
//! use the active VFS binding instead of the host process environment.

use super::{
    CommandContext, Result, Run, Segment,
    mutation::{leaf, output},
    registry,
};
use crate::{FileKind, ShellError, normalize_path};
use chrono::{DateTime, FixedOffset, NaiveDate, NaiveDateTime, SecondsFormat, Utc};
use serde_json::json;

pub(super) fn dispatch(cx: &mut CommandContext<'_, '_>) -> Result<Segment> {
    match cx.name {
        "test" => return test(cx),
        "env" | "printenv" => return env(cx),
        _ => {}
    }
    let args = registry::args(cx.name, cx.spec, cx.argv, cx.literal, cx.glob)?;
    let operand = args.operands.first().copied();
    let required =
        || operand.ok_or_else(|| ShellError::invalid(format!("{} requires a path.", cx.name)));
    let lines = match cx.name {
        "date" => vec![date(cx, &args)?],
        "basename" => {
            let name = leaf(required()?);
            let name = if name.is_empty() || name == "0" {
                "/"
            } else {
                name
            };
            let name = args
                .operands
                .get(1)
                .filter(|suffix| !suffix.is_empty() && **suffix != name)
                .and_then(|suffix| name.strip_suffix(suffix))
                .unwrap_or(name);
            vec![name.to_owned()]
        }
        "dirname" => {
            let path = required()?.trim_end_matches('/');
            let name = if path.is_empty() {
                "/"
            } else if let Some((parent, _)) = path.rsplit_once('/') {
                let parent = parent.trim_end_matches('/');
                if parent.is_empty() { "/" } else { parent }
            } else {
                "."
            };
            vec![name.to_owned()]
        }
        "readlink" => {
            let path = normalize_path(required()?, &cx.run.session.cwd);
            if args.has("-e") {
                cx.run.filesystem.stat(&path)?;
            }
            if args.has("-n") {
                return Ok(Segment {
                    stdout: path.into_bytes(),
                    class: Some("browse"),
                    ..Segment::default()
                });
            }
            vec![path]
        }
        _ => {
            let mut paths = Vec::new();
            let operands = if args.operands.is_empty() {
                &["."][..]
            } else {
                &args.operands
            };
            for operand in operands {
                let path = normalize_path(operand, &cx.run.session.cwd);
                if args.has("-e") {
                    cx.run.filesystem.stat(&path)?;
                }
                paths.push(path);
            }
            paths
        }
    };
    Ok(output(lines, "browse"))
}

/// Environment values are drawn from the invocation binding and session.
fn env(cx: &mut CommandContext<'_, '_>) -> Result<Segment> {
    if cx
        .argv
        .iter()
        .any(|arg| arg.starts_with('-') || arg.contains('='))
    {
        return Err(ShellError::new(
            "unsupported",
            "env assignment, options, and command execution forms are not supported in VFS commands.",
            json!({"suggestion":"The VFS has no variables; use literal values, or Code Mode (code_exec)."}),
        ));
    }
    if cx.argv.len() > 1 {
        return Err(ShellError::invalid(
            "env accepts at most one variable name.",
        ));
    }
    let (workspace, agent) = cx.run.filesystem.shell_identity().unwrap_or_default();
    let values = [
        ("VFS", "OpenCompany"),
        ("PWD", cx.run.session.cwd.as_str()),
        ("WORKSPACE_ID", workspace),
        ("AGENT_ID", agent),
    ];
    if let Some(name) = cx.argv.first() {
        let value = values.into_iter().find(|(key, _)| key == name);
        let mut result = output(
            value
                .map(|(_, value)| value.to_owned())
                .into_iter()
                .collect(),
            "browse",
        );
        result.status = u8::from(value.is_none());
        Ok(result)
    } else {
        Ok(output(
            values
                .into_iter()
                .map(|(key, value)| format!("{key}={value}"))
                .collect(),
            "browse",
        ))
    }
}

/// Parse supported absolute dates without inheriting the process timezone.
fn date(cx: &mut CommandContext<'_, '_>, args: &crate::Options<'_>) -> Result<String> {
    let now = DateTime::<Utc>::from(cx.run.filesystem.now());
    let mut date = if let Some(raw) = args.value("-d") {
        DateTime::parse_from_rfc3339(raw)
            .or_else(|_| DateTime::parse_from_rfc2822(raw))
            .or_else(|_| DateTime::parse_from_str(raw, "%Y-%m-%d %H:%M:%S %:z"))
            .ok()
            .or_else(|| {
                NaiveDateTime::parse_from_str(raw, "%Y-%m-%d %H:%M:%S")
                    .ok()
                    .or_else(|| {
                        NaiveDate::parse_from_str(raw, "%Y-%m-%d")
                            .ok()?
                            .and_hms_opt(0, 0, 0)
                    })
                    .map(|date| date.and_utc().fixed_offset())
            })
            .ok_or_else(|| ShellError::invalid(format!("date: invalid date \"{raw}\".")))?
    } else {
        now.fixed_offset()
    };
    if args.has("-u") {
        date = date.to_utc().fixed_offset();
    }
    let mut format = None;
    for operand in &args.operands {
        format = Some(operand.strip_prefix('+').ok_or_else(|| {
            ShellError::new(
                "invalid_request",
                format!("date: setting the date is not supported (\"{operand}\")."),
                json!({"hint":"Use +FORMAT, e.g. date +%Y-%m-%d"}),
            )
        })?);
    }
    Ok(if let Some(format) = format {
        substitutions(format, |code| match code {
            'Z' if args.has("-u") || date.offset().local_minus_utc() == 0 => Some("UTC".into()),
            'Z' => Some(date.format("%:z").to_string()),
            'Y' | 'm' | 'd' | 'H' | 'M' | 'S' | 'F' | 'T' | 's' | 'a' | 'A' | 'b' | 'B' | 'z'
            | 'j' | 'u' | 'y' | 'e' | 'D' | 'R' | 'n' | 't' | '%' => Some(format_date(&date, code)),
            _ => None,
        })
    } else if args.has("-I") {
        date.format("%F").to_string()
    } else if args.has("-R") {
        date.to_rfc2822()
    } else {
        date.to_rfc3339_opts(SecondsFormat::Secs, false)
    })
}

fn format_date(date: &DateTime<FixedOffset>, code: char) -> String {
    date.format(&format!("%{code}")).to_string()
}

/// Substitute only known percent tokens, preserving unknown format letters.
pub(super) fn substitutions(
    format: &str,
    mut substitution: impl FnMut(char) -> Option<String>,
) -> String {
    let mut out = String::new();
    let mut chars = format.chars();
    while let Some(c) = chars.next() {
        if c != '%' {
            out.push(c);
        } else if let Some(next) = chars.next() {
            if let Some(value) = substitution(next) {
                out.push_str(&value);
            } else {
                out.push('%');
                out.push(next);
            }
        } else {
            out.push('%');
        }
    }
    out
}

/// Evaluate the conditional grammar, returning ordinary shell status for a
/// false or malformed expression. Resource errors retain their own code.
fn test(cx: &mut CommandContext<'_, '_>) -> Result<Segment> {
    let words = if cx.invocation == "[" {
        match cx.argv.split_last() {
            Some((end, args)) if end == "]" => args,
            _ => {
                return Err(ShellError::new(
                    "invalid_request",
                    "[: missing closing ].",
                    json!({"hint":"Write [ EXPR ] with spaces, e.g. [ -f /files/x ]."}),
                ));
            }
        }
    } else {
        cx.argv
    };
    let mut parser = Predicate {
        run: cx.run,
        words,
        index: 0,
    };
    let result = if words.is_empty() {
        Ok(false)
    } else {
        parser.or(0).and_then(|value| {
            if let Some(word) = parser.peek() {
                Err(ShellError::invalid(format!(
                    "test: unexpected argument \"{word}\"."
                )))
            } else {
                Ok(value)
            }
        })
    };
    let (status, stderr) = match result {
        Ok(value) => (u8::from(!value), String::new()),
        Err(error) if error.code == "invalid_request" => (2, error.message),
        Err(error) => return Err(error),
    };
    Ok(Segment {
        status,
        stderr,
        class: Some("browse"),
        ..Segment::default()
    })
}

struct Predicate<'a, 'run> {
    run: &'a mut Run<'run>,
    words: &'a [String],
    index: usize,
}

impl Predicate<'_, '_> {
    fn peek(&self) -> Option<&str> {
        self.words.get(self.index).map(String::as_str)
    }

    fn take(&mut self, word: &str) -> bool {
        if self.peek() == Some(word) {
            self.index += 1;
            return true;
        }
        false
    }

    fn or(&mut self, depth: usize) -> Result<bool> {
        let mut left = self.and(depth)?;
        while self.take("-o") {
            left |= self.and(depth)?;
        }
        Ok(left)
    }

    fn and(&mut self, depth: usize) -> Result<bool> {
        let mut left = self.atom(depth)?;
        while self.take("-a") {
            left &= self.atom(depth)?;
        }
        Ok(left)
    }

    /// Bound nesting before recursive descent and charge the same script
    /// meter for each primary that may inspect resource metadata.
    fn atom(&mut self, depth: usize) -> Result<bool> {
        if depth >= 128 {
            return Err(ShellError::invalid("test: expression nested too deeply."));
        }
        self.run.budget.step()?;
        if self.peek() == Some("!") && self.words.len() > self.index + 1 {
            self.index += 1;
            return self.atom(depth + 1).map(|value| !value);
        }
        if self.take("(") {
            let value = self.or(depth + 1)?;
            if self.take(")") {
                return Ok(value);
            }
            return Err(ShellError::invalid("test: missing )."));
        }
        let words = &self.words[self.index..];
        let first = words
            .first()
            .ok_or_else(|| ShellError::invalid("test: missing argument."))?;
        if let [a, operation, b, ..] = words {
            let result = match operation.as_str() {
                "=" | "==" => Some(a == b),
                "!=" => Some(a != b),
                "<" => Some(a < b),
                ">" => Some(a > b),
                "-eq" | "-ne" | "-lt" | "-le" | "-gt" | "-ge" => {
                    let integer = |raw: &str| raw.trim().parse::<i64>().ok();
                    let (Some(a_num), Some(b_num)) = (integer(a), integer(b)) else {
                        return Err(ShellError::invalid(format!(
                            "test: integer expression expected: \"{a}\" {operation} \"{b}\"."
                        )));
                    };
                    Some(match operation.as_str() {
                        "-eq" => a_num == b_num,
                        "-ne" => a_num != b_num,
                        "-lt" => a_num < b_num,
                        "-le" => a_num <= b_num,
                        "-gt" => a_num > b_num,
                        _ => a_num >= b_num,
                    })
                }
                _ => None,
            };
            if let Some(result) = result {
                self.index += 3;
                return Ok(result);
            }
        }
        if let Some(second) = words.get(1) {
            match first.as_str() {
                "-z" | "-n" => {
                    self.index += 2;
                    return Ok(second.is_empty() == (first == "-z"));
                }
                "-r" | "-w" | "-x" | "-L" | "-h" => {
                    return Err(ShellError::new(
                        "unsupported",
                        format!("test {first} is not supported in the VFS."),
                        json!({"suggestion":"Use test -e/-f/-d/-s; read capabilities with stat PATH."}),
                    ));
                }
                "-e" | "-f" | "-d" | "-s" => {
                    self.index += 2;
                    let path = normalize_path(second, &self.run.session.cwd);
                    return match self.run.filesystem.stat(&path) {
                        Ok(entry) => Ok(match first.as_str() {
                            "-f" => entry.kind == FileKind::File,
                            "-d" => entry.kind == FileKind::Directory,
                            "-s" => entry.size.is_some_and(|size| size > 0),
                            _ => true,
                        }),
                        Err(error)
                            if matches!(
                                error.code,
                                "not_found" | "permission_denied" | "not_readable"
                            ) =>
                        {
                            Ok(false)
                        }
                        Err(error) => Err(error),
                    };
                }
                _ => {}
            }
        }
        self.index += 1;
        Ok(!first.is_empty())
    }
}
