//! Parse sed's byte-delimited grammar and translate BRE and ERE to PCRE2.

use super::{Address, Command, Instruction, Pattern, Replacement, Result, Substitution};
use crate::ShellError;
use pcre2::bytes::RegexBuilder;
use serde_json::json;

pub(super) fn parse(text: &str, extended: bool) -> Result<Vec<Instruction>> {
    Parser {
        text: text.as_bytes(),
        at: 0,
        extended,
    }
    .parse()
}

struct Parser<'a> {
    text: &'a [u8],
    at: usize,
    extended: bool,
}

impl Parser<'_> {
    /// Resolve block endpoints during parsing so execution can skip whole
    /// blocks without re-parsing or recursing on script-controlled depth.
    fn parse(mut self) -> Result<Vec<Instruction>> {
        let mut commands: Vec<Instruction> = Vec::new();
        let mut blocks: Vec<usize> = Vec::new();
        loop {
            self.skip(b" \t\n;");
            if self.peek() == Some(b'#') {
                while self.peek().is_some_and(|byte| byte != b'\n') {
                    self.at += 1;
                }
                continue;
            }
            if self.peek().is_none() {
                break;
            }
            let first = self.address(false)?;
            let second = if first.is_some() && self.peek() == Some(b',') {
                self.at += 1;
                self.skip(b" ");
                Some(
                    self.address(true)?
                        .ok_or_else(|| self.error("expected an address after \",\""))?,
                )
            } else {
                None
            };
            self.skip(b" ");
            let mut negate = false;
            while self.peek() == Some(b'!') {
                self.at += 1;
                self.skip(b" ");
                negate = true;
            }
            let byte = self.next().ok_or_else(|| self.error("missing command"))?;
            let command = match byte {
                b'{' => {
                    blocks.push(commands.len());
                    Command::Block(0)
                }
                b'}' => {
                    let opening = blocks.pop().ok_or_else(|| self.error("unexpected }"))?;
                    let end = commands.len();
                    commands[opening].command = Command::Block(end);
                    Command::Close
                }
                b's' => Command::Substitute(self.substitution()?),
                b'y' => Command::Translate(self.translate()?),
                b'a' | b'i' | b'c' => Command::Text(byte, self.argument_text()),
                b'q' | b'Q' => {
                    self.skip(b" ");
                    while self.peek().is_some_and(|byte| byte.is_ascii_digit()) {
                        self.at += 1;
                    }
                    Command::Simple(byte)
                }
                b'p' | b'P' | b'd' | b'D' | b'=' | b'n' | b'N' | b'h' | b'H' | b'g' | b'G'
                | b'x' => Command::Simple(byte),
                b'b' | b't' | b'T' | b':' => {
                    return Err(ShellError::suggestion(
                        format!(
                            "sed branching ({}) is not supported in VFS sed.",
                            char::from(byte)
                        ),
                        "Use addresses and ranges, several sed -e scripts, or Code Mode (code_exec) for control flow.",
                    ));
                }
                b'r' | b'R' | b'w' | b'W' => {
                    return Err(ShellError::suggestion(
                        format!(
                            "sed file command ({}) is not supported in VFS sed.",
                            char::from(byte)
                        ),
                        "Read with cat and write with a shell redirect or sed -i instead.",
                    ));
                }
                b'e' | b'l' | b'z' | b'F' => {
                    return Err(ShellError::new(
                        "unsupported",
                        format!(
                            "sed command {} is not supported in VFS sed.",
                            char::from(byte)
                        ),
                        json!({ "supported_commands": ["s", "y", "p", "P", "d", "D", "q", "Q", "=", "a", "i", "c", "n", "N", "h", "H", "g", "G", "x", "{", "}"] }),
                    ));
                }
                _ => return Err(self.error(format!("unknown command \"{}\"", char::from(byte)))),
            };
            commands.push(Instruction {
                first,
                second,
                negate,
                command,
            });
            self.skip(b" \t");
            if byte != b'{' && self.peek().is_some_and(|byte| !b";\n}#".contains(&byte)) {
                return Err(self.error(format!(
                    "extra characters after command {}",
                    char::from(byte)
                )));
            }
        }
        if !blocks.is_empty() {
            return Err(self.error("unmatched {"));
        }
        Ok(commands)
    }

    fn address(&mut self, second: bool) -> Result<Option<Address>> {
        Ok(Some(match self.peek() {
            Some(b'$') => {
                self.at += 1;
                Address::Last
            }
            Some(b'+') if second => {
                self.at += 1;
                Address::Plus(self.number()?)
            }
            Some(byte) if byte.is_ascii_digit() => {
                let start = self.number()?;
                if self.peek() == Some(b'~') {
                    self.at += 1;
                    Address::Step(start, self.number()?)
                } else {
                    Address::Line(start)
                }
            }
            Some(b'/' | b'\\') => {
                if self.peek() == Some(b'\\') {
                    self.at += 1;
                }
                let delimiter = self
                    .next()
                    .ok_or_else(|| self.error("unterminated address regex"))?;
                let body = self.delimited(delimiter, "address regex", false)?;
                let mut flags = String::new();
                while let Some(flag @ (b'I' | b'M')) = self.peek() {
                    self.at += 1;
                    flags.push(char::from(flag.to_ascii_lowercase()));
                }
                Address::Regex(self.compile(&body, &flags)?)
            }
            _ => return Ok(None),
        }))
    }

    fn substitution(&mut self) -> Result<Substitution> {
        let delimiter = self
            .peek()
            .ok_or_else(|| self.error("unterminated s command"))?;
        if matches!(delimiter, b'\n' | b'\\') {
            return Err(self.error("invalid s delimiter"));
        }
        self.at += 1;
        let body = self.delimited(delimiter, "s pattern", false)?;
        let replacement = self.delimited(delimiter, "s replacement", true)?;
        let (mut occurrence, mut global, mut print) = (1, false, false);
        let mut flags = String::new();
        while let Some(flag) = self.peek().filter(|byte| !b";\n} \t#".contains(byte)) {
            match flag {
                b'g' => global = true,
                b'p' => print = true,
                b'i' | b'I' | b'm' | b'M' => flags.push(char::from(flag.to_ascii_lowercase())),
                b'0'..=b'9' => {
                    occurrence = self.number()?.max(1);
                    continue;
                }
                b'w' | b'e' => {
                    return Err(ShellError::suggestion(
                        format!("sed s///{} is not supported in VFS sed.", char::from(flag)),
                        "Redirect sed output or use sed -i instead.",
                    ));
                }
                _ => {
                    return Err(
                        self.error(format!("unknown option to s: \"{}\"", char::from(flag)))
                    );
                }
            }
            self.at += 1;
        }
        Ok(Substitution {
            pattern: self.compile(&body, &flags)?,
            replacement: replacement_parts(&replacement),
            occurrence,
            global,
            print,
        })
    }

    fn translate(&mut self) -> Result<Vec<(char, char)>> {
        let delimiter = self
            .next()
            .ok_or_else(|| self.error("unterminated y command"))?;
        let from = unescape_text(&self.delimited(delimiter, "y source", false)?);
        let to = unescape_text(&self.delimited(delimiter, "y target", false)?);
        if from.chars().count() != to.chars().count() {
            return Err(self.error("y strings have different lengths"));
        }
        Ok(from.chars().zip(to.chars()).collect())
    }

    fn argument_text(&mut self) -> Vec<u8> {
        self.skip(b" ");
        if self.peek() == Some(b'\\') {
            self.at += 1;
            if self.peek() == Some(b'\n') {
                self.at += 1;
            }
        }
        let mut text = Vec::new();
        while let Some(byte) = self.peek().filter(|&byte| byte != b'\n') {
            self.at += 1;
            if byte == b'\\' {
                if let Some(next) = self.next() {
                    text.push(text_escape(next));
                }
            } else {
                text.push(byte);
            }
        }
        text
    }

    fn delimited(&mut self, delimiter: u8, what: &str, allow_newline: bool) -> Result<Vec<u8>> {
        let mut out = Vec::new();
        while let Some(byte) = self.peek() {
            if byte == b'\\' {
                self.at += 1;
                match self.next() {
                    Some(next) if next == delimiter => {
                        if delimiter == b'&' {
                            out.push(b'\\');
                        }
                        out.push(delimiter);
                    }
                    Some(b'\n') => out.push(b'\n'),
                    Some(next) => out.extend([byte, next]),
                    None => break,
                }
            } else if byte == delimiter {
                self.at += 1;
                return Ok(out);
            } else if byte == b'\n' && !allow_newline {
                break;
            } else {
                self.at += 1;
                out.push(byte);
            }
        }
        Err(self.error(format!("unterminated {what}")))
    }

    /// Keep PHP-style regex labels for execution failures. The underlying
    /// builder receives a bare pattern with explicit depth and match caps.
    fn compile(&self, body: &[u8], flags: &str) -> Result<Pattern> {
        if body.is_empty() {
            return Err(ShellError::new(
                "unsupported",
                "sed empty regex (reuse of the last regex) is not supported in VFS sed.",
                json!({ "hint": "Repeat the pattern explicitly." }),
            ));
        }
        let bytes = self.translate_regex(body)?;
        let pcre = String::from_utf8_lossy(&bytes);
        let bounded = format!("(*LIMIT_MATCH=1000000)(*LIMIT_DEPTH=100000){pcre}");
        let mut builder = RegexBuilder::new();
        builder
            .caseless(flags.contains('i'))
            .multi_line(flags.contains('m'));
        let result = builder
            .utf(true)
            .ucp(true)
            .build(&bounded)
            .map(|regex| (regex, true))
            .or_else(|_| {
                builder
                    .utf(false)
                    .ucp(false)
                    .build(&bounded)
                    .map(|regex| (regex, false))
            });
        let (regex, unicode) = result.map_err(|_| ShellError::hint(
            format!("Invalid sed regular expression: {}", String::from_utf8_lossy(body)),
            if self.extended { "Check the extended regex syntax." }
            else { r"Basic regex: use \( \) for groups and \+ \? for repetition, or pass -E for extended syntax." },
        ))?;
        let label = format!("~{pcre}~{}{flags}", if unicode { "u" } else { "" });
        let literal =
            if flags.is_empty() && !body.iter().any(|byte| b".[]*+?^$(){}|\\".contains(byte)) {
                std::str::from_utf8(body).ok().map(str::to_owned)
            } else {
                None
            };
        Ok(Pattern {
            regex,
            label,
            unicode,
            literal,
        })
    }

    fn translate_regex(&self, body: &[u8]) -> Result<Vec<u8>> {
        let mut at = 0;
        let mut out = Vec::new();
        let mut start = true;
        while let Some(&byte) = body.get(at) {
            at += 1;
            match byte {
                b'[' => {
                    let end = bracket_end(body, at)
                        .ok_or_else(|| self.error("unterminated [ in regex"))?;
                    for &byte in &body[at - 1..=end] {
                        if matches!(byte, b'~' | b'\\') {
                            out.push(b'\\');
                        }
                        out.push(byte);
                    }
                    at = end + 1;
                }
                b'\\' => {
                    let next = *body
                        .get(at)
                        .ok_or_else(|| self.error("trailing backslash in regex"))?;
                    at += 1;
                    match next {
                        b'(' | b')' | b'{' | b'}' | b'+' | b'?' | b'|' if !self.extended => {
                            out.push(next)
                        }
                        b'<' | b'>' => out.extend(b"\\b"),
                        b'`' => out.extend(b"\\A"),
                        b'\'' => out.extend(b"\\z"),
                        next if b"(){}+?|.*[]^$\\/~&ntwWsSbB".contains(&next)
                            || next.is_ascii_digit() =>
                        {
                            out.extend([b'\\', next])
                        }
                        next => {
                            if b".\\+*?[^]$(){}=!<>|:-#~".contains(&next) {
                                out.push(b'\\');
                            }
                            out.push(next);
                        }
                    }
                }
                b'(' | b')' | b'{' | b'}' | b'+' | b'?' | b'|' if !self.extended => {
                    out.extend([b'\\', byte])
                }
                b'*' if start => out.extend(b"\\*"),
                b'~' => out.extend(b"\\~"),
                _ => out.push(byte),
            }
            start = byte == b'^' && out == b"^";
        }
        Ok(out)
    }

    fn peek(&self) -> Option<u8> {
        self.text.get(self.at).copied()
    }

    fn next(&mut self) -> Option<u8> {
        let byte = self.peek()?;
        self.at += 1;
        Some(byte)
    }

    fn skip(&mut self, allowed: &[u8]) {
        while self.peek().is_some_and(|byte| allowed.contains(&byte)) {
            self.at += 1;
        }
    }

    fn number(&mut self) -> Result<usize> {
        let start = self.at;
        let mut number = 0_usize;
        while let Some(byte @ b'0'..=b'9') = self.peek() {
            number = number
                .saturating_mul(10)
                .saturating_add(usize::from(byte - b'0'));
            self.at += 1;
        }
        if start == self.at {
            return Err(self.error("expected a number"));
        }
        Ok(number)
    }

    fn error(&self, detail: impl std::fmt::Display) -> ShellError {
        ShellError::hint(
            format!("sed: {detail} (at character {}).", self.at + 1),
            "Example: sed -n '10,20p' file, sed 's/old/new/g' file, sed -i 's/old/new/' /files/x.md",
        )
    }
}

fn bracket_end(pattern: &[u8], mut at: usize) -> Option<usize> {
    if pattern.get(at) == Some(&b'^') {
        at += 1;
    }
    if pattern.get(at) == Some(&b']') {
        at += 1;
    }
    while let Some(&byte) = pattern.get(at) {
        if byte == b']' {
            return Some(at);
        }
        if byte == b'['
            && let Some(delimiter @ (b':' | b'.' | b'=')) = pattern.get(at + 1).copied()
            && let Some(end) = pattern[at + 2..]
                .windows(2)
                .position(|pair| pair == [delimiter, b']'])
        {
            at += end + 4;
        } else {
            at += 1;
        }
    }
    None
}

fn text_escape(byte: u8) -> u8 {
    match byte {
        b'n' => b'\n',
        b't' => b'\t',
        _ => byte,
    }
}

fn unescape_text(bytes: &[u8]) -> String {
    let mut out = Vec::new();
    let mut input = bytes.iter().copied().peekable();
    while let Some(byte) = input.next() {
        if byte == b'\\'
            && let Some(next @ (b'n' | b't' | b'\\')) = input.peek().copied()
        {
            input.next();
            out.push(text_escape(next));
        } else {
            out.push(byte);
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn replacement_parts(bytes: &[u8]) -> Vec<Replacement> {
    let mut parts = Vec::new();
    let mut literal = Vec::new();
    let mut input = bytes.iter().copied();
    while let Some(byte) = input.next() {
        let part = match byte {
            b'&' => Some(Replacement::Group(0)),
            b'\\' => match input.next() {
                Some(next @ b'0'..=b'9') => Some(Replacement::Group(usize::from(next - b'0'))),
                Some(next @ (b'U' | b'L' | b'u' | b'l' | b'E')) => Some(Replacement::Case(next)),
                next => {
                    literal.push(next.map_or(byte, text_escape));
                    None
                }
            },
            _ => {
                literal.push(byte);
                None
            }
        };
        if let Some(part) = part {
            if !literal.is_empty() {
                parts.push(Replacement::Literal(std::mem::take(&mut literal)));
            }
            parts.push(part);
        }
    }
    if !literal.is_empty() {
        parts.push(Replacement::Literal(literal));
    }
    parts
}
