//! Grep and rg search full content through the VFS. Read and display budgets
//! apply independently, so a display cut never changes a piped result.

use super::{
    CommandContext, Result, Segment, browse::attach_truncation, glob::Pattern, mutation::output,
    registry,
};
use crate::{FileKind, LiteralSearch, Options, ShellError};
use pcre2::bytes::{Regex, RegexBuilder};
use serde_json::json;
use std::collections::{BTreeMap, BTreeSet, VecDeque};

/// A normalized rg argv and the corresponding lexer masks.
pub(super) struct RgInvocation {
    pub(super) words: Vec<String>,
    pub(super) literal: Vec<bool>,
    pub(super) glob: Vec<bool>,
}

/// Remove GNU recursion flags from rg and refuse a flag with an ambiguous
/// ripgrep replacement interpretation. Keep quote and glob masks aligned.
pub(super) fn normalize_rg(
    words: &[String],
    literal: &[bool],
    glob: &[bool],
    spec: &crate::CommandSpec,
) -> Result<Option<RgInvocation>> {
    let literal_at = |index: usize| literal.get(index).copied().unwrap_or(false);
    let value_option = |word: &str| {
        let key = word.split('=').next().unwrap_or(word);
        let canonical = spec
            .long_aliases
            .get(key)
            .and_then(|v| v.as_str())
            .unwrap_or(key);
        spec.value_options.iter().any(|option| option == canonical)
    };
    let pattern_from_option = words.iter().enumerate().any(|(i, word)| {
        !literal_at(i)
            && (word.starts_with("-e") || word == "--regexp" || word.starts_with("--regexp="))
    });
    let count_operands = |start: usize| {
        let mut count = 0;
        let mut ended = false;
        let mut skip = false;
        for (i, word) in words.iter().enumerate().skip(start) {
            if std::mem::take(&mut skip) {
                continue;
            }
            if ended || literal_at(i) || word == "-" || !word.starts_with('-') {
                count += 1;
            } else if word == "--" {
                ended = true;
            } else {
                skip = !word.contains('=') && value_option(word);
            }
        }
        count
    };
    let mut dropped = false;
    let mut ended = false;
    let mut normalized = RgInvocation {
        words: Vec::new(),
        literal: Vec::new(),
        glob: Vec::new(),
    };
    for (i, word) in words.iter().enumerate() {
        let quoted = literal_at(i);
        ended |= word == "--" && !quoted;
        if !ended
            && !quoted
            && let Some(cluster) = word.strip_prefix('-')
            && cluster.bytes().all(|byte| byte.is_ascii_alphabetic())
            && cluster.contains(['r', 'R'])
        {
            if cluster.ends_with('r') && !pattern_from_option && count_operands(i + 1) >= 2 {
                return Err(ShellError::new(
                    "invalid_request",
                    "rg -r is ambiguous here: in ripgrep -r means --replace and takes the next word as the replacement, which would search for different text. rg always recurses; drop -r.",
                    json!({"command":"rg", "hint":"Write rg PATTERN PATH (it is recursive), e.g. rg -n \"needle\" /docs. To rewrite text use sed."}),
                ));
            }
            dropped = true;
            let rest = cluster.replace(['r', 'R'], "");
            if !rest.is_empty() {
                normalized.words.push(format!("-{rest}"));
                normalized.literal.push(false);
                normalized.glob.push(false);
            }
        } else {
            normalized.words.push(word.clone());
            normalized.literal.push(quoted);
            normalized.glob.push(glob.get(i).copied().unwrap_or(false));
        }
    }
    Ok(dropped.then_some(normalized))
}

pub(super) fn dispatch(cx: &mut CommandContext<'_, '_>) -> Result<Segment> {
    if cx.name == "rg"
        && let Some(spec) = cx.spec
        && let Some(normalized) = normalize_rg(cx.argv, cx.literal, cx.glob, spec)?
    {
        let args = registry::args(
            cx.name,
            cx.spec,
            &normalized.words,
            &normalized.literal,
            &normalized.glob,
        )?;
        let mut result = search(cx, &args)?;
        let note = "rg: ignored -r/-R: rg always recurses (in ripgrep -r means --replace, which the VFS does not support).";
        result.stderr = if result.stderr.is_empty() {
            note.to_owned()
        } else {
            format!("{note}\n{}", result.stderr)
        };
        return Ok(result);
    }
    let args = registry::args(cx.name, cx.spec, cx.argv, cx.literal, cx.glob)?;
    if cx.name == "zgrep" {
        return compressed(cx, &args);
    }
    search(cx, &args)
}

/// Search regular virtual sources, preserving walk and display metadata.
fn search(cx: &mut CommandContext<'_, '_>, args: &Options<'_>) -> Result<Segment> {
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
        Some(matcher(cx, args, &patterns)?)
    };
    let mut paths = cx.run.paths(args, offset)?;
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
    let mut depth_cut = false;
    let mut indexed = false;
    if recursive {
        if paths.is_empty() {
            paths.push(cx.run.session.cwd.clone());
        }
        let mut walk = Walk::new(args, rg, cx.run.limits.max_depth)?;
        let roots: Vec<_> = paths.iter().filter(|path| *path != "-").collect();
        let stdin_count = paths.len() - roots.len();
        let mut entries = Vec::new();
        // A missing or unreadable root invalidates this recursive file set.
        // Explicit stdin remains usable when the walk reports an error.
        for path in roots.iter().copied() {
            match cx.run.filesystem.stat(path) {
                Ok(entry) => entries.push(entry),
                Err(error) if matches!(error.code, "not_found" | "permission_denied") => {
                    if roots.len() == 1 && stdin_count == 0 {
                        return Err(error);
                    }
                    errors.push(error);
                    entries.clear();
                    break;
                }
                Err(_) => {}
            }
        }
        walk.stdin_count = stdin_count;
        walk.sources
            .extend((0..stdin_count).map(|_| Source::stdin(true)));
        let hint_roots: Vec<_> = entries
            .iter()
            .filter(|entry| entry.kind == FileKind::Directory)
            .map(|entry| entry.path.clone())
            .collect();
        walk.breadth_first(cx, entries.into_iter())?;
        walk_truncated =
            walk.truncated_files || walk.truncated_depth && walk.explicit_depth.is_none();
        let literal = args.has("-F")
            || cx.invocation == "fgrep"
            || (!rg && !args.has("-E") && cx.invocation != "egrep");
        if literal
            && !paths_only
            && !args.has("-v")
            && !args.has("-L")
            && let [pattern] = patterns.as_slice()
        {
            let mut remaining = cx.run.limits.max_files;
            for path in hint_roots {
                if remaining == 0 {
                    break;
                }
                let hints = LiteralSearch {
                    pattern: (*pattern).to_owned(),
                    ignore_case: args.has("-i"),
                    max_depth: walk.depth_limit,
                    max_files: remaining,
                    hidden: walk.hidden,
                };
                let candidates = cx.run.filesystem.literal_candidates(&path, hints);
                let limit = remaining;
                remaining = remaining.saturating_sub(candidates.len());
                for candidate in candidates.into_iter().take(limit) {
                    if candidate.kind == FileKind::File {
                        // Hints never displace a file from the PHP live-walk
                        // budget. The body is still read and matched below.
                        indexed |= walk
                            .seen
                            .contains(candidate.canonical_path.as_ref().unwrap_or(&candidate.path))
                            || (walk_truncated && walk.add_file(candidate, true));
                    }
                }
            }
        }
        walked_dir = walk.has_directory;
        depth_cut = walk.truncated_depth;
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
        result.truncated = walk_truncated || depth_cut;
        result.result = json!({"truncated":result.truncated});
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
    let render = SearchOptions::parse(args)?;
    let mut lines = SearchOutput::default();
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
        let lines_before = lines.rows.len();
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
                lines.push(cx, path.as_bytes().to_vec())?;
            }
        } else if args.has("-c") {
            let prefix = label.map_or_else(String::new, |label| format!("{label}:"));
            lines.push(cx, format!("{prefix}{count}").into_bytes())?;
        } else {
            shown = shown.saturating_add(lines.rows.len() - lines_before);
            if shown > display_cap {
                lines.rows.truncate(display_cap);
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
        u8::from(lines.rows.is_empty())
    } else {
        u8::from(!matched_any)
    };
    if !errors.is_empty() && !(args.has("-q") && matched_any) {
        status = 2;
    }
    let mut result = Segment {
        stdout: lines.into_bytes(),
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
    if indexed {
        result.result["indexed"] = json!(true);
    }
    if !canonical.is_empty() {
        result.result["canonical_paths"] = json!(canonical);
    }
    Ok(result)
}

/// Decode complete gzip inputs before matching. Output stays within the
/// same pipe ceiling as plain search, including when stdout is displayed.
fn compressed(cx: &mut CommandContext<'_, '_>, args: &Options<'_>) -> Result<Segment> {
    let (patterns, offset) = if let Some(values) = args.values.get("-e") {
        (values.clone(), 0)
    } else {
        let pattern = args
            .operands
            .first()
            .ok_or_else(|| ShellError::invalid("zgrep requires a pattern."))?;
        (vec![*pattern], 1)
    };
    let matcher = matcher(cx, args, &patterns)?;
    let render = SearchOptions::parse(args)?;
    let mut paths = cx.run.paths(args, offset)?;
    if paths.is_empty() {
        paths.push("-".to_owned());
    }
    let with_filename = args.has("-H") || paths.len() > 1 && !args.has("-h");
    let mut lines = SearchOutput::default();
    let mut matched = false;
    let limit = super::archive::cap(cx);
    let mut decoded_total = 0usize;
    for path in paths {
        cx.checkpoint()?;
        let source = cx.run.input_file(&path, cx.stdin)?;
        let name = (path != "-").then_some(path.as_str());
        let label = name.filter(|_| with_filename);
        let content = super::archive::decode_gzip(&source, limit, name.unwrap_or("stdin"))?;
        decoded_total = decoded_total.saturating_add(content.len());
        cx.run.check_pipe(decoded_total)?;
        let count = render.matches(cx, &matcher, &content, label, usize::MAX, &mut lines)?;
        matched |= count != 0;
        if args.has("-l") {
            if count > 0 {
                lines.push(cx, name.unwrap_or("(standard input)").as_bytes().to_vec())?;
            }
        } else if args.has("-c") {
            let prefix = label.map_or_else(String::new, |label| format!("{label}:"));
            lines.push(cx, format!("{prefix}{count}").into_bytes())?;
        }
    }
    Ok(Segment {
        stdout: if args.has("-q") {
            Vec::new()
        } else {
            lines.into_bytes()
        },
        status: u8::from(!matched),
        class: Some("read-transform"),
        ..Segment::default()
    })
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
    stdin_count: usize,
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
            stdin_count: 0,
            seen: BTreeSet::new(),
            includes,
            excludes,
            types,
            hidden: !rg || args.has("--hidden"),
            has_directory: false,
            truncated_files: false,
            truncated_depth: false,
            explicit_depth,
            depth_limit: explicit_depth.unwrap_or(default_depth).min(25),
        })
    }

    /// Queue directories in mount order, including across multiple roots.
    /// This keeps the file budget on the breadth-first prefix used by PHP.
    fn breadth_first(
        &mut self,
        cx: &mut CommandContext<'_, '_>,
        roots: impl Iterator<Item = crate::Entry>,
    ) -> Result<()> {
        let mut directories = VecDeque::new();
        let mut seen_dirs = BTreeSet::new();
        for entry in roots {
            if entry.kind == FileKind::Directory {
                directories.push_back((entry, 0));
            } else {
                self.add_file(entry, false);
            }
        }
        while let Some((directory, depth)) = directories.pop_front() {
            cx.checkpoint()?;
            if !seen_dirs.insert(directory.path.clone()) {
                continue;
            }
            if depth >= self.depth_limit {
                self.truncated_depth = true;
                continue;
            }
            self.has_directory = true;
            let entries = match cx.run.filesystem.list_bounded(
                &directory.path,
                1000,
                cx.run.limits.max_files.max(100),
            ) {
                Ok(entries) => entries,
                Err(_) => continue,
            };
            for entry in entries {
                cx.checkpoint()?;
                if entry.alias || (!self.hidden && entry.name.starts_with('.')) {
                    continue;
                }
                if entry.kind == FileKind::Directory {
                    directories.push_back((entry, depth + 1));
                } else {
                    if self.accepts(&entry)
                        && self.sources.len().saturating_sub(self.stdin_count)
                            >= cx.run.limits.max_files
                        && !self
                            .seen
                            .contains(entry.canonical_path.as_ref().unwrap_or(&entry.path))
                    {
                        self.truncated_files = true;
                        return Ok(());
                    }
                    self.add_file(entry, true);
                }
            }
        }
        Ok(())
    }

    fn accepts(&self, entry: &crate::Entry) -> bool {
        let matches =
            |pattern: &Pattern| pattern.matches(&entry.name) || pattern.matches(&entry.path);
        (self.includes.is_empty() || self.includes.iter().any(matches))
            && !self.excludes.iter().any(matches)
            && (self.types.is_empty()
                || entry.name.rsplit_once('.').is_some_and(|(_, ext)| {
                    self.types
                        .iter()
                        .any(|value| value.eq_ignore_ascii_case(ext))
                }))
    }

    /// Keep a friendly path for the output and deduplicate by canonical identity.
    fn add_file(&mut self, entry: crate::Entry, walked: bool) -> bool {
        let key = entry.canonical_path.as_ref().unwrap_or(&entry.path);
        if !self.accepts(&entry) || !self.seen.insert(key.clone()) {
            return false;
        }
        self.sources.push(Source {
            label: Some(entry.path),
            canonical: entry.canonical_path.filter(|_| walked),
            stdin: false,
        });
        true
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

/// Track byte cost while emitting rows so repeated path labels and context
/// cannot allocate an oversized pipe before the executor gets control back.
#[derive(Default)]
struct SearchOutput {
    rows: Vec<Vec<u8>>,
    bytes: usize,
}

impl SearchOutput {
    fn push(&mut self, cx: &CommandContext<'_, '_>, line: Vec<u8>) -> Result<()> {
        self.bytes = self.bytes.saturating_add(line.len()).saturating_add(1);
        cx.run.check_pipe(self.bytes)?;
        self.rows.push(line);
        Ok(())
    }

    fn into_bytes(self) -> Vec<u8> {
        self.rows
            .into_iter()
            .flat_map(|line| line.into_iter().chain(*b"\n"))
            .collect()
    }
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
    /// Share the line matcher options with compressed search.
    fn parse(args: &Options<'_>) -> Result<Self> {
        Ok(Self {
            invert: args.has("-v"),
            only: args.has("-o"),
            number: args.has("-n"),
            count_only: args.has("-c") || args.has("-l") || args.has("-L") || args.has("-q"),
            max: integer(args, "-m")?.unwrap_or(usize::MAX),
            before: integer(args, "-B")?.or(integer(args, "-C")?).unwrap_or(0),
            after: integer(args, "-A")?.or(integer(args, "-C")?).unwrap_or(0),
        })
    }

    /// Build matching and context ranges once, then emit each line at most
    /// once. Stop rendering after the first row beyond the display budget.
    fn matches(
        &self,
        cx: &CommandContext<'_, '_>,
        matcher: &Matcher,
        content: &[u8],
        label: Option<&str>,
        cap: usize,
        out: &mut SearchOutput,
    ) -> Result<usize> {
        let binary = std::str::from_utf8(content).is_err();
        let matcher = if binary {
            &matcher.binary
        } else {
            &matcher.text
        };
        let initial = out.rows.len();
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
        let row = |index: usize, separator: char, bytes: &[u8]| {
            let mut line = Vec::new();
            if let Some(label) = label {
                line.extend_from_slice(format!("{label}{separator}").as_bytes());
            }
            if self.number {
                line.extend_from_slice(format!("{}{separator}", index + 1).as_bytes());
            }
            line.extend_from_slice(bytes);
            line
        };
        if self.only && !self.invert {
            let mut emitted = 0;
            for index in selected {
                for piece in matcher.find_iter(lines[index]) {
                    let piece = piece.map_err(|_| regex_error())?;
                    if piece.start() == piece.end() {
                        continue;
                    }
                    out.push(cx, row(index, ':', piece.as_bytes()))?;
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
                out.push(cx, b"--".to_vec())?;
            }
            for (index, line) in lines.iter().enumerate().take(stop).skip(start) {
                let separator = if selection.peek() == Some(&index) {
                    selection.next();
                    ':'
                } else {
                    '-'
                };
                out.push(cx, row(index, separator, line))?;
                if out.rows.len() - initial > cap {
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
