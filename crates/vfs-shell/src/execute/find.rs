//! Bounded find expressions and deterministic continuation. The authenticated
//! cursor carries progress only; each resumed visit rechecks mount access.

use super::{
    CommandContext, Result, Segment,
    browse::{attach_truncation, date_column, timestamp, truncation_line},
    glob::Pattern,
    mutation::output,
};
use crate::{
    CursorBinding, CursorPayload, Entry, FileKind, Options, ShellError, paging::invalid_cursor,
};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;

const ADAPTER: &str = "vfs-shell-find-v1";

enum Predicate {
    True,
    False,
    Any(Vec<Self>),
    All(Vec<Self>),
    Not(Box<Self>),
    Pattern {
        pattern: Pattern,
        path: bool,
        fold: bool,
    },
    Kind(FileKind),
    Empty,
    Size(Number, usize),
    Age(Number, i64),
}

struct Number {
    sign: u8,
    value: u64,
}

impl Number {
    fn parse(raw: &str) -> Option<Self> {
        let (sign, digits) = match raw.as_bytes().first() {
            Some(sign @ (b'+' | b'-')) => (*sign, &raw[1..]),
            _ => (0, raw),
        };
        if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        Some(Self {
            sign,
            value: digits.parse().unwrap_or(u64::MAX),
        })
    }

    fn matches(&self, n: u64) -> bool {
        match self.sign {
            b'+' => n > self.value,
            b'-' => n < self.value,
            _ => n == self.value,
        }
    }
}

struct Query {
    start: usize,
    min_depth: usize,
    max_depth: Option<usize>,
    matcher: Predicate,
    print0: bool,
    long: bool,
}

/// Parse find's own grammar before any script effect. Quoting does not turn a
/// find expression operator into a path once the shell removed its quotes.
pub(super) fn validate(words: &[String]) -> Result<()> {
    Query::parse(words).map(|_| ())
}

impl Query {
    fn parse(words: &[String]) -> Result<Self> {
        let start = words
            .iter()
            .position(|word| {
                word.starts_with('-') && word != "-"
                    || matches!(word.as_str(), "(" | ")" | "!" | ",")
            })
            .unwrap_or(words.len());
        let mut query = Self {
            start,
            min_depth: 0,
            max_depth: None,
            matcher: Predicate::True,
            print0: false,
            long: false,
        };
        let mut tokens = Vec::new();
        let mut expression = words[start..].iter().map(String::as_str);
        while let Some(token) = expression.next() {
            match token {
                "-maxdepth" | "-maxDepth" | "--max-depth" | "-mindepth" => {
                    let value = expression
                        .next()
                        .filter(|w| !w.is_empty() && w.bytes().all(|b| b.is_ascii_digit()))
                        .ok_or_else(|| {
                            ShellError::invalid(format!(
                                "find {token} requires a non-negative integer."
                            ))
                        })?;
                    let depth = value.parse().unwrap_or(usize::MAX);
                    if token == "-mindepth" {
                        query.min_depth = depth;
                    } else {
                        query.max_depth = Some(depth);
                    }
                }
                "-exec" | "-execdir" | "-delete" | "-ok" => {
                    return Err(ShellError::new(
                        "unsupported",
                        "find -exec/-delete are not supported in VFS find.",
                        json!({"suggestion":"Pipe into xargs instead: find /files/tmp -name \"*.log\" -print0 | xargs -0 rm"}),
                    ));
                }
                token => {
                    if let Some(depth) = token.strip_prefix("--max-depth=") {
                        query.max_depth = Some(depth.parse().unwrap_or(0));
                    } else {
                        tokens.push(token);
                    }
                }
            }
        }
        if !tokens.is_empty() {
            query.print0 = tokens.contains(&"-print0");
            query.long = tokens.contains(&"-ls");
            let mut parser = Parser {
                tokens: &tokens,
                index: 0,
            };
            query.matcher = parser.or(0)?;
            if let Some(token) = parser.peek() {
                return Err(ShellError::new(
                    "invalid_request",
                    format!("find: unexpected expression token \"{token}\"."),
                    json!({"hint":r"Group with \( ... \) and combine tests with -a, -o, !."}),
                ));
            }
        }
        Ok(query)
    }
}

struct Parser<'a> {
    tokens: &'a [&'a str],
    index: usize,
}

impl<'a> Parser<'a> {
    fn peek(&self) -> Option<&'a str> {
        self.tokens.get(self.index).copied()
    }

    fn next(&mut self) -> Option<&'a str> {
        let token = self.peek()?;
        self.index += 1;
        Some(token)
    }

    fn or(&mut self, depth: usize) -> Result<Predicate> {
        let mut values = vec![self.and(depth)?];
        while matches!(self.peek(), Some("-o" | "-or")) {
            self.next();
            values.push(self.and(depth)?);
        }
        Ok(Predicate::Any(values))
    }

    fn and(&mut self, depth: usize) -> Result<Predicate> {
        let mut values = vec![self.atom(depth)?];
        while self
            .peek()
            .is_some_and(|token| !matches!(token, "-o" | "-or" | ")"))
        {
            if matches!(self.peek(), Some("-a" | "-and")) {
                self.next();
            }
            values.push(self.atom(depth)?);
        }
        Ok(Predicate::All(values))
    }

    /// Keep long flat expressions iterative and bound nested recursion.
    fn atom(&mut self, depth: usize) -> Result<Predicate> {
        if depth >= 128 {
            return Err(ShellError::invalid("find: expression nested too deeply."));
        }
        let token = self
            .next()
            .ok_or_else(|| ShellError::invalid("find: expected a test after an operator."))?;
        let mut value = || {
            self.next()
                .ok_or_else(|| ShellError::invalid(format!("find {token} requires a value.")))
        };
        Ok(match token {
            "!" | "-not" => Predicate::Not(Box::new(self.atom(depth + 1)?)),
            "(" => {
                let inner = self.or(depth + 1)?;
                if self.next() != Some(")") {
                    return Err(ShellError::new(
                        "invalid_request",
                        "find: missing closing ).",
                        json!({"hint":r"Escape or quote parentheses: find /docs \( -name a -o -name b \)"}),
                    ));
                }
                inner
            }
            "-name" | "-iname" | "-path" | "-wholename" | "-ipath" => {
                let path = matches!(token, "-path" | "-wholename" | "-ipath");
                let fold = matches!(token, "-iname" | "-ipath");
                let raw = value()?;
                if !path && raw.is_empty() {
                    return Err(ShellError::invalid("find -name requires a pattern."));
                }
                let pattern = if fold {
                    Pattern::parse(&raw.to_ascii_lowercase())
                } else {
                    Pattern::parse(raw)
                };
                Predicate::Pattern {
                    pattern,
                    path,
                    fold,
                }
            }
            "-type" => Predicate::Kind(match value()? {
                "f" | "file" => FileKind::File,
                "d" | "directory" => FileKind::Directory,
                _ => {
                    return Err(ShellError::invalid(
                        "find -type supports f (file) and d (directory); the VFS has no links, sockets or devices.",
                    ));
                }
            }),
            "-empty" => Predicate::Empty,
            "-size" => {
                let raw = value()?;
                let (number, unit) = match raw.as_bytes().last() {
                    Some(suffix @ (b'c' | b'w' | b'b' | b'k' | b'M' | b'G')) => (
                        &raw[..raw.len() - 1],
                        match suffix {
                            b'c' => 1,
                            b'w' => 2,
                            b'k' => 1024,
                            b'M' => 1024usize.pow(2),
                            b'G' => 1024usize.pow(3),
                            _ => 512,
                        },
                    ),
                    _ => (raw, 512),
                };
                Predicate::Size(
                    Number::parse(number).ok_or_else(|| {
                        ShellError::invalid(format!(
                            "find -size {raw}: expected [+-]N[cwbkMG], e.g. -size +10k."
                        ))
                    })?,
                    unit,
                )
            }
            "-mtime" | "-mmin" => {
                let raw = value()?;
                Predicate::Age(
                    Number::parse(raw).ok_or_else(|| {
                        ShellError::invalid(format!("find {token} {raw}: expected [+-]N."))
                    })?,
                    if token == "-mtime" { 86_400 } else { 60 },
                )
            }
            "-true" | "-print" | "-print0" | "-ls" => Predicate::True,
            "-false" => Predicate::False,
            _ => {
                let unsupported = matches!(
                    token,
                    "-prune"
                        | "-regex"
                        | "-iregex"
                        | "-newer"
                        | "-user"
                        | "-group"
                        | "-perm"
                        | "-links"
                        | "-inum"
                        | "-printf"
                        | "-fprint"
                );
                let mut supported = vec![
                    "-name",
                    "-iname",
                    "-path",
                    "-ipath",
                    "-type",
                    "-empty",
                    "-size",
                    "-mtime",
                    "-mmin",
                    "-maxdepth",
                    "-mindepth",
                    "-print",
                    "-print0",
                    "-ls",
                ];
                if unsupported {
                    supported.extend(["!", "-not", "-a", "-o", "( )"]);
                    return Err(ShellError::new(
                        "unsupported",
                        format!("find {token} is not supported in VFS find."),
                        json!({"supported":supported}),
                    ));
                }
                return Err(ShellError::new(
                    "invalid_request",
                    format!("find: unknown predicate {token}."),
                    json!({"supported":supported}),
                ));
            }
        })
    }
}

/// Compute size only for a size predicate or a long result.
pub(super) fn entry_size(cx: &mut CommandContext<'_, '_>, entry: &Entry) -> usize {
    if entry.kind == FileKind::Directory {
        return 0;
    }
    entry
        .size
        .or_else(|| cx.run.filesystem.stat(&entry.path).ok()?.size)
        .or_else(|| cx.run.read(&entry.path).ok().map(|file| file.bytes.len()))
        .unwrap_or(0)
}

impl Predicate {
    fn matches(&self, cx: &mut CommandContext<'_, '_>, entry: &Entry) -> Result<bool> {
        cx.checkpoint()?;
        Ok(match self {
            Self::True => true,
            Self::False => false,
            Self::Any(predicates) => {
                for predicate in predicates {
                    if predicate.matches(cx, entry)? {
                        return Ok(true);
                    }
                }
                false
            }
            Self::All(predicates) => {
                for predicate in predicates {
                    if !predicate.matches(cx, entry)? {
                        return Ok(false);
                    }
                }
                true
            }
            Self::Not(predicate) => !predicate.matches(cx, entry)?,
            Self::Pattern {
                pattern,
                path,
                fold,
            } => {
                let name = if *path { &entry.path } else { &entry.name };
                let folded;
                let candidate = if *fold {
                    folded = name.to_ascii_lowercase();
                    &folded
                } else {
                    name
                };
                pattern.matches(candidate)
                    || !*path
                        && entry.kind == FileKind::File
                        && entry
                            .metadata
                            .get("content_format")
                            .and_then(serde_json::Value::as_str)
                            == Some("markdown")
                        && !candidate.to_ascii_lowercase().ends_with(".md")
                        && pattern.matches(&format!("{candidate}.md"))
            }
            Self::Kind(kind) => entry.kind == *kind,
            Self::Empty if entry.kind == FileKind::Directory => cx
                .run
                .filesystem
                .list_bounded(&entry.path, 1, 2000)
                .is_ok_and(|entries| entries.is_empty()),
            Self::Empty => entry_size(cx, entry) == 0,
            Self::Size(number, unit) => {
                entry.kind == FileKind::File
                    && number.matches(entry_size(cx, entry).div_ceil(*unit) as u64)
            }
            Self::Age(number, unit) => {
                let modified = timestamp(entry);
                let modified = if modified == 0 {
                    cx.run
                        .filesystem
                        .stat(&entry.path)
                        .ok()
                        .map_or(0, |entry| timestamp(&entry))
                } else {
                    modified
                };
                let now =
                    chrono::DateTime::<chrono::Utc>::from(cx.run.filesystem.now()).timestamp();
                modified != 0 && number.matches((now.saturating_sub(modified).max(0) / unit) as u64)
            }
        })
    }
}

/// Walk mount-order candidates. The seek prefix is bounded by the script
/// meter even though it does not count against this page's result budget.
pub(super) fn dispatch(cx: &mut CommandContext<'_, '_>) -> Result<Segment> {
    let query = Query::parse(cx.argv)?;
    let args = Options {
        operands: cx.argv[..query.start].iter().map(String::as_str).collect(),
        operand_glob: cx.glob[..query.start].to_vec(),
        ..Options::default()
    };
    let mut roots = cx.run.paths(&args, 0)?;
    if roots.is_empty() {
        roots.push(cx.run.session.cwd.clone());
    }
    let key = format!(
        "{}#{}",
        roots.join("|"),
        hex::encode(Sha256::digest(cx.argv.join("\0")))
    );
    let scope = cx
        .run
        .filesystem
        .shell_identity()
        .map(|(workspace, agent)| hex::encode(Sha256::digest(format!("{workspace}|{agent}"))));
    let binding = CursorBinding {
        path: &key,
        adapter: ADAPTER,
        scope: scope.as_deref().unwrap_or(""),
    };
    let seek = if let Some(token) = cx.run.pending_cursor.take() {
        if scope.is_none() {
            return Err(invalid_cursor());
        }
        let payload = cx.run.filesystem.open_cursor(token)?;
        let (state, _) = payload.bind(&binding)?;
        state["visited"]
            .as_u64()
            .and_then(|n| usize::try_from(n).ok())
            .ok_or_else(invalid_cursor)?
    } else {
        0
    };
    let depth_limit = query.max_depth.unwrap_or(cx.run.limits.max_depth).min(25);
    let limit = cx.run.limits.max_entries;
    let max_files = cx.run.limits.max_files;
    let mut visited = 0;
    let mut scanned = 0;
    let mut skipped = 0;
    let mut lines = Vec::new();
    let mut stop = None;
    let mut identities = BTreeSet::new();
    for root in roots {
        let entry = match cx.run.filesystem.stat(&root) {
            Ok(entry) => entry,
            Err(error) if error.code == "not_found" => return Err(error),
            Err(_) => {
                skipped += 1;
                continue;
            }
        };
        let mut work = vec![(entry, 0)];
        while let Some((entry, depth)) = work.pop() {
            cx.checkpoint()?;
            if depth > 0
                && (entry.alias
                    || !identities
                        .insert(entry.canonical_path.as_ref().unwrap_or(&entry.path).clone()))
            {
                continue;
            }
            if visited >= seek {
                if scanned >= max_files {
                    stop = Some("files");
                    break;
                }
                if depth >= query.min_depth && query.matcher.matches(cx, &entry)? {
                    if lines.len() >= limit {
                        stop = Some("entries");
                        break;
                    }
                    if query.long {
                        let directory = entry.kind == FileKind::Directory;
                        let size = if directory {
                            "-".to_owned()
                        } else {
                            entry_size(cx, &entry).to_string()
                        };
                        lines.push(format!(
                            "{} {size} {} {}",
                            if directory { 'd' } else { '-' },
                            date_column(&entry),
                            entry.path
                        ));
                    } else {
                        lines.push(entry.path.clone());
                    }
                }
                scanned += 1;
            }
            visited += 1;
            if entry.kind == FileKind::Directory && depth < depth_limit {
                match cx.run.filesystem.list_bounded(&entry.path, 1000, 2000) {
                    Ok(entries) => {
                        let prefix = format!("{}/", entry.path.trim_end_matches('/'));
                        work.extend(entries.into_iter().rev().map(|mut child| {
                            if !child.path.starts_with(&prefix) {
                                child.path = format!("{prefix}{}", child.name);
                            }
                            (child, depth + 1)
                        }));
                    }
                    Err(_) => skipped += 1,
                }
            }
        }
        if stop.is_some() {
            break;
        }
    }
    let returned = lines.len();
    let mut result = if query.print0 {
        Segment {
            stdout: lines
                .into_iter()
                .flat_map(|line| line.into_bytes().into_iter().chain([0]))
                .collect(),
            class: Some("browse"),
            ..Segment::default()
        }
    } else {
        output(lines, "browse")
    };
    result.result = json!({"returned":returned,"limit":limit,"scanned":scanned,"max_files":max_files,
        "skipped":skipped,"truncated":stop.is_some()});
    if let Some(stop) = stop {
        let token = if scope.is_some() {
            let payload = CursorPayload::new(
                &binding,
                json!({"visited":visited}),
                seek.saturating_add(returned) as u64,
            )?;
            Some(cx.run.filesystem.seal_cursor(&payload)?)
        } else {
            None
        };
        let line = if stop == "entries" {
            truncation_line(returned, "matches", token.as_deref(), "maxEntries")
        } else if let Some(token) = &token {
            format!(
                "[truncated: visited {scanned} entries (maxFiles) — pass cursor \"{token}\" or raise maxFiles / narrow the path]"
            )
        } else {
            format!(
                "[truncated: visited {scanned} entries (maxFiles) — raise maxFiles or narrow the path]"
            )
        };
        if let Some(token) = token {
            cx.run.next_cursor.get_or_insert(token);
        }
        attach_truncation(&mut result, cx.displaying, "find", &line);
    }
    Ok(result)
}
