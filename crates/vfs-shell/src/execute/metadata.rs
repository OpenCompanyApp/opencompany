//! Metadata and disk usage report only information exposed by the current
//! mount binding. Disk usage walks bounded entries in postorder.

use super::{
    CommandContext, Result, Segment,
    browse::{attach_truncation, human_size, modified, truncation_line},
    find::entry_size,
    mutation::output,
    path_commands::substitutions,
    registry,
};
use crate::{Entry, FileKind, Options, ShellError};
use serde::Serialize;
use serde_json::{Value, json};

pub(super) fn dispatch(cx: &mut CommandContext<'_, '_>) -> Result<Segment> {
    let args = registry::args(cx.name, cx.spec, cx.argv, cx.literal, cx.glob)?;
    let mut paths = cx.run.paths(&args, 0)?;
    if paths.is_empty() {
        paths.push(cx.run.session.cwd.clone());
    }
    if cx.name == "du" {
        return du(cx, &args, &paths);
    }
    let entries: Vec<_> = paths
        .iter()
        .map(|path| cx.run.filesystem.stat(path))
        .collect::<Result<_>>()?;
    if cx.name == "file" {
        let lines = entries.iter().map(|entry| file(entry, &args)).collect();
        return Ok(output(lines, "browse"));
    }
    if let Some(format) = args
        .value("-c")
        .or_else(|| args.value("-f"))
        .or_else(|| args.value("--format"))
    {
        let lines = entries
            .iter()
            .map(|entry| {
                substitutions(format, |code| {
                    Some(match code {
                        'n' => entry.path.clone(),
                        'N' => format!("'{}'", entry.path),
                        's' => entry.size.unwrap_or(0).to_string(),
                        'F' => kind(entry).into(),
                        'y' => modified(entry)
                            .or(entry.version.as_deref())
                            .unwrap_or_default()
                            .into(),
                        'i' => entry
                            .metadata
                            .get("backend_id")
                            .and_then(Value::as_str)
                            .unwrap_or_default()
                            .into(),
                        'm' => "/".into(),
                        '%' => "%".into(),
                        _ => return None,
                    })
                })
            })
            .collect();
        return Ok(output(lines, "browse"));
    }
    let mut entries: Vec<_> = entries.iter().map(stat_json).collect();
    let value = if entries.len() == 1 {
        entries.pop().unwrap_or(Value::Null)
    } else {
        json!(entries)
    };
    let mut bytes = Vec::new();
    let format = serde_json::ser::PrettyFormatter::with_indent(b"    ");
    value
        .serialize(&mut serde_json::Serializer::with_formatter(
            &mut bytes, format,
        ))
        .map_err(|_| ShellError::invalid("Could not serialize stat metadata."))?;
    // PHP's stat JSON escapes non-ASCII text but leaves virtual slashes alone.
    let text =
        String::from_utf8(bytes).map_err(|_| ShellError::invalid("Invalid stat metadata."))?;
    let mut escaped = String::new();
    for character in text.chars() {
        if character.is_ascii() {
            escaped.push(character);
        } else {
            for unit in character.encode_utf16(&mut [0; 2]) {
                escaped.push_str(&format!("\\u{unit:04x}"));
            }
        }
    }
    Ok(output(vec![escaped], "browse"))
}

fn kind(entry: &Entry) -> &'static str {
    if entry.kind == FileKind::Directory {
        "directory"
    } else {
        "file"
    }
}

fn stat_json(entry: &Entry) -> Value {
    let mut value = serde_json::Map::new();
    value.insert("name".into(), json!(entry.name));
    value.insert("path".into(), json!(entry.path));
    value.insert("type".into(), json!(kind(entry)));
    if let Some(path) = &entry.canonical_path {
        value.insert("canonical_path".into(), json!(path));
    }
    if let Some(version) = &entry.version {
        value.insert("version".into(), json!(version));
    }
    if !entry.capabilities.is_empty() {
        value.insert("capabilities".into(), json!(entry.capabilities));
    }
    if !entry.metadata.is_empty() {
        value.insert("metadata".into(), json!(entry.metadata));
    }
    Value::Object(value)
}

fn file(entry: &Entry, args: &Options<'_>) -> String {
    let metadata_mime = entry.metadata.get("mime_type").and_then(Value::as_str);
    let format = entry.metadata.get("content_format").and_then(Value::as_str);
    let directory = entry.kind == FileKind::Directory;
    let mime = if directory {
        "inode/directory"
    } else {
        metadata_mime.unwrap_or(match format {
            Some("markdown") => "text/markdown",
            Some("json") => "application/json",
            Some("ndjson") => "application/x-ndjson",
            _ => "text/plain",
        })
    };
    let value = if args.has("-i") {
        let charset = if mime.starts_with("text/") || mime.contains("json") {
            "; charset=utf-8"
        } else {
            ""
        };
        format!("{mime}{charset}")
    } else if directory {
        "directory".into()
    } else {
        metadata_mime.or(format).unwrap_or("text").into()
    };
    if args.has("-b") {
        value
    } else {
        format!("{}: {value}", entry.path)
    }
}

struct Usage {
    visited: usize,
    truncated: bool,
    skipped: usize,
    include_files: bool,
    print_depth: usize,
    human: bool,
    lines: Vec<String>,
}

fn du(cx: &mut CommandContext<'_, '_>, args: &Options<'_>, paths: &[String]) -> Result<Segment> {
    let print_depth = args
        .value("--max-depth")
        .or_else(|| args.value("-d"))
        .map(|raw| {
            raw.parse::<usize>()
                .map_err(|_| ShellError::invalid("du depth requires a non-negative integer."))
        })
        .transpose()?
        .unwrap_or(usize::MAX);
    let mut usage = Usage {
        visited: 0,
        truncated: false,
        skipped: 0,
        include_files: args.has("-a"),
        print_depth: if args.has("-s") { 0 } else { print_depth },
        human: args.has("-h"),
        lines: Vec::new(),
    };
    let mut total = 0usize;
    for path in paths {
        if usage.visited >= cx.run.limits.max_files {
            usage.truncated = true;
            if args.has("-s") {
                usage.line(0, path);
            }
            continue;
        }
        let entry = cx.run.filesystem.stat(path)?;
        total = total.saturating_add(usage.collect(cx, &entry, 0)?);
    }
    if args.has("-c") {
        usage.line(total, "total");
    }
    let mut result = output(usage.lines, "read");
    result.result = json!({"truncated":usage.truncated,"skipped":usage.skipped});
    if usage.truncated {
        let line = truncation_line(
            usage.visited,
            "entries (sizes are partial)",
            None,
            "maxFiles/maxDepth",
        );
        attach_truncation(&mut result, cx.displaying, "du", &line);
    }
    Ok(result)
}

impl Usage {
    fn line(&mut self, bytes: usize, path: &str) {
        let bytes = if self.human {
            human_size(bytes, true)
        } else {
            bytes.to_string()
        };
        self.lines.push(format!("{bytes}\t{path}"));
    }

    /// Check the global entry cap before traversing another visible object.
    fn collect(
        &mut self,
        cx: &mut CommandContext<'_, '_>,
        entry: &Entry,
        depth: usize,
    ) -> Result<usize> {
        cx.checkpoint()?;
        if self.visited >= cx.run.limits.max_files {
            self.truncated = true;
            return Ok(0);
        }
        self.visited += 1;
        let printable = depth <= self.print_depth;
        let path = &entry.path;
        if entry.kind != FileKind::Directory {
            let bytes = entry_size(cx, entry);
            if printable && (self.include_files || depth == 0) {
                self.line(bytes, path);
            }
            return Ok(bytes);
        }
        let mut total = 0usize;
        if depth >= cx.run.limits.max_depth.min(100) {
            self.truncated = true;
        } else {
            match cx.run.filesystem.list_bounded(path, 1000, 2000) {
                Ok(children) => {
                    for mut child in children.into_iter().filter(|entry| !entry.alias) {
                        if let Some(path) = child.canonical_path.take() {
                            child.path = path;
                        }
                        total = total.saturating_add(self.collect(cx, &child, depth + 1)?);
                        if self.truncated && self.visited >= cx.run.limits.max_files {
                            break;
                        }
                    }
                }
                Err(_) => self.skipped += 1,
            }
        }
        if printable {
            self.line(total, path);
        }
        Ok(total)
    }
}
