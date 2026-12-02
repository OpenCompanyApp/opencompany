//! Byte-preserving read commands and two-file comparisons.

use super::{Result, Run, Segment};
use crate::{DiffOptions, LineDiff, Options, ShellError, normalize_path};
use serde_json::json;
use std::borrow::Cow;
use std::collections::{BTreeSet, VecDeque};
use std::ops::Range;

impl Run<'_> {
    /// Head and tail slice bytes or complete lines without inventing line ends.
    pub(super) fn head_tail(
        &mut self,
        args: &Options<'_>,
        stdin: &[u8],
        head: bool,
    ) -> Result<Segment> {
        let name = if head { "head" } else { "tail" };
        let (mut value, mut bytes) = args.numeric.map_or(("10", false), |value| {
            (
                value.trim_end_matches(char::is_alphabetic),
                value.ends_with('c'),
            )
        });
        if let Some(lines) = args.value("-n") {
            (value, bytes) = (lines, false);
        }
        if let Some(count) = args.value("-c") {
            (value, bytes) = (count, true);
        }
        let (sign, count) = size(value).ok_or_else(|| {
            let unit = if bytes { "bytes" } else { "lines" };
            ShellError::invalid(format!("{name}: invalid number of {unit}: \"{value}\"."))
        })?;
        let mut output = Vec::new();
        let mut paths = self.paths(args, 0)?;
        if paths.is_empty() {
            paths.push("-".to_owned());
        }
        let header = if paths.len() > 1 {
            !args.has("-q")
        } else {
            args.has("-v")
        };
        for (index, path) in paths.iter().enumerate() {
            let input = self.input_file(path, stdin)?;
            if header {
                let name = if path == "-" { "standard input" } else { path };
                if index > 0 {
                    output.push(b'\n');
                }
                output.extend(format!("==> {name} <==\n").bytes());
            }
            if bytes {
                output.extend_from_slice(&input[bounds(input.len(), sign, count, head)]);
            } else {
                let lines: Vec<_> = input.split_inclusive(|&byte| byte == b'\n').collect();
                for line in &lines[bounds(lines.len(), sign, count, head)] {
                    output.extend_from_slice(line);
                }
            }
        }
        Ok(Segment {
            stdout: output,
            class: Some("read"),
            ..Segment::default()
        })
    }

    /// Compare two authorized content streams and choose the agent-facing
    /// output form after checking equality. Both "-" operands share stdin.
    pub(super) fn diff(&mut self, args: &Options<'_>, stdin: &[u8]) -> Result<Segment> {
        let paths = self.paths(args, 0)?;
        let [left, right] = paths.as_slice() else {
            return Err(ShellError::hint(
                "diff requires exactly two paths.",
                "diff [-u] OLD NEW, or diff -r DIR1 DIR2",
            ));
        };
        let mut left = left.clone();
        let mut right = right.clone();
        let (left_dir, right_dir) = (self.is_directory(&left)?, self.is_directory(&right)?);
        if left_dir && right_dir {
            return self.diff_directories(args, &left, &right);
        }
        if left_dir {
            left = normalize_path(basename(&right), &left);
        } else if right_dir {
            right = normalize_path(basename(&left), &right);
        }

        let (different, stdout) = self.diff_pair(args, &left, &right, stdin, false)?;
        Ok(Segment {
            stdout,
            status: u8::from(different),
            ..Segment::default()
        })
    }

    fn diff_pair(
        &mut self,
        args: &Options<'_>,
        left: &str,
        right: &str,
        stdin: &[u8],
        header: bool,
    ) -> Result<(bool, Vec<u8>)> {
        let missing_empty = args.has("-N");
        let a = self.diff_input(left, stdin, missing_empty)?;
        let b = self.diff_input(right, stdin, missing_empty)?;
        let diff = LineDiff::new(
            &a,
            &b,
            DiffOptions {
                ignore_case: args.has("-i"),
                ignore_all_space: args.has("-w"),
                ignore_space_change: args.has("-b"),
                ignore_blank_lines: args.has("-B"),
            },
        )?;
        let different = !diff.identical();
        let unified = args.has("-u") || args.value("-U").is_some();
        let output = if !different {
            if args.has("-s") {
                format!("Files {left} and {right} are identical\n").into_bytes()
            } else {
                Vec::new()
            }
        } else if args.has("-q") {
            format!("Files {left} and {right} differ\n").into_bytes()
        } else if unified {
            let context = natural(args, "diff", "-U")?.unwrap_or(3);
            let left = label('a', left);
            let right = label('b', right);
            diff.unified(&left, &right, context)
        } else {
            diff.normal()
        };
        let mut stdout = Vec::new();
        if header && different && !args.has("-q") {
            let mode = if unified { "-u " } else { "" };
            stdout.extend(format!("diff {mode}{left} {right}\n").bytes());
        }
        stdout.extend(output);
        Ok((different, stdout))
    }

    fn diff_directories(&mut self, args: &Options<'_>, left: &str, right: &str) -> Result<Segment> {
        let recursive = args.has("-r");
        let (left_files, left_directories) = self.relative_entries(left, recursive)?;
        let (right_files, right_directories) = self.relative_entries(right, recursive)?;
        let mut stdout = Vec::new();
        let mut different = false;
        for relative in left_files.union(&right_files) {
            let a = normalize_path(relative, left);
            let b = normalize_path(relative, right);
            let in_left = left_files.contains(relative);
            let in_right = right_files.contains(relative);
            if (!in_left || !in_right) && !args.has("-N") {
                different = true;
                let path = if in_left { &a } else { &b };
                let (parent, name) = path.rsplit_once('/').unwrap_or(("/", path));
                stdout.extend(format!("Only in {parent}: {name}\n").bytes());
                continue;
            }
            let (changed, output) = self.diff_pair(args, &a, &b, b"", true)?;
            different |= changed;
            stdout.extend(output);
        }
        let mut seen = BTreeSet::new();
        for dir in left_directories.iter().chain(&right_directories) {
            if !seen.insert(dir) {
                continue;
            }
            let in_left = left_directories.contains(dir);
            let in_right = right_directories.contains(dir);
            if in_left && in_right {
                stdout.extend(
                    format!("Common subdirectories: {left}/{dir} and {right}/{dir}\n").bytes(),
                );
            } else {
                different = true;
                let root = if in_left { left } else { right };
                stdout.extend(format!("Only in {root}: {dir}\n").bytes());
            }
        }
        Ok(Segment {
            stdout,
            status: u8::from(different),
            ..Segment::default()
        })
    }

    /// Keep a relative display path while deduplicating by canonical identity.
    fn relative_entries(
        &mut self,
        root: &str,
        recursive: bool,
    ) -> Result<(BTreeSet<String>, Vec<String>)> {
        let mut files = BTreeSet::new();
        let mut directories = Vec::new();
        let max_files = self.limits.max_files.clamp(1, 2000);
        if !recursive {
            for entry in self.filesystem.list_bounded(root, 1_000, max_files)? {
                if entry.kind == crate::FileKind::Directory {
                    directories.push(entry.name);
                } else {
                    files.insert(entry.name);
                }
            }
            return Ok((files, directories));
        }
        let mut queue = VecDeque::from([(root.to_owned(), 0)]);
        let mut seen = BTreeSet::new();
        let mut cut = false;
        let mut visited = 0;
        'directories: while let Some((parent, depth)) = queue.pop_front() {
            if depth >= self.limits.max_depth.min(25) || visited >= max_files {
                cut = true;
                continue;
            }
            visited += 1;
            let Ok(entries) = self
                .filesystem
                .list_bounded(&parent, 1_000, max_files.max(100))
            else {
                continue;
            };
            for entry in entries {
                if entry.alias {
                    continue;
                }
                let prefix = format!("{}/", parent.trim_end_matches('/'));
                let path = if entry.path.starts_with(&prefix) {
                    entry.path
                } else {
                    prefix + &entry.name
                };
                if !seen.insert(entry.canonical_path.unwrap_or_else(|| path.clone())) {
                    continue;
                }
                if entry.kind == crate::FileKind::Directory {
                    queue.push_back((path, depth + 1));
                } else {
                    if files.len() == max_files {
                        cut = true;
                        break 'directories;
                    }
                    files.insert(
                        path.strip_prefix(root)
                            .unwrap_or(&path)
                            .trim_start_matches('/')
                            .to_owned(),
                    );
                }
            }
        }
        if cut {
            self.truncated = true;
            self.push_stderr(&format!(
                "[truncated: diff -r compared only part of {root} (maxFiles/maxDepth).]"
            ));
        }
        Ok((files, directories))
    }

    fn is_directory(&mut self, path: &str) -> Result<bool> {
        if path == "-" {
            return Ok(false);
        }
        match self.filesystem.check_directory(path) {
            Ok(()) => Ok(true),
            Err(error) if matches!(error.code, "not_found" | "not_readable") => Ok(false),
            Err(error) => Err(error),
        }
    }

    fn diff_input<'a>(
        &mut self,
        path: &str,
        stdin: &'a [u8],
        missing_empty: bool,
    ) -> Result<Cow<'a, [u8]>> {
        match self.input_file(path, stdin) {
            Err(error) if error.code == "not_found" && missing_empty => Ok(Cow::Borrowed(b"")),
            result => result,
        }
    }

    /// Read a complete file or borrow the current pipe input for a dash operand.
    pub(super) fn input_file<'a>(&mut self, path: &str, stdin: &'a [u8]) -> Result<Cow<'a, [u8]>> {
        if path == "-" {
            Ok(Cow::Borrowed(stdin))
        } else {
            self.read(path).map(|file| Cow::Owned(file.bytes))
        }
    }
}

fn basename(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

fn label(prefix: char, path: &str) -> String {
    if path == "-" {
        format!("{prefix}/-")
    } else {
        format!("{prefix}{path}")
    }
}

/// Interpret an option as a non-negative integer using the shared diagnostic.
pub(super) fn natural(args: &Options<'_>, command: &str, option: &str) -> Result<Option<usize>> {
    args.value(option)
        .map(|value| {
            if value.is_empty() || !value.bytes().all(|byte| byte.is_ascii_digit()) {
                return Err(ShellError::new(
                    "invalid_request",
                    format!("{command} {option} requires an integer value, got \"{value}\"."),
                    json!({ "command": command, "option": option }),
                ));
            }
            Ok(value.parse().unwrap_or(usize::MAX))
        })
        .transpose()
}

fn size(value: &str) -> Option<(u8, usize)> {
    let (sign, value) = match value.as_bytes().first() {
        Some(&sign @ (b'-' | b'+')) => (sign, &value[1..]),
        _ => (0, value),
    };
    let (scale, value) = match value.as_bytes().last() {
        Some(b'k' | b'K') => (1024, &value[..value.len() - 1]),
        Some(b'm' | b'M') => (1024 * 1024, &value[..value.len() - 1]),
        _ => (1, value),
    };
    if value.is_empty() || !value.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    let count = value.parse::<usize>().unwrap_or(usize::MAX);
    Some((sign, count.saturating_mul(scale)))
}

fn bounds(total: usize, sign: u8, count: usize, head: bool) -> Range<usize> {
    match (head, sign) {
        (true, b'-') => 0..total.saturating_sub(count),
        (true, _) => 0..total.min(count),
        (false, b'+') => total.min(count.saturating_sub(1))..total,
        (false, _) => total.saturating_sub(count)..total,
    }
}
