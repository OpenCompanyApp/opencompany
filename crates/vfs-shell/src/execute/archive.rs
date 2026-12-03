//! Archive I/O for the paging and decompression budgets. Codecs work on
//! bytes in memory. All source reads and destination writes use the VFS.

use super::{
    CommandContext, Result, Segment,
    glob::Pattern,
    mutation::{leaf, output},
    registry,
};
use crate::{FileKind, Options, ShellError, normalize_path};
use flate2::{Compression, GzBuilder};
use serde_json::json;
use std::collections::{BTreeSet, VecDeque};
use std::io::{Cursor, Read, Write};
use zip::{CompressionMethod, ZipArchive, ZipWriter, write::SimpleFileOptions};

const FACTOR: usize = 10;
const MAX_ARCHIVE_BYTES: usize = 20 * 1024 * 1024;
const MAX_ARCHIVE_MEMBERS: usize = 2_000;
type Members = Vec<(String, Vec<u8>)>;

pub(super) fn dispatch(cx: &mut CommandContext<'_, '_>) -> Result<Segment> {
    let args = registry::args(cx.name, cx.spec, cx.argv, cx.literal, cx.glob)?;
    match cx.name {
        "gzip" | "gunzip" | "zcat" => gzip(cx, &args),
        "zip" => zip(cx, &args),
        "unzip" => unzip(cx, &args),
        _ => tar(cx, &args),
    }
}

/// Keep the gzip header and DEFLATE backend compatible with PHP's gzencode.
fn encode_gzip(bytes: &[u8], level: u32) -> Result<Vec<u8>> {
    let invalid = || ShellError::invalid("gzip could not compress the input.");
    let mut encoder = GzBuilder::new()
        .operating_system(3)
        .write(Vec::new(), Compression::new(level));
    encoder.write_all(bytes).map_err(|_| invalid())?;
    encoder.finish().map_err(|_| invalid())
}

/// Bound expanded bytes independently of the size of the compressed input.
pub(super) fn cap(cx: &CommandContext<'_, '_>) -> usize {
    cx.run
        .limits
        .read_bytes
        .max(1)
        .saturating_mul(FACTOR)
        .min(cx.run.limits.content_bytes)
        .min(MAX_ARCHIVE_BYTES)
}

// Absolute decompression limits remain in force even when the ratio permits
// more output. The ratio applies to gzip streams and individual ZIP members.
const MAX_COMPRESSION_RATIO: usize = 200;

fn ratio_error(label: &str) -> ShellError {
    ShellError::new(
        "invalid_request",
        format!("{label} exceeds the VFS compression ratio limit ({MAX_COMPRESSION_RATIO}:1)."),
        json!({"max_compression_ratio":MAX_COMPRESSION_RATIO}),
    )
}

/// Read one extra byte to distinguish an exact fit from a clipped stream.
fn read_limited(mut source: impl Read, cap: usize) -> std::io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    source
        .by_ref()
        .take(cap.saturating_add(1) as u64)
        .read_to_end(&mut bytes)?;
    Ok(bytes)
}

/// Decode one gzip stream while enforcing both byte and expansion limits.
pub(super) fn decode_gzip(bytes: &[u8], limit: usize, label: &str) -> Result<Vec<u8>> {
    if !bytes.starts_with(&[0x1f, 0x8b]) {
        return Err(ShellError::new(
            "invalid_request",
            format!("{label} is not valid gzip data."),
            json!({"max_decompressed_bytes":limit,"hint":"Check the input with xxd -l 16."}),
        ));
    }
    let too_large = || {
        ShellError::new(
            "invalid_request",
            format!(
                "{label} expands beyond the VFS decompression limit ({limit} bytes = {FACTOR} x maxBytes)."
            ),
            json!({"max_decompressed_bytes":limit,"hint":"Raise maxBytes, or decompress a smaller archive."}),
        )
    };
    let mut decoder = flate2::bufread::GzDecoder::new(bytes);
    let ratio_limit = bytes.len().saturating_mul(MAX_COMPRESSION_RATIO);
    let decoded = read_limited(&mut decoder, limit.min(ratio_limit)).map_err(|_| too_large())?;
    if decoded.len() > limit {
        if decoded.len() == limit.saturating_add(1)
            && bytes
                .last_chunk::<4>()
                .is_some_and(|size| u32::from_le_bytes(*size) as usize == decoded.len())
        {
            return Err(ShellError::new(
                "invalid_request",
                format!("{label} expands beyond the VFS decompression limit ({limit} bytes)."),
                json!({"max_decompressed_bytes":limit}),
            ));
        }
        return Err(too_large());
    }
    // Use consumed bytes so junk after the gzip stream cannot inflate the allowance.
    let consumed = bytes.len().saturating_sub(decoder.get_ref().len());
    if decoded.len() > consumed.saturating_mul(MAX_COMPRESSION_RATIO) {
        return Err(ratio_error(label));
    }
    Ok(decoded)
}

/// Compression joins operands as text. Decompression concatenates raw streams.
fn gzip(cx: &mut CommandContext<'_, '_>, args: &Options<'_>) -> Result<Segment> {
    let decode = cx.name != "gzip" || args.has("-d");
    let mut paths = cx.run.paths(args, 0)?;
    if paths.is_empty() {
        paths.push("-".into());
    }
    let mut bytes = Vec::new();
    for path in paths {
        cx.checkpoint()?;
        let source = if path == "-" {
            std::borrow::Cow::Borrowed(cx.stdin)
        } else {
            std::borrow::Cow::Owned(cx.run.read(&path)?.bytes)
        };
        let decoded;
        let chunk = if decode {
            decoded = decode_gzip(&source, cap(cx), if path == "-" { "stdin" } else { &path })?;
            &decoded
        } else {
            if !bytes.is_empty() && !bytes.ends_with(b"\n") {
                bytes.push(b'\n');
            }
            source.as_ref()
        };
        let expanded = bytes.len().saturating_add(chunk.len());
        cx.run.check_pipe(expanded)?;
        if decode {
            check_archive_size(expanded)?;
        }
        bytes.extend_from_slice(chunk);
    }
    if decode {
        if cx.name != "zcat" && args.has("-t") {
            bytes.clear();
        }
    } else {
        let level = (1..=9)
            .rev()
            .find(|level| args.has(&format!("-{level}")))
            .unwrap_or(6);
        bytes = encode_gzip(&bytes, level)?;
    }
    Ok(binary_output(bytes))
}

fn binary_output(stdout: Vec<u8>) -> Segment {
    Segment {
        stdout,
        class: Some("read-transform"),
        ..Segment::default()
    }
}

/// Build a ZIP in memory and write it once through the workspace mount.
fn zip(cx: &mut CommandContext<'_, '_>, args: &Options<'_>) -> Result<Segment> {
    let (destination, sources) = args.operands.split_first().ok_or_else(|| {
        ShellError::invalid("zip requires an archive path and inputs: zip -r out.zip DIR")
    })?;
    if sources.is_empty() {
        return Err(ShellError::invalid("zip requires at least one input path."));
    }
    let cwd = cx.run.session.cwd.clone();
    if !args.has("-r") {
        for source in sources {
            if cx
                .run
                .stat_optional(&normalize_path(source, &cwd))?
                .is_some_and(|entry| entry.kind == FileKind::Directory)
            {
                return Err(ShellError::invalid(format!(
                    "zip: {source} is a folder; use zip -r to add folders."
                )));
            }
        }
    }
    let destination = normalize_path(destination, &cwd);
    cx.run.authorize(&destination)?;
    let members = collect(cx, sources, &cwd, false, &[])?;
    let invalid = || ShellError::invalid("zip could not create the archive.");
    let mut writer = ZipWriter::new(Cursor::new(Vec::new()));
    let options = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
    for (name, bytes) in &members {
        cx.checkpoint()?;
        let name = if args.has("-j") { leaf(name) } else { name };
        writer.start_file(name, options).map_err(|_| invalid())?;
        writer.write_all(bytes).map_err(|_| invalid())?;
    }
    let bytes = writer.finish().map_err(|_| invalid())?.into_inner();
    cx.run.check_pipe(bytes.len())?;
    check_archive_size(bytes.len())?;
    cx.run.filesystem.overwrite(&destination, &bytes, None)?;
    Ok(Segment {
        class: Some("write"),
        result: json!({"members":members.iter().map(|(name,_)| name).collect::<Vec<_>>()}),
        ..Segment::default()
    })
}

/// Validate filenames, sizes and checksums before listing or extracting.
fn unzip(cx: &mut CommandContext<'_, '_>, args: &Options<'_>) -> Result<Segment> {
    let bytes = archive_input(cx, args.operands.first().copied())?;
    let invalid = || ShellError::invalid("unzip input is not a valid zip archive.");
    let mut reader = ZipArchive::new(Cursor::new(bytes)).map_err(|_| invalid())?;
    if !reader.is_empty() {
        check_members(cx, reader.len() - 1, "zip")?;
    }
    if reader.has_duplicate_names() {
        return Err(invalid());
    }
    let limit = cap(cx);
    let too_large = || {
        ShellError::new(
            "invalid_request",
            format!(
                "zip archive expands beyond the VFS decompression limit ({limit} bytes = {FACTOR} x maxBytes)."
            ),
            json!({"max_decompressed_bytes":limit,"hint":"Raise maxBytes or extract a smaller archive."}),
        )
    };
    let mut members = Vec::new();
    let mut size = 0usize;
    for index in 0..reader.len() {
        cx.checkpoint()?;
        let item = reader.by_index(index).map_err(|_| invalid())?;
        let name = safe_path(&item.name().map_err(|_| invalid())?)?;
        if item.is_dir() || item.is_symlink() {
            continue;
        }
        let remaining = limit.saturating_sub(size);
        let declared = item.size();
        if declared > remaining as u64 {
            return Err(too_large());
        }
        let ratio = item
            .compressed_size()
            .saturating_mul(MAX_COMPRESSION_RATIO as u64);
        if declared > ratio {
            return Err(ratio_error(&name));
        }
        // Validate the full decoded length and checksum before any member is written.
        let bytes = read_limited(item, remaining.min(ratio as usize)).map_err(|_| invalid())?;
        if bytes.len() > remaining {
            return Err(too_large());
        }
        if bytes.len() as u64 > ratio {
            return Err(ratio_error(&name));
        }
        if bytes.len() as u64 != declared {
            return Err(invalid());
        }
        size += bytes.len();
        members.push((name, bytes));
    }
    if args.has("-t") {
        return Ok(output(
            members
                .into_iter()
                .map(|(name, _)| format!("    testing: {name}   OK"))
                .collect(),
            "read-transform",
        ));
    }
    if args.has("-l") {
        return Ok(output(
            members
                .into_iter()
                .map(|(name, bytes)| format!("{:>9}  {name}", bytes.len()))
                .collect(),
            "read-transform",
        ));
    }
    if args.has("-p") {
        return Ok(binary_output(
            members.into_iter().flat_map(|(_, bytes)| bytes).collect(),
        ));
    }
    extract(cx, members, args.value("-d"), 0, Some(args))
}

/// Create, list or extract ordinary tar members through workspace storage.
fn tar(cx: &mut CommandContext<'_, '_>, args: &Options<'_>) -> Result<Segment> {
    if ["-c", "-x", "-t"]
        .into_iter()
        .filter(|mode| args.has(mode))
        .count()
        != 1
    {
        return Err(ShellError::invalid(
            "tar requires exactly one of -c, -x, or -t.",
        ));
    }
    let archive_path = args.value("-f");
    if args.has("-c") {
        let base = args.value("-C");
        let cwd = &cx.run.session.cwd;
        let directory = base.map_or_else(|| cwd.clone(), |base| normalize_path(base, cwd));
        let exclude = args.values.get("--exclude").map_or(&[][..], Vec::as_slice);
        let members = collect(cx, &args.operands, &directory, base.is_some(), exclude)?;
        let mut archive = tar::Builder::new(Vec::new());
        for (name, data) in &members {
            cx.checkpoint()?;
            if name.len() > 100 {
                return Err(ShellError::invalid(format!(
                    "tar member name is longer than 100 bytes: {name}"
                )));
            }
            let mut header = tar::Header::new_ustar();
            header.set_mode(0o644);
            header.set_size(data.len() as u64);
            archive
                .append_data(&mut header, name, data.as_slice())
                .map_err(|_| ShellError::invalid("tar could not create the archive."))?;
        }
        let bytes = archive
            .into_inner()
            .map_err(|_| ShellError::invalid("tar could not create the archive."))?;
        check_archive_size(bytes.len())?;
        let bytes = if args.has("-z") {
            encode_gzip(&bytes, 6)?
        } else {
            bytes
        };
        let listing = if args.has("-v") {
            members.into_iter().map(|(name, _)| name).collect()
        } else {
            Vec::new()
        };
        if let Some(path) = archive_path.filter(|path| *path != "-") {
            let path = normalize_path(path, &cx.run.session.cwd);
            cx.run.authorize(&path)?;
            cx.run.filesystem.overwrite(&path, &bytes, None)?;
            return Ok(output(listing, "write"));
        }
        let mut result = binary_output(bytes);
        if !listing.is_empty() {
            result.stderr = listing.join("\n") + "\n";
        }
        return Ok(result);
    }
    let path = archive_path.or_else(|| args.operands.first().copied());
    let bytes = archive_input(cx, path)?;
    let bytes = if args.has("-z") {
        decode_gzip(&bytes, cap(cx), "tar archive")?
    } else {
        bytes
    };
    if bytes.len() < 512 && bytes.iter().any(|byte| *byte != 0) {
        return Err(ShellError::new(
            "invalid_request",
            "Input is not a tar archive (shorter than one 512-byte header).",
            json!({"hint":"The archive is incomplete; fetch or create it again."}),
        ));
    }
    check_archive_size(bytes.len())?;
    let archive_size = bytes.len() as u64;
    let mut reader = tar::Archive::new(Cursor::new(&bytes));
    let invalid = || ShellError::invalid("Input is not a valid tar archive.");
    let mut members = Vec::new();
    let mut size = 0usize;
    let mut end_of_members = 0;
    for (index, item) in reader
        .entries()
        .map_err(|_| invalid())?
        .raw(true)
        .enumerate()
    {
        cx.checkpoint()?;
        let item = item.map_err(|_| invalid())?;
        check_members(cx, index, "tar")?;
        let path = item.path().map_err(|_| invalid())?;
        let path = path.to_str().ok_or_else(invalid)?;
        let remaining_input = archive_size.saturating_sub(item.raw_file_position());
        let declared = item.size();
        if declared > remaining_input {
            return Err(ShellError::hint(
                format!(
                    "tar archive is truncated: member {path} declares {declared} bytes but only {remaining_input} remain."
                ),
                "The archive is incomplete; fetch or create it again.",
            ));
        }
        // The aligned end must precede an end-of-archive block before
        // extraction can distinguish this stream from an aligned prefix.
        end_of_members = item.raw_file_position() + declared.div_ceil(512) * 512;
        // Never install host links, special files, ownership or modes.
        if !item.header().entry_type().is_file() {
            continue;
        }
        let name = safe_path(path)?;
        let remaining = cx.run.limits.content_bytes.saturating_sub(size);
        let bytes = read_limited(item, remaining).map_err(|_| invalid())?;
        if bytes.len() as u64 != declared && bytes.len() <= remaining {
            return Err(invalid());
        }
        size = size.saturating_add(bytes.len());
        cx.run.check_pipe(size)?;
        members.push((name, bytes));
    }
    if args.has("-x")
        && !bytes
            .get(end_of_members as usize..)
            .and_then(<[u8]>::first_chunk::<512>)
            .is_some_and(|header| header.iter().all(|&byte| byte == 0))
    {
        return Err(ShellError::hint(
            "tar archive is truncated: missing end-of-archive block.",
            "The archive is incomplete; fetch or create it again.",
        ));
    }
    if args.has("-t") {
        let lines = members
            .into_iter()
            .map(|(name, data)| {
                if args.has("-v") {
                    format!("{:>10} {name}", data.len())
                } else {
                    name
                }
            })
            .collect();
        return Ok(output(lines, "read-transform"));
    }
    let strip = args
        .value("--strip-components")
        .map(|raw| {
            raw.parse::<usize>().map_err(|_| {
                ShellError::invalid("tar --strip-components requires a non-negative integer.")
            })
        })
        .transpose()?
        .unwrap_or(0);
    extract(cx, members, args.value("-C"), strip, None)
}

/// Resolve archive operands literally, using the requested base and one
/// aggregate member and byte budget. Refuse an incomplete walk before write.
fn collect(
    cx: &mut CommandContext<'_, '_>,
    sources: &[&str],
    base: &str,
    relative: bool,
    exclude: &[&str],
) -> Result<Members> {
    if sources.is_empty() {
        return Err(ShellError::invalid(
            "archive creation requires at least one input path.",
        ));
    }
    let excludes: Vec<_> = exclude
        .iter()
        .map(|pattern| Pattern::parse(pattern))
        .collect();
    let mut members: Members = Vec::new();
    let max_files = cx.run.limits.max_files.clamp(1, MAX_ARCHIVE_MEMBERS);
    let mut bytes = 0usize;
    for operand in sources {
        let root = normalize_path(operand, base);
        let root_name = if relative {
            operand.trim_start_matches('/')
        } else {
            leaf(&root)
        };
        let truncated = |max_files, max_depth| {
            ShellError::new(
                "invalid_request",
                format!(
                    "archive input {root} has more files or levels than the VFS budget allows (maxFiles {max_files}, maxDepth {max_depth}); nothing was written."
                ),
                json!({"hint":"Archive sub-folders separately or raise maxFiles/maxDepth."}),
            )
        };
        let limit = cx.run.limits;
        let mut work = VecDeque::from([(cx.run.filesystem.stat(&root)?, 0)]);
        let mut seen = BTreeSet::new();
        let mut files = 0usize;
        while let Some((entry, depth)) = work.pop_front() {
            cx.checkpoint()?;
            let identity = entry.canonical_path.as_ref().unwrap_or(&entry.path);
            if !seen.insert(identity.clone()) {
                continue;
            }
            if entry.kind == FileKind::Directory {
                if depth >= limit.max_depth.min(100) {
                    return Err(truncated(max_files, limit.max_depth));
                }
                let children = cx.run.filesystem.list_bounded(&entry.path, 1001, 2002)?;
                if children.len() > 1000 {
                    return Err(truncated(max_files, limit.max_depth));
                }
                // Process shallower members first, preserving the mount's
                // order among siblings and dropping alias entries.
                work.extend(
                    children
                        .into_iter()
                        .filter(|child| !child.alias)
                        .map(|child| (child, depth + 1)),
                );
                continue;
            }
            files += 1;
            if files > max_files {
                return Err(truncated(max_files, limit.max_depth));
            }
            let suffix = entry
                .path
                .strip_prefix(&root)
                .ok_or_else(|| ShellError::invalid("Invalid archive source path."))?;
            let name = if suffix.is_empty() {
                safe_path(root_name)?
            } else {
                safe_path(&format!(
                    "{}/{}",
                    root_name.trim_end_matches('/'),
                    suffix.trim_start_matches('/')
                ))?
            };
            if excludes
                .iter()
                .any(|pattern| pattern.matches(&name) || pattern.matches(leaf(&name)))
            {
                continue;
            }
            if members.len() >= max_files {
                return Err(ShellError::new(
                    "invalid_request",
                    format!(
                        "archive would contain more than maxFiles ({max_files}) members; nothing was written."
                    ),
                    json!({"hint":"Raise maxFiles or archive fewer paths."}),
                ));
            }
            let content = cx.run.read(&entry.path)?.bytes;
            bytes = bytes.saturating_add(content.len());
            if bytes > limit.content_bytes {
                return Err(ShellError::new(
                    "invalid_request",
                    format!(
                        "archive would exceed the VFS content limit ({} bytes); nothing was written.",
                        limit.content_bytes
                    ),
                    json!({"bytes":bytes,"max_content_bytes":limit.content_bytes}),
                ));
            }
            if let Some((_, previous)) = members.iter_mut().find(|(previous, _)| *previous == name)
            {
                *previous = content;
            } else {
                members.push((name, content));
            }
        }
    }
    if members.is_empty() {
        return Err(ShellError::invalid(
            "archive creation found no readable files.",
        ));
    }
    Ok(members)
}

/// Read binary archive operands through full-content I/O. Display paging is
/// never a source of bytes for listing or extraction.
fn archive_input(cx: &mut CommandContext<'_, '_>, path: Option<&str>) -> Result<Vec<u8>> {
    let bytes = if let Some(path) = path.filter(|path| *path != "-") {
        let path = normalize_path(path, &cx.run.session.cwd);
        cx.run.read(&path)?.bytes
    } else {
        if !cx.has_stdin {
            return Err(ShellError::invalid(
                "archive command requires an archive path (-f FILE) or stdin.",
            ));
        }
        check_archive_size(cx.stdin.len())?;
        cx.stdin.to_vec()
    };
    check_archive_size(bytes.len())?;
    Ok(bytes)
}

fn check_archive_size(len: usize) -> Result<()> {
    if len > MAX_ARCHIVE_BYTES {
        return Err(ShellError::invalid(format!(
            "Archive data exceeds the VFS archive limit ({MAX_ARCHIVE_BYTES} bytes)."
        )));
    }
    Ok(())
}

/// Check the total member count, including entries that will be skipped.
fn check_members(cx: &CommandContext<'_, '_>, count: usize, archive: &str) -> Result<()> {
    let limit = cx.run.limits.max_files.clamp(1, MAX_ARCHIVE_MEMBERS);
    if count >= limit {
        return Err(ShellError::new(
            "invalid_request",
            format!("{archive} archive has more than maxFiles ({limit}) members."),
            json!({"hint":"Raise maxFiles to list or extract it."}),
        ));
    }
    Ok(())
}

/// Reject absolute and parent-relative members before resolving any VFS path.
fn safe_path(name: &str) -> Result<String> {
    let name = name.replace('\\', "/");
    if name.starts_with('/') || name.contains('\0') || name.split('/').any(|part| part == "..") {
        return Err(ShellError::invalid(
            "archive entry path is empty or unsafe.",
        ));
    }
    let safe = name
        .split('/')
        .filter(|part| !matches!(*part, "" | "."))
        .collect::<Vec<_>>()
        .join("/");
    let drive_prefix = safe
        .as_bytes()
        .get(..2)
        .is_some_and(|prefix| prefix[0].is_ascii_alphabetic() && prefix[1] == b':');
    if safe.is_empty() || drive_prefix || safe.ends_with([' ', '\t', '\n', '\r', '\x0b']) {
        return Err(ShellError::invalid(
            "archive entry path is empty or unsafe.",
        ));
    }
    Ok(safe)
}

/// Only virtual paths inside /files may receive regular archive entries.
fn extract(
    cx: &mut CommandContext<'_, '_>,
    members: Members,
    destination: Option<&str>,
    strip: usize,
    zip: Option<&Options<'_>>,
) -> Result<Segment> {
    let base = normalize_path(destination.unwrap_or("."), &cx.run.session.cwd);
    cx.run.authorize(&base)?;
    if base != "/files" && !base.starts_with("/files/") {
        return Err(ShellError::new(
            "not_writable",
            format!("Path is not writable through VFS: {base}"),
            json!({"path":base}),
        ));
    }
    let base_prefix = format!("{}/", base.trim_end_matches('/'));
    let mut written = Vec::new();
    for (name, content) in members {
        cx.checkpoint()?;
        let name = name.split('/').skip(strip).collect::<Vec<_>>().join("/");
        if name.is_empty() {
            continue;
        }
        let path = normalize_path(&format!("{base_prefix}{name}"), "/");
        if !path.starts_with(&base_prefix) {
            return Err(ShellError::invalid(
                "archive entry path is empty or unsafe.",
            ));
        }
        if zip.is_some_and(|args| !args.has("-o")) && cx.run.stat_optional(&path)?.is_some() {
            return Err(ShellError::new(
                "invalid_request",
                format!("unzip: {path} already exists; nothing after it was extracted."),
                json!({"path":path,"completed_paths":written,"hint":"Pass -o to overwrite existing files."}),
            ));
        }
        cx.run.filesystem.overwrite(&path, &content, None)?;
        written.push(path);
    }
    let lines = if let Some(args) = zip {
        if args.has("-q") {
            Vec::new()
        } else {
            written
                .iter()
                .map(|path| format!("  inflating: {path}"))
                .collect()
        }
    } else {
        written.clone()
    };
    let mut result = output(lines, "write");
    result.result = json!({"written":written});
    Ok(result)
}
