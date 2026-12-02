//! Permission-filtered directory display. Listing state is mount-owned;
//! recursive results are bounded and never descend through alias entries.

use super::{CommandContext, Result, Segment, glob::Pattern, mutation::output, registry};
use crate::{Entry, FileKind, Options, ShellError};
use chrono::DateTime;
use serde_json::json;

pub(super) fn dispatch(cx: &mut CommandContext<'_, '_>) -> Result<Segment> {
    let args = registry::args(cx.name, cx.spec, cx.argv, cx.literal, cx.glob)?;
    let mut paths = cx.run.paths(&args, 0)?;
    if paths.is_empty() {
        paths.push(cx.run.session.cwd.clone());
    }
    if cx.name == "tree" {
        tree(cx, &args, &paths[0])
    } else {
        ls(cx, &args, paths)
    }
}

/// List a single directory by mount page, or render multiple operands and
/// recursive listings using one shared entry budget.
fn ls(cx: &mut CommandContext<'_, '_>, args: &Options<'_>, paths: Vec<String>) -> Result<Segment> {
    let recursive = args.has("-R");
    let headers = recursive || paths.len() > 1;
    let directory_operand = args.has("-d");
    let pageable = !headers && !directory_operand;
    let limit = cx.run.limits.max_entries;
    let mut returned = 0;
    let mut truncated = false;
    let mut continuation_line = None;
    let mut files = Vec::new();
    let mut blocks = Vec::new();
    let mut work: Vec<_> = paths.into_iter().rev().map(|path| (path, 0)).collect();
    while let Some((path, depth)) = work.pop() {
        cx.checkpoint()?;
        if returned >= limit || depth > cx.run.limits.max_depth.min(100) {
            truncated = true;
            if depth == 0 || returned >= limit {
                break;
            }
            continue;
        }
        if directory_operand {
            files.push(cx.run.filesystem.stat(&path)?);
            returned += 1;
            continue;
        }
        let remaining = limit - returned;
        let entries = if pageable {
            let cursor = cx.run.pending_cursor.take();
            let limits = cx.run.page_limits();
            cx.run
                .filesystem
                .list_page(&path, limits, cursor)
                .map(|page| {
                    if let Some(token) = page.next_cursor {
                        truncated = true;
                        continuation_line = Some(truncation_line(
                            page.seen_before.saturating_add(page.entries.len()),
                            "entries",
                            Some(&token),
                            "maxEntries",
                        ));
                        cx.run.next_cursor.get_or_insert(token);
                    }
                    page.entries
                })
        } else {
            bounded(cx, &path, remaining)
        };
        let mut entries = match entries {
            Ok(entries) => entries,
            Err(error) if depth == 0 && error.code == "not_readable" => {
                files.push(cx.run.filesystem.stat(&path)?);
                returned += 1;
                continue;
            }
            Err(error) if depth == 0 => return Err(error),
            Err(_) => continue,
        };
        if entries.len() > remaining {
            truncated = true;
            entries.truncate(remaining);
        }
        returned += entries.len();
        if !(args.has("-a") || args.has("-A")) {
            entries.retain(|entry| !entry.name.starts_with('.'));
        }
        entries.sort_by(|a, b| {
            let order = if args.has("-S") {
                b.size.unwrap_or(0).cmp(&a.size.unwrap_or(0))
            } else if args.has("-t") {
                timestamp(b).cmp(&timestamp(a))
            } else {
                std::cmp::Ordering::Equal
            };
            order.then_with(|| {
                a.name
                    .to_ascii_lowercase()
                    .cmp(&b.name.to_ascii_lowercase())
            })
        });
        if args.has("-r") {
            entries.reverse();
        }
        if recursive {
            work.extend(
                entries
                    .iter()
                    .rev()
                    .filter(|entry| entry.kind == FileKind::Directory && !entry.alias)
                    .map(|entry| (entry.path.clone(), depth + 1)),
            );
        }
        if args.has("-a") && depth == 0 {
            entries.insert(0, synthetic_dir(".."));
            entries.insert(0, synthetic_dir("."));
        }
        blocks.push((path, entries));
    }
    let long = args.has("-l") || cx.invocation == "ll";
    let mut lines = format_entries(files, long, args.has("-h"), true);
    for (path, entries) in blocks {
        if headers {
            if !lines.is_empty() {
                lines.push(String::new());
            }
            lines.push(format!("{path}:"));
        }
        lines.extend(format_entries(entries, long, args.has("-h"), false));
    }
    let mut result = output(lines, "browse");
    result.result = json!({"returned":returned,"limit":limit,"truncated":truncated});
    if truncated {
        let line = continuation_line
            .unwrap_or_else(|| truncation_line(returned, "entries", None, "maxEntries"));
        attach_truncation(&mut result, cx.displaying, "ls", &line);
    }
    Ok(result)
}

fn synthetic_dir(name: &str) -> Entry {
    Entry {
        name: name.into(),
        path: name.into(),
        kind: FileKind::Directory,
        size: None,
        canonical_path: None,
        version: None,
        capabilities: Vec::new(),
        metadata: Default::default(),
        alias: false,
    }
}

/// Read one extra child to distinguish an exact fit from a cut listing.
fn bounded(cx: &mut CommandContext<'_, '_>, path: &str, remaining: usize) -> Result<Vec<Entry>> {
    let request = remaining.saturating_add(1).min(1000);
    cx.run
        .filesystem
        .list_bounded(path, request, request.saturating_mul(2))
}

pub(super) fn modified(entry: &Entry) -> Option<&str> {
    entry
        .metadata
        .get("updated_at")
        .and_then(serde_json::Value::as_str)
}

pub(super) fn timestamp(entry: &Entry) -> i64 {
    modified(entry)
        .and_then(|date| DateTime::parse_from_rfc3339(date).ok())
        .map_or(0, |date| date.timestamp())
}

pub(super) fn date_column(entry: &Entry) -> String {
    DateTime::from_timestamp(timestamp(entry), 0)
        .filter(|date| date.timestamp() != 0)
        .map_or_else(
            || "-".into(),
            |date| date.format("%Y-%m-%d %H:%M").to_string(),
        )
}

pub(super) fn human_size(bytes: usize, binary_unit: bool) -> String {
    let mut value = bytes as f64;
    for unit in ["", "K", "M", "G", "T"] {
        if value < 1024. || unit == "T" {
            if unit.is_empty() {
                return format!("{bytes}{}", if binary_unit { "B" } else { "" });
            }
            if binary_unit || value < 10. {
                return format!("{}{unit}", (value * 10.).round() / 10.);
            }
            return format!("{}{unit}", value.round());
        }
        value /= 1024.;
    }
    bytes.to_string()
}

/// Long rows use only metadata already returned by the authorized listing.
fn format_entries(entries: Vec<Entry>, long: bool, human: bool, path_names: bool) -> Vec<String> {
    let name = |entry: &Entry| {
        let name = if path_names { &entry.path } else { &entry.name };
        format!(
            "{name}{}",
            if entry.kind == FileKind::Directory && !name.ends_with('/') {
                "/"
            } else {
                ""
            }
        )
    };
    if !long {
        return entries.iter().map(name).collect();
    }
    let rows: Vec<_> = entries
        .iter()
        .map(|entry| {
            let size = entry.size.map_or_else(
                || "-".into(),
                |size| {
                    if human {
                        human_size(size, false)
                    } else {
                        size.to_string()
                    }
                },
            );
            (entry, size, date_column(entry))
        })
        .collect();
    let width = rows
        .iter()
        .map(|(_, size, _)| size.len())
        .max()
        .unwrap_or(1);
    let time_width = rows
        .iter()
        .map(|(_, _, date)| date.len())
        .max()
        .unwrap_or(1);
    rows.into_iter()
        .map(|(entry, size, date)| {
            let directory = entry.kind == FileKind::Directory;
            let read = entry.capabilities.is_empty()
                || entry
                    .capabilities
                    .iter()
                    .any(|cap| matches!(cap.as_str(), "read" | "browse" | "search"));
            let write = entry.capabilities.iter().any(|cap| {
                matches!(
                    cap.as_str(),
                    "write" | "patch" | "delete" | "create" | "append"
                )
            });
            let mode = [
                if directory { 'd' } else { '-' },
                if read { 'r' } else { '-' },
                if write { 'w' } else { '-' },
                if read && directory { 'x' } else { '-' },
            ];
            let mode: String = mode.into_iter().collect();
            let name = name(entry);
            let mut line = format!("{mode}------ {size:>width$} {date:time_width$} {name}");
            if let Some(desc) = entry
                .metadata
                .get("description")
                .and_then(serde_json::Value::as_str)
                .filter(|s| !s.is_empty())
            {
                line.push_str("  # ");
                line.push_str(desc);
            }
            line
        })
        .collect()
}

/// Preserve command bytes in a pipe, but surface the same limit and cursor
/// on stderr when the command's output is consumed by another stage.
pub(super) fn attach_truncation(result: &mut Segment, display: bool, command: &str, line: &str) {
    result.truncated = true;
    if display {
        if !result.stdout.is_empty() && !result.stdout.ends_with(b"\n") {
            result.stdout.push(b'\n');
        }
        result.stdout.extend_from_slice(line.as_bytes());
        result.stdout.push(b'\n');
    } else {
        result
            .stderr
            .push_str(&format!("[truncated: {command} {line}]\n"));
    }
}

pub(super) fn truncation_line(
    shown: usize,
    noun: &str,
    token: Option<&str>,
    budget: &str,
) -> String {
    let more = shown.saturating_add(1);
    if let Some(token) = token {
        format!(
            "[truncated: showed {shown} of ≥{more} {noun} — pass cursor \"{token}\" or raise {budget} / narrow the path]"
        )
    } else {
        format!("[truncated: showed {shown} of ≥{more} {noun} — raise {budget} or narrow the path]")
    }
}

struct Tree {
    lines: Vec<String>,
    returned: usize,
    truncated: bool,
    skipped: usize,
    probes: usize,
    depth_limit: usize,
    entry_limit: usize,
    include: Option<Pattern>,
    exclude: Option<Pattern>,
    directories: bool,
    hidden: bool,
}

fn tree(cx: &mut CommandContext<'_, '_>, args: &Options<'_>, path: &str) -> Result<Segment> {
    let depth_limit = args
        .value("-L")
        .or_else(|| args.value("--level"))
        .map(|raw| {
            raw.parse::<i64>()
                .map(|n| n.clamp(0, 100) as usize)
                .map_err(|_| ShellError::invalid("tree level requires an integer."))
        })
        .transpose()?
        .unwrap_or(cx.run.limits.max_depth.min(100));
    let mut tree = Tree {
        lines: vec![path.to_owned()],
        returned: 0,
        truncated: false,
        skipped: 0,
        probes: 0,
        depth_limit,
        entry_limit: cx.run.limits.max_entries,
        include: args.value("-P").map(Pattern::parse),
        exclude: args.value("-I").map(Pattern::parse),
        directories: args.has("-d"),
        hidden: args.has("-a"),
    };
    tree.append(cx, path, 0, "")?;
    let mut result = output(tree.lines, "browse");
    result.result = json!({"returned":tree.returned,"limit":tree.entry_limit,
        "max_depth":depth_limit,"truncated":tree.truncated,"skipped":tree.skipped});
    if tree.truncated {
        let line = truncation_line(tree.returned, "entries", None, "maxEntries/maxDepth");
        attach_truncation(&mut result, cx.displaying, "tree", &line);
    }
    Ok(result)
}

impl Tree {
    /// Traverse in mount order and probe at most 25 depth-limited entries.
    fn append(
        &mut self,
        cx: &mut CommandContext<'_, '_>,
        path: &str,
        depth: usize,
        prefix: &str,
    ) -> Result<()> {
        cx.checkpoint()?;
        let remaining = self.entry_limit.saturating_sub(self.returned);
        if remaining == 0 {
            self.truncated = true;
            return Ok(());
        }
        if depth >= self.depth_limit {
            self.probes += 1;
            if self.probes > 25 {
                self.truncated = true;
            } else if !self.truncated {
                match cx.run.filesystem.list_bounded(path, 1, 2000) {
                    Ok(entries) => self.truncated = !entries.is_empty(),
                    Err(_) => self.skipped += 1,
                }
            }
            return Ok(());
        }
        let mut entries = match bounded(cx, path, remaining) {
            Ok(entries) => entries,
            Err(_) => {
                self.skipped += 1;
                return Ok(());
            }
        };
        if entries.len() > remaining {
            self.truncated = true;
            entries.truncate(remaining);
        }
        entries.retain(|entry| {
            let directory = entry.kind == FileKind::Directory;
            (self.hidden || !entry.name.starts_with('.'))
                && (!self.directories || directory)
                && self
                    .exclude
                    .as_ref()
                    .is_none_or(|p| !p.matches(&entry.name))
                && (directory || self.include.as_ref().is_none_or(|p| p.matches(&entry.name)))
        });
        let count = entries.len();
        for (index, entry) in entries.into_iter().enumerate() {
            if self.returned >= self.entry_limit {
                self.truncated = true;
                break;
            }
            let last = index + 1 == count;
            let directory = entry.kind == FileKind::Directory;
            let branch = if last { "`-- " } else { "|-- " };
            self.lines.push(format!(
                "{prefix}{branch}{}{}",
                entry.name,
                if directory { "/" } else { "" }
            ));
            self.returned += 1;
            if directory && !entry.alias {
                let path = entry.canonical_path.as_deref().unwrap_or(&entry.path);
                let prefix = format!("{prefix}{}", if last { "    " } else { "|   " });
                self.append(cx, path, depth + 1, &prefix)?;
            }
        }
        Ok(())
    }
}
