//! Governed mutations. The shell plans operands and reports outcomes, while
//! the mount owns resource permissions, storage preconditions and staging.

use super::{CommandContext, Result, Run, Segment, registry};
use crate::{Entry, FileKind, Mutation, Options, RedirectMode, ShellError, normalize_path};
use serde_json::json;

/// Refuse unsupported mutation semantics ahead of script side effects.
pub(super) fn validate_options(name: &str, words: &[String], literal: &[bool]) -> Result<()> {
    for (word, quoted) in words
        .iter()
        .zip(literal)
        .take_while(|(word, _)| word.as_str() != "--")
    {
        if *quoted {
            continue;
        }
        let short = word
            .strip_prefix('-')
            .filter(|flags| flags.bytes().all(|byte| byte.is_ascii_alphabetic()));
        let contains = |letter| short.is_some_and(|flags| flags.contains(letter));
        let refusal = match name {
            "ln" if word == "--symbolic" || contains('s') => Some((
                "ln -s requires first-class VFS symlink entries, which are not enabled.",
                "Use cp, or reference the canonical /files/by-id path.",
            )),
            "touch" if contains('d') || contains('r') || contains('t') => Some((
                "touch -d/-r/-t are not supported because VFS does not expose manual mtime changes.",
                "Use touch without a time to update the modification time.",
            )),
            _ => None,
        };
        if let Some((message, suggestion)) = refusal {
            return Err(ShellError::new(
                "unsupported",
                message,
                json!({"command":name,"suggestion":suggestion}),
            ));
        }
    }
    Ok(())
}

pub(super) fn dispatch(cx: &mut CommandContext<'_, '_>) -> Result<Segment> {
    let args = registry::args(cx.name, cx.spec, cx.argv, cx.literal, cx.glob)?;
    match cx.name {
        "mktemp" => mktemp(cx, &args),
        "split" | "csplit" => split(cx, &args),
        "cp" | "mv" | "ln" => transfer(cx, &args),
        _ => mutate_paths(cx, &args),
    }
}

/// Apply a single-path mutation to each expanded operand. Authorization
/// follows expansion so a truncated glob cannot request an approval.
fn mutate_paths(cx: &mut CommandContext<'_, '_>, args: &Options<'_>) -> Result<Segment> {
    let name = cx.name;
    let paths = cx.run.paths(args, 0)?;
    let recursive = args.has("-r") || args.has("-R");
    let empty_dir = cx.invocation == "rmdir" || args.has("-d");
    if name == "truncate" {
        match args.value("-s") {
            None => return Err(ShellError::invalid("truncate requires -s 0 or --size=0.")),
            Some(size) if size.is_empty() || size.bytes().any(|b| b != b'0') => {
                return Err(ShellError::new(
                    "unsupported",
                    "VFS truncate supports only size 0.",
                    json!({"suggestion":"Use head -c N file > /files/new to keep a prefix."}),
                ));
            }
            _ => {}
        }
    }
    let class = if name == "rm" { "destructive" } else { "write" };
    if let Some(first) = paths.first() {
        cx.run.authorize(first)?;
    } else if !(name == "tee" || name == "rm" && args.has("-f")) {
        let requirement = if name == "truncate" {
            "a path"
        } else {
            "at least one path"
        };
        return Err(ShellError::invalid(format!(
            "{name} requires {requirement}."
        )));
    }
    let mut lines = Vec::new();
    each_operand(cx.run, &paths, |run, path| {
        let operation = match name {
            "mkdir" => {
                if let Some(entry) = run.stat_optional(path)? {
                    if args.has("-p") && entry.kind == FileKind::Directory {
                        return Ok(());
                    }
                    return Err(ShellError::new(
                        "invalid_request",
                        format!("mkdir: cannot create directory '{path}': File exists"),
                        json!({"path":path,"hint":"Use mkdir -p to accept existing folders."}),
                    ));
                }
                if !args.has("-p") {
                    run.filesystem.check_directory(parent(path))?;
                }
                Mutation::Directory(path)
            }
            "touch" => {
                if args.has("-c") && run.stat_optional(path)?.is_none() {
                    return Ok(());
                }
                Mutation::Touch(path)
            }
            "truncate" => Mutation::Truncate(path),
            "tee" => {
                let mode = if args.has("-a") {
                    RedirectMode::Append
                } else {
                    RedirectMode::Overwrite
                };
                return run.write_redirect(path, mode, cx.stdin);
            }
            "rm" => {
                let Some(entry) = run.stat_optional(path)? else {
                    return if args.has("-f") {
                        Ok(())
                    } else {
                        Err(missing(path))
                    };
                };
                if entry.kind == FileKind::Directory && !recursive {
                    if !empty_dir {
                        return Err(ShellError::new(
                            "invalid_request",
                            format!("rm: cannot remove '{path}': Is a directory"),
                            json!({"path":path,"hint":"Use rm -r for folders (rmdir / rm -d for empty folders)."}),
                        ));
                    }
                    if !run.filesystem.list_bounded(path, 1, 2000)?.is_empty() {
                        return Err(ShellError::new(
                            "invalid_request",
                            format!("rm: cannot remove '{path}': Directory not empty"),
                            json!({"path":path,"hint":"Use rm -r to remove a folder and its contents."}),
                        ));
                    }
                }
                Mutation::Remove { path, recursive }
            }
            _ => return Err(ShellError::unsupported("Unknown mutation.")),
        };
        let changed = run.filesystem.mutate(operation)?;
        lines.push(format!("{} {}", changed.status, changed.path));
        Ok(())
    })?;
    if name == "tee" {
        return Ok(Segment {
            stdout: cx.stdin.to_vec(),
            result: json!({"written":paths}),
            class: Some(class),
            ..Segment::default()
        });
    }
    Ok(output(lines, class))
}

/// Resolve the target without bypassing the mount's source and target checks.
fn transfer(cx: &mut CommandContext<'_, '_>, args: &Options<'_>) -> Result<Segment> {
    let mut paths = cx.run.paths(args, 0)?;
    let name = cx.name;
    if paths.len() < 2 || name == "ln" && paths.len() != 2 {
        let message = format!("{name} requires source and destination paths.");
        return Err(if name == "ln" {
            ShellError::invalid(message)
        } else {
            ShellError::new(
                "invalid_request",
                message,
                json!({"hint": format!("{name} SRC DEST or {name} SRC... DIR/")}),
            )
        });
    }
    let destination = paths
        .pop()
        .ok_or_else(|| ShellError::invalid("Missing destination."))?;
    cx.run.authorize(&destination)?;
    let existing = cx.run.stat_optional(&destination)?;
    let into_dir = name != "ln"
        && existing
            .as_ref()
            .is_some_and(|e| e.kind == FileKind::Directory);
    if paths.len() > 1 && !into_dir {
        return Err(ShellError::new(
            "invalid_request",
            format!("{name}: target '{destination}' is not a directory"),
            json!({"path":destination,"hint":format!("Create it first (mkdir -p {destination}) when copying several sources.")}),
        ));
    }
    if name == "ln" && existing.is_some() && !args.has("-f") {
        return Err(ShellError::new(
            "invalid_request",
            format!("ln: '{destination}' already exists"),
            json!({"path":destination,"hint":"Use ln -f to replace it."}),
        ));
    }
    let mut lines = Vec::new();
    each_operand(cx.run, &paths, |run, source| {
        let target = if into_dir {
            normalize_path(leaf(source), &destination)
        } else {
            destination.clone()
        };
        if name == "mv" {
            if source != target
                && let Some(entry) = run.stat_optional(&target)?
            {
                if args.has("-n") {
                    return Ok(());
                }
                if !args.has("-f") {
                    return Err(ShellError::new(
                        "invalid_request",
                        format!("mv: '{target}' already exists"),
                        json!({"path":target,"hint":"Use mv -f to replace it, or -n to skip existing files."}),
                    ));
                }
                if entry.kind == FileKind::Directory {
                    return Err(ShellError::new(
                        "invalid_request",
                        format!("mv: cannot overwrite directory '{target}'"),
                        json!({"path":target}),
                    ));
                }
            }
            let moved = run.filesystem.mutate(Mutation::Move {
                source,
                destination: &target,
                replace: args.has("-f") && !args.has("-n"),
            })?;
            lines.push(if moved.status == "unchanged" {
                format!("unchanged {source}")
            } else {
                format!("moved {source} -> {}", moved.path)
            });
        } else if name == "cp" && run.filesystem.stat(source)?.kind == FileKind::Directory {
            if !(args.has("-r") || args.has("-R") || args.has("-a")) {
                return Err(ShellError::new(
                    "invalid_request",
                    format!("cp: -r not specified; omitting directory '{source}'"),
                    json!({"path":source,"hint":"Use cp -r to copy folders."}),
                ));
            }
            copy_tree(run, source, &target, args.has("-n"), &mut lines)?;
        } else {
            copy_file(run, source, &target, args.has("-n"), &mut lines)?;
        }
        Ok(())
    })?;
    Ok(output(lines, "write"))
}

/// Read exact bytes for replacement. New destination copies use the mount
/// operation so a mount can preserve metadata or copy without buffering.
fn copy_file(
    run: &mut Run<'_>,
    source: &str,
    target: &str,
    no_clobber: bool,
    lines: &mut Vec<String>,
) -> Result<()> {
    if source == target {
        return Err(ShellError::new(
            "invalid_request",
            format!("cp: '{source}' and '{target}' are the same file"),
            json!({"path":source}),
        ));
    }
    if let Some(existing) = run.stat_optional(target)? {
        if existing.kind == FileKind::Directory {
            return Err(ShellError::new(
                "invalid_request",
                format!("cp: cannot overwrite directory '{target}' with a file"),
                json!({"path":target}),
            ));
        }
        if no_clobber {
            return Ok(());
        }
        let bytes = run.read(source)?.bytes;
        run.filesystem.overwrite(target, &bytes, None)?;
    } else {
        run.filesystem.mutate(Mutation::Copy {
            source,
            destination: target,
        })?;
    }
    lines.push(format!("copied {source} -> {target}"));
    Ok(())
}

/// Resolve the bounded tree before staging anything. Walk immediate files
/// first and skip alias directories to avoid revisiting their targets.
fn copy_tree(
    run: &mut Run<'_>,
    source: &str,
    target: &str,
    no_clobber: bool,
    lines: &mut Vec<String>,
) -> Result<()> {
    let prefix = format!("{}/", source.trim_end_matches('/'));
    if target == source || target.starts_with(&prefix) {
        return Err(ShellError::new(
            "invalid_request",
            format!("cp: cannot copy a directory, '{source}', into itself, '{target}'"),
            json!({"path":source}),
        ));
    }
    let too_large = || {
        ShellError::new(
            "invalid_request",
            format!(
                "cp -r: {source} has more files or levels than the VFS budget allows (maxFiles/maxDepth); nothing was copied."
            ),
            json!({"path":source,"hint":"Raise maxFiles/maxDepth or copy sub-folders separately."}),
        )
    };
    let mut pending = vec![(source.to_owned(), 0)];
    let mut directories = Vec::new();
    let mut files = Vec::new();
    while let Some((path, depth)) = pending.pop() {
        run.budget.step()?;
        let limit = run
            .limits
            .max_files
            .saturating_sub(files.len() + directories.len())
            .saturating_add(1);
        let entries = run
            .filesystem
            .list_bounded(&path, limit, limit.saturating_mul(2))?;
        if entries.len() >= limit || !entries.is_empty() && depth >= run.limits.max_depth {
            return Err(too_large());
        }
        directories.push(path);
        let mut children = Vec::new();
        for entry in entries {
            match entry.kind {
                FileKind::File => files.push(entry.path),
                FileKind::Directory if !entry.alias => children.push((entry.path, depth + 1)),
                FileKind::Directory => {}
            }
        }
        pending.extend(children.into_iter().rev());
    }
    let target_for = |path: &str| {
        path.strip_prefix(&prefix).map_or_else(
            || target.to_owned(),
            |relative| normalize_path(relative, target),
        )
    };
    for path in directories {
        run.budget.check_time()?;
        run.filesystem
            .mutate(Mutation::Directory(&target_for(&path)))?;
    }
    for path in files {
        run.budget.check_time()?;
        copy_file(run, &path, &target_for(&path), no_clobber, lines)?;
    }
    Ok(())
}

/// Ask the host for random path components and let it atomically create the
/// selected name. A collision can never replace an existing file.
fn mktemp(cx: &mut CommandContext<'_, '_>, args: &Options<'_>) -> Result<Segment> {
    let cwd = &cx.run.session.cwd;
    let directory = args
        .value("-p")
        .map_or_else(|| "/files/tmp".into(), |path| normalize_path(path, cwd));
    cx.run.authorize(&directory)?;
    if directory != "/files" && !directory.starts_with("/files/") {
        return Err(ShellError::new(
            "not_writable",
            format!("Path is not writable through VFS: {directory}"),
            json!({"path":directory}),
        ));
    }
    let template = leaf(args.operands.first().copied().unwrap_or("tmp.XXXXXXXXXX"));
    let template = if template.contains("XXX") {
        template.to_owned()
    } else {
        format!("{template}.XXXXXXXX")
    };
    let runs = pcre2::bytes::Regex::new("X{3,}")
        .map_err(|_| ShellError::invalid("Invalid temporary-name pattern."))?;
    for _ in 0..10 {
        cx.checkpoint()?;
        let mut name = String::new();
        let mut previous = 0;
        for run in runs.find_iter(template.as_bytes()) {
            let at = run.map_err(|_| ShellError::invalid("Invalid temporary-name pattern."))?;
            name.push_str(&template[previous..at.start()]);
            let length = at.end() - at.start();
            let component = cx.run.filesystem.temporary_name_component(length)?;
            if component.len() != length || !component.bytes().all(|b| b.is_ascii_alphanumeric()) {
                return Err(ShellError::invalid("Invalid temporary-name component."));
            }
            name.push_str(&component);
            previous = at.end();
        }
        name.push_str(&template[previous..]);
        let path = normalize_path(&name, &directory);
        if cx.run.stat_optional(&path)?.is_some() {
            continue;
        }
        let operation = if args.has("-d") {
            Mutation::Directory(&path)
        } else {
            Mutation::Create(&path)
        };
        let created = cx.run.filesystem.mutate(operation)?;
        return Ok(output(vec![created.path], "write"));
    }
    Err(ShellError::invalid(
        "mktemp could not allocate a unique path.",
    ))
}

/// Plan bounded split output before staging the files. Line framing preserves
/// the exact newline bytes in the original file.
fn split(cx: &mut CommandContext<'_, '_>, args: &Options<'_>) -> Result<Segment> {
    let context = cx.name == "csplit";
    let paths = if context {
        Vec::new()
    } else {
        cx.run.paths(args, 0)?
    };
    let Some(source) = args.operands.first() else {
        return Err(ShellError::invalid(if context {
            "csplit requires an input path and a pattern."
        } else {
            "split requires an input path."
        }));
    };
    let source = paths
        .first()
        .cloned()
        .unwrap_or_else(|| normalize_path(source, &cx.run.session.cwd));
    let pattern = args.operands.get(1).copied();
    if context && pattern.is_none() {
        return Err(ShellError::invalid(
            "csplit requires a split pattern (line number or /regex/).",
        ));
    }
    let (prefix, width) = if context {
        (args.value("-f").unwrap_or("xx"), "-n")
    } else {
        (pattern.unwrap_or("x"), "-a")
    };
    let prefix = normalize_path(prefix, &cx.run.session.cwd);
    cx.run.authorize(&prefix)?;
    let content = cx.run.read(&source)?.bytes;
    let width = positive(args, width, 2)?.min(1024);
    let mut chunks = Vec::new();
    let lines = || content.split_inclusive(|b| *b == b'\n');
    if context {
        let pattern = pattern.unwrap_or_default();
        let at = if !pattern.is_empty() && pattern.bytes().all(|b| b.is_ascii_digit()) {
            pattern
                .parse::<usize>()
                .unwrap_or(usize::MAX)
                .saturating_sub(1)
        } else if let Some(regex) = pattern.strip_prefix('/').and_then(|p| p.strip_suffix('/')) {
            let regex = pcre2::bytes::Regex::new(regex).ok();
            lines()
                .position(|line| {
                    regex.as_ref().is_some_and(|r| {
                        r.is_match(line.strip_suffix(b"\n").unwrap_or(line))
                            .unwrap_or(false)
                    })
                })
                .ok_or_else(|| ShellError::invalid(format!("csplit: {pattern}: no match.")))?
        } else {
            return Err(ShellError::unsupported(
                "csplit supports a line number or a /regex/ pattern.",
            ));
        };
        let offset = lines().take(at).map(<[u8]>::len).sum();
        chunks.extend([&content[..offset], &content[offset..]]);
    } else if args.value("-b").is_some() || args.value("-n").is_some() {
        let size = if let Some(value) = args.value("-b") {
            byte_size(value)?
        } else {
            content.len().div_ceil(positive(args, "-n", 1)?).max(1)
        };
        check_chunk_count(content.len().div_ceil(size), cx.run.limits.max_files)?;
        chunks.extend(content.chunks(size));
    } else {
        let count = positive(args, "-l", 1000)?;
        check_chunk_count(lines().count().div_ceil(count), cx.run.limits.max_files)?;
        let mut offset = 0;
        let mut start = 0;
        for (index, line) in lines().enumerate() {
            offset += line.len();
            if (index + 1) % count == 0 {
                chunks.push(&content[start..offset]);
                start = offset;
            }
        }
        if start < content.len() {
            chunks.push(&content[start..]);
        }
    }
    let mut written = Vec::new();
    let mut sizes = Vec::new();
    for (index, chunk) in chunks.into_iter().enumerate() {
        cx.run.budget.check_time()?;
        let path = format!(
            "{prefix}{}",
            suffix(index, width, context || args.has("-d"))
        );
        cx.run.filesystem.overwrite(&path, chunk, None)?;
        written.push(path);
        sizes.push(chunk.len().to_string());
    }
    if context {
        return Ok(output(
            if args.has("-s") { Vec::new() } else { sizes },
            "write",
        ));
    }
    let mut result = output(written.clone(), "write");
    result.result = json!({"written":written});
    Ok(result)
}

fn check_chunk_count(count: usize, limit: usize) -> Result<()> {
    if count > limit {
        return Err(ShellError::new(
            "invalid_request",
            format!("split would create {count} files (maxFiles {limit}); nothing was written."),
            json!({"hint":"Use larger pieces or raise maxFiles."}),
        ));
    }
    Ok(())
}

fn byte_size(value: &str) -> Result<usize> {
    let (digits, scale) = match value.as_bytes().last() {
        Some(b'k' | b'K') => (&value[..value.len() - 1], 1024usize),
        Some(b'm' | b'M') => (&value[..value.len() - 1], 1024usize.pow(2)),
        Some(b'g' | b'G') => (&value[..value.len() - 1], 1024usize.pow(3)),
        _ => (value, 1),
    };
    digits
        .parse::<usize>()
        .ok()
        .and_then(|n| n.checked_mul(scale))
        .map(|n| n.max(1))
        .ok_or_else(|| {
            ShellError::invalid("split -b requires a byte count such as 1000, 10k, or 1M.")
        })
}

fn positive(args: &Options<'_>, key: &str, default: usize) -> Result<usize> {
    args.value(key).map_or(Ok(default), |value| {
        value
            .parse::<usize>()
            .ok()
            .filter(|n| *n > 0)
            .ok_or_else(|| ShellError::invalid(format!("{key} requires a positive integer.")))
    })
}

fn suffix(mut index: usize, width: usize, numeric: bool) -> String {
    if numeric {
        return format!("{index:0width$}");
    }
    let mut letters = Vec::new();
    loop {
        letters.push(char::from(b'a' + (index % 26) as u8));
        let next = index / 26;
        if next == 0 {
            break;
        }
        index = next - 1;
    }
    letters.resize(letters.len().max(width), 'a');
    letters.into_iter().rev().collect()
}

/// Report per-operand errors after attempting the remaining eligible paths.
/// Approval, unsupported and conflict stop at once.
fn each_operand(
    run: &mut Run<'_>,
    paths: &[String],
    mut operation: impl FnMut(&mut Run<'_>, &str) -> Result<()>,
) -> Result<()> {
    let mut first = None;
    let mut failed = Vec::new();
    let mut completed = Vec::new();
    for path in paths {
        run.budget.step()?;
        match operation(run, path) {
            Ok(()) => completed.push(path),
            Err(mut error)
                if paths.len() == 1
                    || matches!(error.code, "approval_required" | "unsupported" | "conflict") =>
            {
                if error.code != "approval_required" && !completed.is_empty() {
                    merge_context(&mut error, json!({"completed_paths":completed}));
                }
                return Err(error);
            }
            Err(error) => {
                failed.push(json!({"path":path,"code":error.code,"message":error.message}));
                first.get_or_insert(error);
            }
        }
    }
    if let Some(mut error) = first {
        if failed.len() > 1 {
            error
                .message
                .push_str(&format!(" (and {} more failures)", failed.len() - 1));
        }
        merge_context(
            &mut error,
            json!({"failed":failed,"completed_paths":completed}),
        );
        return Err(error);
    }
    Ok(())
}

fn merge_context(error: &mut ShellError, additions: serde_json::Value) {
    let mut context = error.context.as_object().cloned().unwrap_or_default();
    if let serde_json::Value::Object(additions) = additions {
        context.extend(additions);
    }
    error.context = serde_json::Value::Object(context);
}

impl Run<'_> {
    /// Treat only a confirmed missing entry as absent. Preserve policy errors.
    pub(super) fn stat_optional(&mut self, path: &str) -> Result<Option<Entry>> {
        match self.filesystem.stat(path) {
            Ok(entry) => Ok(Some(entry)),
            Err(error) if error.code == "not_found" => Ok(None),
            Err(error) => Err(error),
        }
    }
}

pub(super) fn missing(path: &str) -> ShellError {
    ShellError::new(
        "not_found",
        format!("Path not found: {path}"),
        json!({"path":path}),
    )
}

pub(super) fn leaf(path: &str) -> &str {
    path.trim_end_matches('/').rsplit('/').next().unwrap_or("")
}

pub(super) fn parent(path: &str) -> &str {
    path.trim_end_matches('/')
        .rsplit_once('/')
        .map(|(parent, _)| parent)
        .filter(|parent| !parent.is_empty())
        .unwrap_or("/")
}

pub(super) fn output(lines: Vec<String>, class: &'static str) -> Segment {
    Segment {
        stdout: lines
            .into_iter()
            .flat_map(|line| line.into_bytes().into_iter().chain(*b"\n"))
            .collect(),
        class: Some(class),
        ..Segment::default()
    }
}
