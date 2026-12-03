//! Bounded sed programs over virtual input bytes. Mounts own all I/O.

mod parser;

use crate::ShellError;
use pcre2::bytes::{Captures, Regex};
use serde_json::json;

type Result<T> = std::result::Result<T, ShellError>;

const MAX_STEPS: usize = 2_000_000;
const GROWTH_HINT: &str = "The script grows text without bound (e.g. a repeated s/a/aa/g or G); simplify it or narrow the input.";

struct Instruction {
    first: Option<Address>,
    second: Option<Address>,
    negate: bool,
    command: Command,
}

enum Address {
    Line(usize),
    Step(usize, usize),
    Plus(usize),
    Last,
    Regex(Pattern),
}

struct Pattern {
    regex: Regex,
    label: String,
    unicode: bool,
    literal: Option<String>,
}

enum Command {
    Block(usize),
    Close,
    Substitute(Substitution),
    Translate(Vec<(char, char)>),
    Text(u8, Vec<u8>),
    Simple(u8),
}

struct Substitution {
    pattern: Pattern,
    replacement: Vec<Replacement>,
    occurrence: usize,
    global: bool,
    print: bool,
}

enum Replacement {
    Literal(Vec<u8>),
    Group(usize),
    Case(u8),
}

/// An immutable parsed program. Each run has independent pattern, hold, and
/// address-range state.
pub struct SedProgram {
    commands: Vec<Instruction>,
}

impl SedProgram {
    /// Parse ordered -e scripts, joining them by a newline.
    pub fn parse(scripts: &[&str], extended: bool) -> Result<Self> {
        Ok(Self {
            commands: parser::parse(&scripts.join("\n"), extended)?,
        })
    }

    /// Edit bytes while bounding pattern space, hold space, output, and work.
    pub fn run(&self, input: &[u8], quiet: bool, max_bytes: usize) -> Result<Vec<u8>> {
        let trailing_newline = input.is_empty() || input.ends_with(b"\n");
        let body = input.strip_suffix(b"\n").unwrap_or(input);
        let lines: Vec<_> = if input.is_empty() {
            Vec::new()
        } else {
            body.split(|&byte| byte == b'\n').collect()
        };
        let limit = max_bytes.max(1);
        let mut steps = 0;
        let mut ranges: Vec<_> = (0..self.commands.len())
            .map(|_| RangeState::default())
            .collect();
        let mut output = Vec::new();
        let mut hold = Vec::new();
        let mut index = 0;
        let mut quit = false;
        while index < lines.len() && !quit {
            let mut pattern = lines[index].to_vec();
            index += 1;
            let mut line = index;
            let mut append = Vec::new();
            let mut deleted = false;
            'restart: loop {
                let mut pc = 0;
                while let Some(instruction) = self.commands.get(pc) {
                    steps += 1;
                    if steps > MAX_STEPS {
                        return Err(ShellError::hint(
                            "sed program exceeded the VFS step budget.",
                            "Simplify the script or narrow the input.",
                        ));
                    }
                    let matched = instruction.selects(
                        &pattern,
                        line,
                        index >= lines.len(),
                        &mut ranges[pc],
                    )? != instruction.negate;
                    let command = &instruction.command;
                    if !matched || matches!(command, Command::Close) {
                        pc = match command {
                            Command::Block(end) => *end + 1,
                            _ => pc + 1,
                        };
                        continue;
                    }
                    // Protect buffers even when no command after this one
                    // would read them before automatic printing.
                    fits(pattern.len(), limit, "pattern space")?;
                    fits(hold.len(), limit, "hold space")?;
                    match command {
                        Command::Block(_) | Command::Close => {}
                        Command::Substitute(subst) => {
                            let (changed, did_replace) = subst.apply(&pattern, limit)?;
                            pattern = changed;
                            if did_replace && subst.print {
                                append_line(&mut output, &pattern, limit)?;
                            }
                        }
                        Command::Translate(map) => {
                            pattern = translate(&pattern, map, limit)?;
                        }
                        Command::Text(b'a', text) => append_line(&mut append, text, limit)?,
                        Command::Text(b'i', text) => append_line(&mut output, text, limit)?,
                        Command::Text(b'c', text) => {
                            if instruction.second.is_none() || !ranges[pc].active {
                                append_line(&mut output, text, limit)?;
                            }
                            deleted = true;
                            break 'restart;
                        }
                        Command::Text(_, _) => {}
                        Command::Simple(b'p') => append_line(&mut output, &pattern, limit)?,
                        Command::Simple(b'P') => {
                            let end = pattern
                                .iter()
                                .position(|&byte| byte == b'\n')
                                .unwrap_or(pattern.len());
                            append_line(&mut output, &pattern[..end], limit)?;
                        }
                        Command::Simple(b'd') => {
                            deleted = true;
                            break 'restart;
                        }
                        Command::Simple(b'D') => {
                            if let Some(newline) = pattern.iter().position(|&byte| byte == b'\n') {
                                pattern.drain(..=newline);
                                append_bytes(&mut output, &append, limit, "output")?;
                                append.clear();
                                continue 'restart;
                            }
                            deleted = true;
                            break 'restart;
                        }
                        Command::Simple(b'q' | b'Q') => {
                            quit = true;
                            deleted = matches!(command, Command::Simple(b'Q'));
                            break 'restart;
                        }
                        Command::Simple(b'=') => {
                            append_line(&mut output, line.to_string().as_bytes(), limit)?
                        }
                        Command::Simple(op @ (b'n' | b'N')) => {
                            let Some(&next) = lines.get(index) else {
                                quit = true;
                                break 'restart;
                            };
                            if *op == b'N' {
                                join_spaces(&mut pattern, next, limit, "pattern space")?;
                            } else {
                                if !quiet {
                                    append_line(&mut output, &pattern, limit)?;
                                }
                                append_bytes(&mut output, &append, limit, "output")?;
                                append.clear();
                                fits(next.len(), limit, "pattern space")?;
                                pattern = next.to_vec();
                            }
                            index += 1;
                            line = index;
                        }
                        Command::Simple(b'h') => hold.clone_from(&pattern),
                        Command::Simple(b'H') => {
                            join_spaces(&mut hold, &pattern, limit, "hold space")?
                        }
                        Command::Simple(b'g') => pattern.clone_from(&hold),
                        Command::Simple(b'G') => {
                            join_spaces(&mut pattern, &hold, limit, "pattern space")?
                        }
                        Command::Simple(b'x') => std::mem::swap(&mut hold, &mut pattern),
                        Command::Simple(_) => {}
                    }
                    pc += 1;
                }
                break;
            }
            if !deleted && !quiet {
                append_line(&mut output, &pattern, limit)?;
            }
            append_bytes(&mut output, &append, limit, "output")?;
        }
        if !trailing_newline && index >= lines.len() && output.ends_with(b"\n") {
            output.pop();
        }
        Ok(output)
    }
}

#[derive(Default)]
struct RangeState {
    active: bool,
    end: usize,
}

impl Instruction {
    /// A range starting on a regex address does not test its regex end on
    /// the same line. Numeric and relative ends can close on the start line.
    fn selects(
        &self,
        pattern: &[u8],
        line: usize,
        last: bool,
        range: &mut RangeState,
    ) -> Result<bool> {
        let Some(first) = &self.first else {
            return Ok(true);
        };
        let Some(second) = &self.second else {
            return first.matches(pattern, line, last);
        };
        if range.active {
            let ends = match second {
                Address::Line(end) => line >= *end,
                Address::Plus(_) => line >= range.end,
                _ => second.matches(pattern, line, last)?,
            };
            range.active = !ends;
            return Ok(true);
        }
        if !first.matches(pattern, line, last)? {
            return Ok(false);
        }
        let one = match second {
            Address::Line(end) => *end <= line,
            Address::Plus(delta) => {
                range.end = line.saturating_add(*delta);
                *delta == 0
            }
            Address::Last => last,
            _ => false,
        };
        range.active = !one;
        Ok(true)
    }
}

impl Address {
    fn matches(&self, pattern: &[u8], line: usize, last: bool) -> Result<bool> {
        Ok(match self {
            Self::Line(expected) | Self::Step(expected, 0) => line == *expected,
            Self::Step(first, step) => line >= *first && (line - first).is_multiple_of(*step),
            Self::Plus(_) => false,
            Self::Last => last,
            Self::Regex(re) => {
                let error = || {
                    ShellError::new(
                        "invalid_request",
                        "sed regular expression failed to run (too complex or invalid).",
                        json!({ "regex": re.label }),
                    )
                };
                if re.unicode && std::str::from_utf8(pattern).is_err() {
                    return Err(error());
                }
                re.regex.is_match(pattern).map_err(|_| error())?
            }
        })
    }
}

impl Substitution {
    /// Account for unmodified suffix bytes before each replacement so a
    /// repeated global expansion cannot exceed the limit before returning.
    fn apply(&self, pattern: &[u8], limit: usize) -> Result<(Vec<u8>, bool)> {
        let regex_error = || {
            ShellError::invalid("sed substitution failed to run (regex too complex or invalid).")
        };
        if self.pattern.unicode && std::str::from_utf8(pattern).is_err() {
            return Err(regex_error());
        }
        if let Some(needle) = &self.pattern.literal
            && let Ok(text) = std::str::from_utf8(pattern)
            && self
                .replacement
                .iter()
                .all(|part| matches!(part, Replacement::Literal(_) | Replacement::Group(0)))
        {
            return self.apply_literal(text, needle, limit);
        }
        let mut out = Vec::new();
        let mut start = 0;
        let mut did_replace = false;
        let mut size = pattern.len() as i128;
        for (index, captures) in self.pattern.regex.captures_iter(pattern).enumerate() {
            let captures = captures.map_err(|_| regex_error())?;
            if index + 1 < self.occurrence || !self.global && index + 1 > self.occurrence {
                continue;
            }
            let Some(matched) = captures.get(0) else {
                continue;
            };
            let remaining =
                (limit as i128 + matched.as_bytes().len() as i128 - size).max(0) as usize;
            let replacement = self.expand(&captures, remaining, limit)?;
            size += replacement.len() as i128 - matched.as_bytes().len() as i128;
            out.extend_from_slice(&pattern[start..matched.start()]);
            out.extend(replacement);
            start = matched.end();
            did_replace = true;
        }
        out.extend_from_slice(&pattern[start..]);
        Ok((out, did_replace))
    }

    /// Avoid allocating PCRE captures for repeated literal substitutions.
    /// The output size is known before building any expanded buffer.
    fn apply_literal(&self, text: &str, needle: &str, limit: usize) -> Result<(Vec<u8>, bool)> {
        let skip = self.occurrence - 1;
        let take = if self.global { usize::MAX } else { 1 };
        let count = text.match_indices(needle).skip(skip).take(take).count();
        if count == 0 {
            return Ok((text.as_bytes().to_vec(), false));
        }
        let replacement_len = self
            .replacement
            .iter()
            .map(|part| match part {
                Replacement::Literal(bytes) => bytes.len(),
                Replacement::Group(0) => needle.len(),
                _ => 0,
            })
            .fold(0usize, usize::saturating_add);
        let unchanged = text
            .len()
            .saturating_sub(count.saturating_mul(needle.len()));
        let size = unchanged.saturating_add(count.saturating_mul(replacement_len));
        if size > limit {
            return Err(substitution_limit(limit));
        }
        let mut out = Vec::with_capacity(size);
        let mut start = 0;
        for (index, _) in text.match_indices(needle).skip(skip).take(take) {
            out.extend_from_slice(&text.as_bytes()[start..index]);
            for part in &self.replacement {
                match part {
                    Replacement::Literal(bytes) => out.extend(bytes),
                    Replacement::Group(0) => out.extend(needle.as_bytes()),
                    _ => {}
                }
            }
            start = index + needle.len();
        }
        out.extend_from_slice(&text.as_bytes()[start..]);
        Ok((out, true))
    }

    fn expand(&self, captures: &Captures<'_>, remaining: usize, limit: usize) -> Result<Vec<u8>> {
        let (mut mode, mut next) = (None, None);
        let mut out = Vec::new();
        for part in &self.replacement {
            let slice = match part {
                Replacement::Group(index) => captures
                    .get(*index)
                    .map_or(b"".as_slice(), |m| m.as_bytes()),
                Replacement::Literal(text) => text,
                Replacement::Case(case) => {
                    match case {
                        b'L' | b'U' => mode = Some(*case),
                        b'l' | b'u' => next = Some(*case),
                        _ => mode = None,
                    }
                    continue;
                }
            };
            let text = if let Some(case) = mode {
                std::borrow::Cow::Owned(change_case(slice, case))
            } else {
                std::borrow::Cow::Borrowed(slice)
            };
            let text = if let Some(case) = next.filter(|_| !text.is_empty()) {
                next = None;
                let source = String::from_utf8_lossy(&text);
                let mut chars = source.chars();
                let first = chars.next().map(|ch| ch.to_string()).unwrap_or_default();
                let mut bytes = change_case(first.as_bytes(), case);
                bytes.extend(chars.as_str().as_bytes());
                std::borrow::Cow::Owned(bytes)
            } else {
                text
            };
            if text.len() > remaining.saturating_sub(out.len()) {
                return Err(substitution_limit(limit));
            }
            out.extend(text.as_ref());
        }
        Ok(out)
    }
}

fn substitution_limit(limit: usize) -> ShellError {
    ShellError::new(
        "invalid_request",
        format!("sed pattern space would exceed {limit} bytes."),
        json!({
            "max_bytes": limit,
            "hint": "The substitution grows text without bound; simplify it or narrow the input.",
        }),
    )
}

fn change_case(bytes: &[u8], mode: u8) -> Vec<u8> {
    let source = String::from_utf8_lossy(bytes);
    if mode.eq_ignore_ascii_case(&b'U') {
        source.to_uppercase().into_bytes()
    } else {
        source.to_lowercase().into_bytes()
    }
}

fn translate(pattern: &[u8], map: &[(char, char)], limit: usize) -> Result<Vec<u8>> {
    let mut buffer = [0; 4];
    let mut out = Vec::new();
    for ch in String::from_utf8_lossy(pattern).chars() {
        let replacement = map
            .iter()
            .rfind(|(from, _)| *from == ch)
            .map_or(ch, |(_, to)| *to);
        append_bytes(
            &mut out,
            replacement.encode_utf8(&mut buffer).as_bytes(),
            limit,
            "pattern space",
        )?;
    }
    Ok(out)
}

fn fits(size: usize, limit: usize, target: &str) -> Result<()> {
    if size <= limit {
        return Ok(());
    }
    Err(ShellError::new(
        "invalid_request",
        format!("sed {target} would exceed {limit} bytes."),
        json!({ "max_bytes": limit, "hint": GROWTH_HINT }),
    ))
}

fn append_bytes(buf: &mut Vec<u8>, bytes: &[u8], limit: usize, target: &str) -> Result<()> {
    fits(buf.len().saturating_add(bytes.len()), limit, target)?;
    buf.extend(bytes);
    Ok(())
}

fn append_line(buf: &mut Vec<u8>, bytes: &[u8], limit: usize) -> Result<()> {
    fits(
        buf.len().saturating_add(bytes.len()).saturating_add(1),
        limit,
        "output",
    )?;
    buf.extend(bytes);
    buf.push(b'\n');
    Ok(())
}

fn join_spaces(buf: &mut Vec<u8>, bytes: &[u8], limit: usize, target: &str) -> Result<()> {
    fits(
        buf.len().saturating_add(bytes.len()).saturating_add(1),
        limit,
        target,
    )?;
    buf.push(b'\n');
    buf.extend(bytes);
    Ok(())
}
