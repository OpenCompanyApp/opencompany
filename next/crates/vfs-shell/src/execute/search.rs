//! Grep and rg search full content through the VFS. Read and display budgets
//! apply independently, so a display cut never changes a piped result.

use super::{
    CommandContext, Result, Segment, browse::attach_truncation, glob::Pattern, mutation::output,
    registry,
};
use crate::{FileKind, Options, ShellError};
use pcre2::bytes::{Regex, RegexBuilder};
use serde_json::json;
use std::collections::{BTreeMap, BTreeSet};

pub(super) fn dispatch(cx: &mut CommandContext<'_, '_>) -> Result<Segment> {
    let args = registry::args(cx.name, cx.spec, cx.argv, cx.literal, cx.glob)?;
    let rg = cx.name == "rg";
    let paths_only = rg && args.has("--files");
    let (patterns, offset) = if paths_only {
        (Vec::new(), 0)
    } else if let Some(values) = args.values.get("-e") {
        (values.clone(), 0)
    } else {
        let pattern = args.operands.first().ok_or_else(|| ShellError::new("invalid_request",
            format!("{} requires a pattern.", cx.name),
            json!({"hint":format!("{} PATTERN [PATH ...], or {} -e PATTERN", cx.name, cx.name)})))?;
        (vec![*pattern], 1)
    };
    let matcher = if paths_only {
        None
    } else {
        Some(matcher(cx, &args, &patterns)?)
    };
    let mut paths = cx.run.paths(&args, offset)?;
    let recursive =
        paths_only || rg && !(paths.is_empty() && cx.has_stdin) || args.has("-r") || args.has("-R");
    let display_cap = if cx.displaying {
        cx.run.limits.max_matches
    } else {
        usize::MAX
    };
    let mut errors = Vec::new();
    let mut sources = Vec::new();
    let mut walk_truncated = false;
    let mut walked_dir = false;
    if recursive {
        if paths.is_empty() {
            paths.push(cx.run.session.cwd.clone());
        }
        let mut walk = Walk::new(&args, rg, cx.run.limits.max_depth)?;
        let only_root = paths.len() == 1;
        for path in paths {
            if path == "-" {
                walk.sources.push(Source::stdin(true));
            } else {
                match cx.run.filesystem.stat(&path) {
                    Ok(entry) => walk.visit(cx, entry, 0)?,
                    Err(error) if only_root => return Err(error),
                    Err(error) => errors.push(error),
                }
            }
        }
        walk_truncated =
            walk.truncated_files || walk.truncated_depth && walk.explicit_depth.is_none();
        walked_dir = walk.has_directory;
        sources = walk.sources;
    } else if paths.is_empty() {
        sources.push(Source::stdin(false));
    } else {
        sources.extend(paths.into_iter().map(|path| {
            if path == "-" {
                Source::stdin(true)
            } else {
                Source {
                    label: Some(path),
                    canonical: None,
                    stdin: false,
                }
            }
        }));
    }
    if paths_only {
        let lines: Vec<_> = sources
            .into_iter()
            .filter_map(|source| source.label)
            .collect();
        let status = u8::from(lines.is_empty());
        let mut result = output(lines, "read");
        result.status = status;
        result.result = json!({"truncated":walk_truncated});
        if walk_truncated {
            let line = format!(
                "[truncated: searched {} files — raise maxFiles/maxDepth or narrow the path]",
                cx.run.limits.max_files
            );
            attach_truncation(&mut result, cx.displaying, cx.name, &line);
        }
        return Ok(result);
    }
    let matcher = matcher.ok_or_else(|| ShellError::invalid("Missing search matcher."))?;
    let with_filename = args.has("-H") || !args.has("-h") && (walked_dir || sources.len() > 1);
    let render = SearchOptions {
        invert: args.has("-v"),
        only: args.has("-o"),
        number: args.has("-n"),
        count_only: args.has("-c") || args.has("-l") || args.has("-L") || args.has("-q"),
        max: integer(&args, "-m")?.unwrap_or(usize::MAX),
        before: integer(&args, "-B")?.or(integer(&args, "-C")?).unwrap_or(0),
        after: integer(&args, "-A")?.or(integer(&args, "-C")?).unwrap_or(0),
    };
    let mut lines = Vec::new();
    let mut canonical = BTreeMap::new();
    let mut matched_any = false;
    let mut display_truncated = false;
    let mut shown = 0;
    let mut failed = 0;
    let source_count = sources.len();
    for source in sources {
        cx.checkpoint()?;
        let path = source.label.as_deref().unwrap_or("(standard input)");
        let content = if source.stdin {
            std::borrow::Cow::Borrowed(cx.stdin)
        } else {
            match cx.run.read(path) {
                Ok(content) => std::borrow::Cow::Owned(content.bytes),
                Err(error) if recursive && error.code == "not_readable" => continue,
                Err(error) => {
                    let error = if error.code == "not_readable" {
                        ShellError::new(
                            "not_readable",
                            format!("{}: {path}: Is a directory", cx.name),
                            json!({"path":path,"hint":format!("Use {} -r PATTERN {path} to search inside it.",cx.name)}),
                        )
                    } else {
                        error
                    };
                    errors.push(error);
                    failed += 1;
                    continue;
                }
            }
        };
        if args.has("-I") && (std::str::from_utf8(&content).is_err() || content.contains(&0)) {
            continue;
        }
        let label = if with_filename {
            source.label.as_deref()
        } else {
            None
        };
        let lines_before = lines.len();
        let count = render.matches(
            cx,
            &matcher,
            &content,
            label,
            display_cap.saturating_sub(shown),
            &mut lines,
        )?;
        let matched = count > 0;
        matched_any |= matched;
        if matched && let Some(key) = source.canonical {
            canonical.insert(path.to_owned(), key);
        }
        if args.has("-q") {
            if matched {
                break;
            }
        } else if args.has("-l") || args.has("-L") {
            if matched == args.has("-l") {
                lines.push(path.as_bytes().to_vec());
            }
        } else if args.has("-c") {
            let prefix = label.map_or_else(String::new, |label| format!("{label}:"));
            lines.push(format!("{prefix}{count}").into_bytes());
        } else {
            shown = shown.saturating_add(lines.len() - lines_before);
            if shown > display_cap {
                lines.truncate(display_cap);
                shown = display_cap;
                display_truncated = true;
                break;
            }
        }
    }
    if failed > 0 && failed == source_count && !recursive {
        if let Some(error) = errors.into_iter().next() {
            return Err(error);
        }
        return Err(ShellError::invalid("Search failed."));
    }
    let mut status = if args.has("-L") {
        u8::from(lines.is_empty())
    } else {
        u8::from(!matched_any)
    };
    if !errors.is_empty() && !(args.has("-q") && matched_any) {
        status = 2;
    }
    let mut result = Segment {
        stdout: lines
            .into_iter()
            .flat_map(|line| line.into_iter().chain(*b"\n"))
            .collect(),
        status,
        class: Some("read"),
        stderr: if args.has("-s") {
            String::new()
        } else {
            errors
                .into_iter()
                .map(|error| error.message)
                .collect::<Vec<_>>()
                .join("\n")
        },
        ..Segment::default()
    };
    let mut diagnostic = |message: String, budget: &str| {
        if cx.displaying && !args.has("-q") {
            attach_truncation(
                &mut result,
                true,
                cx.name,
                &format!("[truncated: {message} — raise {budget} or narrow the path]"),
            );
        } else if !cx.displaying {
            if !result.stderr.is_empty() && !result.stderr.ends_with('\n') {
                result.stderr.push('\n');
            }
            result.stderr.push_str(&format!("[truncated: {message}]\n"));
        }
    };
    if display_truncated {
        diagnostic(
            format!(
                "showed {shown} of ≥{} matching lines",
                shown.saturating_add(1)
            ),
            "maxMatches",
        );
    }
    if walk_truncated {
        diagnostic(
            format!(
                "searched {} files without finishing the walk",
                cx.run.limits.max_files
            ),
            "maxFiles/maxDepth",
        );
    }
    result.truncated = display_truncated || walk_truncated;
    result.result = json!({"count":shown,"truncated":result.truncated});
    if !canonical.is_empty() {
        result.result["canonical_paths"] = json!(canonical);
    }
    Ok(result)
}

fn integer(args: &Options<'_>, key: &str) -> Result<Option<usize>> {
    args.value(key)
        .map(|value| {
            value
                .parse()
                .map_err(|_| ShellError::invalid(format!("{key} requires a non-negative integer.")))
        })
        .transpose()
}

struct Source {
    label: Option<String>,
    canonical: Option<String>,
    stdin: bool,
}

impl Source {
    fn stdin(named: bool) -> Self {
        Self {
            label: named.then(|| "(standard input)".into()),
            canonical: None,
            stdin: true,
        }
    }
}

struct Walk {
    sources: Vec<Source>,
    seen: BTreeSet<String>,
    includes: Vec<Pattern>,
    excludes: Vec<Pattern>,
    types: Vec<String>,
    hidden: bool,
    has_directory: bool,
    truncated_files: bool,
    truncated_depth: bool,
    explicit_depth: Option<usize>,
    depth_limit: usize,
}

impl Walk {
    fn new(args: &Options<'_>, rg: bool, default_depth: usize) -> Result<Self> {
        let values = |flag| args.values.get(flag).into_iter().flatten().copied();
        let mut includes: Vec<_> = values("--include").map(Pattern::parse).collect();
        let mut excludes: Vec<_> = values("--exclude").map(Pattern::parse).collect();
        for value in values("-g").chain(values("--glob")) {
            if let Some(value) = value.strip_prefix('!') {
                excludes.push(Pattern::parse(value));
            } else {
                includes.push(Pattern::parse(value));
            }
        }
        let mut types = Vec::new();
        for value in values("-t").chain(values("--type")) {
            let extensions: &[_] = match value {
                "md" | "markdown" => &["md", "markdown"],
                "txt" => &["txt", "text"],
                "ndjson" => &["ndjson", "jsonl"],
                "csv" => &["csv", "tsv"],
                "yaml" => &["yaml", "yml"],
                "html" => &["html", "htm"],
                "xml" => &["xml"],
                "json" => &["json"],
                _ => {
                    return Err(ShellError::invalid(format!(
                        "rg: unsupported file type {value}."
                    )));
                }
            };
            types.extend(extensions.iter().map(|value| (*value).to_owned()));
        }
        let explicit_depth = integer(args, "--max-depth")?;
        Ok(Self {
            sources: Vec::new(),
            seen: BTreeSet::new(),
            includes,
            excludes,
            types,
            hidden: !rg || args.has("--hidden"),
            has_directory: false,
            truncated_files: false,
            truncated_depth: false,
            explicit_depth,
            depth_limit: explicit_depth.unwrap_or(default_depth).min(100),
        })
    }

    /// Mount order is files first in each directory, then subdirectories.
    /// Use the canonical key to avoid counting the same resource twice.
    fn visit(
        &mut self,
        cx: &mut CommandContext<'_, '_>,
        entry: crate::Entry,
        depth: usize,
    ) -> Result<()> {
        cx.checkpoint()?;
        if entry.kind == FileKind::File {
            if !self.includes.is_empty()
                && !self
                    .includes
                    .iter()
                    .any(|pattern| pattern.matches(&entry.name) || pattern.matches(&entry.path))
                || self
                    .excludes
                    .iter()
                    .any(|pattern| pattern.matches(&entry.name) || pattern.matches(&entry.path))
                || !self.types.is_empty()
                    && entry.name.rsplit_once('.').is_none_or(|(_, extension)| {
                        !self
                            .types
                            .iter()
                            .any(|value| value.eq_ignore_ascii_case(extension))
                    })
            {
                return Ok(());
            }
            let key = entry.canonical_path.as_ref().unwrap_or(&entry.path);
            if !self.seen.insert(key.clone()) {
                return Ok(());
            }
            if self.sources.len() >= cx.run.limits.max_files {
                self.truncated_files = true;
            } else {
                self.sources.push(Source {
                    label: Some(entry.path),
                    canonical: if depth > 0 {
                        entry.canonical_path
                    } else {
                        None
                    },
                    stdin: false,
                });
            }
            return Ok(());
        }
        self.has_directory = true;
        if depth >= self.depth_limit {
            self.truncated_depth = true;
            return Ok(());
        }
        let entries = match cx.run.filesystem.list_bounded(&entry.path, 1000, 2000) {
            Ok(entries) => entries,
            Err(error) if depth == 0 => return Err(error),
            Err(_) => return Ok(()),
        };
        let (files, directories): (Vec<_>, Vec<_>) = entries
            .into_iter()
            .filter(|entry| !entry.alias && (self.hidden || !entry.name.starts_with('.')))
            .partition(|entry| entry.kind == FileKind::File);
        for child in files.into_iter().chain(directories) {
            self.visit(cx, child, depth + 1)?;
            if self.truncated_files {
                break;
            }
        }
        Ok(())
    }
}

struct Matcher {
    text: Regex,
    binary: Regex,
}

fn matcher(cx: &CommandContext<'_, '_>, args: &Options<'_>, patterns: &[&str]) -> Result<Matcher> {
    let regex = !(args.has("-F") || cx.invocation == "fgrep")
        && (cx.name == "rg" || args.has("-E") || cx.invocation == "egrep");
    let mut body = patterns
        .iter()
        .map(|pattern| {
            if regex {
                (*pattern).to_owned()
            } else {
                escape_regex(pattern)
            }
        })
        .collect::<Vec<_>>()
        .join(")|(?:");
    if patterns.len() > 1 {
        body = format!("(?:{body})");
    }
    if args.has("-w") {
        body = format!(r"(?<![\p{{L}}\p{{N}}_])(?:{body})(?![\p{{L}}\p{{N}}_])");
    }
    if args.has("-x") {
        body = format!("^(?:{body})$");
    }
    // Prevent expensive regexes from making one line an unbounded operation.
    let pattern = format!("(*LIMIT_MATCH=1000000)(*LIMIT_DEPTH=1000){body}");
    let build = |utf| {
        RegexBuilder::new()
            .utf(utf)
            .caseless(args.has("-i"))
            .build(&pattern)
    };
    let invalid = || {
        ShellError::new(
            "invalid_request",
            format!("{}: invalid regular expression.", cx.name),
            json!({"patterns":patterns,"hint":if cx.name=="grep" {
            "grep without -E matches literally; with -E the pattern is a PCRE-style regex."
        } else { "Patterns are PCRE-style regexes; pass -F for a literal match." }}),
        )
    };
    let binary = build(false).map_err(|_| invalid())?;
    let text = build(true)
        .or_else(|_| build(false))
        .map_err(|_| invalid())?;
    Ok(Matcher { text, binary })
}

fn escape_regex(pattern: &str) -> String {
    let mut out = String::new();
    for character in pattern.chars() {
        if r"\.^$|?*+()[]{}".contains(character) {
            out.push('\\');
        }
        out.push(character);
    }
    out
}

struct SearchOptions {
    invert: bool,
    only: bool,
    number: bool,
    count_only: bool,
    max: usize,
    before: usize,
    after: usize,
}

impl SearchOptions {
    /// Build matching and context ranges once, then emit each line at most
    /// once. Stop rendering after the first row beyond the display budget.
    fn matches(
        &self,
        cx: &CommandContext<'_, '_>,
        matcher: &Matcher,
        content: &[u8],
        label: Option<&str>,
        cap: usize,
        out: &mut Vec<Vec<u8>>,
    ) -> Result<usize> {
        let binary = std::str::from_utf8(content).is_err();
        let matcher = if binary {
            &matcher.binary
        } else {
            &matcher.text
        };
        let initial = out.len();
        let mut selected = Vec::new();
        let lines: Vec<_> = byte_lines(content).collect();
        let regex_error =
            || ShellError::invalid("Search regular expression exceeded its evaluation budget.");
        if self.max == 0 {
            return Ok(0);
        }
        for (index, line) in lines.iter().enumerate() {
            cx.run.budget.check_time()?;
            if matcher.is_match(line).map_err(|_| regex_error())? != self.invert {
                selected.push(index);
                if selected.len() >= self.max {
                    break;
                }
            }
        }
        let count = selected.len();
        if self.count_only {
            return Ok(count);
        }
        let mut push = |index: usize, separator: char, bytes: &[u8]| -> Result<()> {
            let mut line = Vec::new();
            if let Some(label) = label {
                line.extend_from_slice(format!("{label}{separator}").as_bytes());
            }
            if self.number {
                line.extend_from_slice(format!("{}{separator}", index + 1).as_bytes());
            }
            line.extend_from_slice(bytes);
            out.push(line);
            Ok(())
        };
        if self.only && !self.invert {
            let mut emitted = 0;
            for index in selected {
                for piece in matcher.find_iter(lines[index]) {
                    let piece = piece.map_err(|_| regex_error())?;
                    if piece.start() == piece.end() {
                        continue;
                    }
                    push(index, ':', piece.as_bytes())?;
                    emitted += 1;
                    if emitted > cap {
                        return Ok(count);
                    }
                }
            }
            return Ok(count);
        }
        let context = self.before > 0 || self.after > 0;
        let mut end = 0;
        let mut ranges: Vec<(usize, usize)> = Vec::new();
        for &index in &selected {
            let lower = index.saturating_sub(self.before);
            let upper = index
                .saturating_add(self.after)
                .saturating_add(1)
                .min(lines.len());
            if let Some(range) = ranges.last_mut().filter(|range| lower <= range.1) {
                range.1 = upper;
            } else {
                ranges.push((lower, upper));
            }
        }
        let mut selection = selected.into_iter().peekable();
        for (start, stop) in ranges {
            if end != 0 && context {
                out.push(b"--".to_vec());
            }
            for (index, line) in lines.iter().enumerate().take(stop).skip(start) {
                let separator = if selection.peek() == Some(&index) {
                    selection.next();
                    ':'
                } else {
                    '-'
                };
                let mut row = Vec::new();
                if let Some(label) = label {
                    row.extend_from_slice(format!("{label}{separator}").as_bytes());
                }
                if self.number {
                    row.extend_from_slice(format!("{}{separator}", index + 1).as_bytes());
                }
                row.extend_from_slice(line);
                out.push(row);
                if out.len() - initial > cap {
                    return Ok(count);
                }
            }
            end = stop;
        }
        Ok(count)
    }
}

/// Split like PHP without dropping CR unless it specifically precedes LF.
pub(super) fn byte_lines(bytes: &[u8]) -> impl Iterator<Item = &[u8]> {
    bytes.split_inclusive(|byte| *byte == b'\n').map(|line| {
        line.strip_suffix(b"\n")
            .map_or(line, |line| line.strip_suffix(b"\r").unwrap_or(line))
    })
}
