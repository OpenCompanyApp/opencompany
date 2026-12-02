//! Byte comparison, sorted line merging, and checksums over complete VFS reads.

use super::{
    CommandContext, Result, Segment, normalize_path, read::natural, registry, search::byte_lines,
};
use crate::{Options, ShellError};
use serde_json::json;
use sha2::Digest as _;
use std::cmp::Ordering;

pub(super) fn dispatch(cx: &mut CommandContext<'_, '_>) -> Result<Segment> {
    let args = registry::args(cx.name, cx.spec, cx.argv, cx.literal, cx.glob)?;
    let paths = cx.run.paths(&args, 0)?;
    let mut output = Segment {
        class: Some("read-transform"),
        ..Segment::default()
    };
    if matches!(cx.name, "cmp" | "comm") {
        let [left, right] = paths.as_slice() else {
            return Err(ShellError::invalid(if cx.name == "cmp" {
                "cmp requires exactly two paths (- for stdin)."
            } else {
                "comm requires exactly two sorted files (- for stdin)."
            }));
        };
        let a = cx.run.input_file(left, cx.stdin)?;
        let b = cx.run.input_file(right, cx.stdin)?;
        if cx.name == "cmp" {
            cmp(cx, &args, (&a, left), (&b, right), &mut output)?;
        } else {
            comm(cx, &args, (&a, left), (&b, right), &mut output)?;
        }
    } else {
        checksum(cx, &args, paths, &mut output)?;
    }
    Ok(output)
}

/// Compare the selected byte ranges. EOF is reported separately from differences.
fn cmp(
    cx: &mut CommandContext<'_, '_>,
    args: &Options<'_>,
    (a, left): (&[u8], &str),
    (b, right): (&[u8], &str),
    output: &mut Segment,
) -> Result<()> {
    let (a, b) = if let Some(raw) = args.value("-i") {
        let (first, second) = raw.split_once(':').unwrap_or((raw, raw));
        let offset = |raw: &str| {
            if raw.is_empty() || !raw.bytes().all(|c| c.is_ascii_digit()) {
                return Err(ShellError::invalid("cmp -i requires SKIP or SKIP1:SKIP2."));
            }
            Ok(raw.parse::<usize>().unwrap_or(usize::MAX))
        };
        (
            &a[offset(first)?.min(a.len())..],
            &b[offset(second)?.min(b.len())..],
        )
    } else {
        (a, b)
    };
    let limit = natural(args, "cmp", "-n")?.unwrap_or(usize::MAX);
    let (a, b) = (&a[..a.len().min(limit)], &b[..b.len().min(limit)]);
    if a == b {
        return Ok(());
    }
    output.status = 1;
    if args.has("-s") {
        return Ok(());
    }
    let eof = || {
        let shorter = if a.len() < b.len() { left } else { right };
        format!("cmp: EOF on {shorter} after byte {}", a.len().min(b.len()))
    };
    let mut differences = a.iter().zip(b).enumerate().filter(|(_, (a, b))| a != b);
    if args.has("-l") {
        for (index, (a, b)) in differences {
            output
                .stdout
                .extend(format!("{} {a:>3o} {b:>3o}\n", index + 1).bytes());
            cx.run.check_pipe(output.stdout.len())?;
        }
        if a.len() != b.len() {
            output.stderr = eof();
        }
    } else if let Some((index, (&byte_a, &byte_b))) = differences.next() {
        let line = 1 + a[..index].iter().filter(|byte| **byte == b'\n').count();
        output.stdout =
            format!("{left} {right} differ: byte {}, line {line}", index + 1).into_bytes();
        if args.has("-b") {
            output.stdout.extend(format!(" is {byte_a:>3o} ").bytes());
            output.stdout.push(byte_a);
            output.stdout.extend(format!(" {byte_b:>3o} ").bytes());
            output.stdout.push(byte_b);
        }
        output.stdout.push(b'\n');
    } else {
        output.stderr = eof();
    }
    Ok(())
}

/// Merge duplicate rows one for one, counting only visible columns for indentation.
fn comm(
    cx: &mut CommandContext<'_, '_>,
    args: &Options<'_>,
    (a, left): (&[u8], &str),
    (b, right): (&[u8], &str),
    output: &mut Segment,
) -> Result<()> {
    if args.has("--check-order") {
        for (content, path) in [(a, left), (b, right)] {
            let mut previous: &[u8] = b"";
            for (index, line) in byte_lines(content).enumerate() {
                if previous > line {
                    return Err(ShellError::hint(
                        format!(
                            "comm: file {path} is not in sorted order (line {}).",
                            index + 1
                        ),
                        "Sort both inputs first (sort a > /files/a.sorted).",
                    ));
                }
                previous = line;
            }
        }
    }
    let show = [!args.has("-1"), !args.has("-2"), !args.has("-3")];
    let (mut a, mut b) = (byte_lines(a).peekable(), byte_lines(b).peekable());
    loop {
        let (column, line) = match (a.peek().copied(), b.peek().copied()) {
            (None, None) => break,
            (Some(line), None) => (0, line),
            (None, Some(line)) => (1, line),
            (Some(left), Some(right)) => match left.cmp(right) {
                Ordering::Less => (0, left),
                Ordering::Greater => (1, right),
                Ordering::Equal => (2, left),
            },
        };
        if column != 1 {
            a.next();
        }
        if column != 0 {
            b.next();
        }
        if show[column] {
            output.stdout.extend(
                show[..column]
                    .iter()
                    .filter(|visible| **visible)
                    .map(|_| b'\t'),
            );
            output.stdout.extend_from_slice(line);
            output.stdout.push(b'\n');
            cx.run.check_pipe(output.stdout.len())?;
        }
    }
    Ok(())
}

/// Hash whole streams and resolve manifest paths against the working directory.
fn checksum(
    cx: &mut CommandContext<'_, '_>,
    args: &Options<'_>,
    mut paths: Vec<String>,
    output: &mut Segment,
) -> Result<()> {
    let (width, hash): (usize, fn(&[u8]) -> String) = match cx.name {
        "md5sum" => (32, |bytes| {
            hex::encode(<md5::Md5 as md5::Digest>::digest(bytes))
        }),
        "sha1sum" => (40, |bytes| hex::encode(sha1::Sha1::digest(bytes))),
        _ => (64, |bytes| hex::encode(sha2::Sha256::digest(bytes))),
    };
    if paths.is_empty() {
        paths.push("-".into());
    }
    let mut failed = 0;
    for path in paths {
        cx.checkpoint()?;
        let bytes = cx.run.input_file(&path, cx.stdin)?;
        if !args.has("-c") {
            output
                .stdout
                .extend(format!("{}  {path}\n", hash(&bytes)).bytes());
            cx.run.check_pipe(output.stdout.len())?;
            continue;
        }
        for line in byte_lines(&bytes).filter_map(|line| std::str::from_utf8(line).ok()) {
            cx.run.budget.check_time()?;
            let Some(sum) = line.get(..width) else {
                continue;
            };
            let rest = &line[width..];
            if !sum.bytes().all(|byte| byte.is_ascii_hexdigit())
                || !rest.starts_with(|c: char| c.is_ascii_whitespace())
            {
                continue;
            }
            let rest = rest.trim_start_matches(|c: char| c.is_ascii_whitespace());
            let target = rest.strip_prefix('*').unwrap_or(rest).trim();
            if target.is_empty() {
                continue;
            }
            let target = normalize_path(target, &cx.run.session.cwd);
            let status = match cx.run.read(&target) {
                Ok(content) if hash(&content.bytes).eq_ignore_ascii_case(sum) => "OK",
                Ok(_) => "FAILED",
                Err(_) => "FAILED open or read",
            };
            failed += usize::from(status != "OK");
            output
                .stdout
                .extend(format!("{target}: {status}\n").bytes());
            cx.run.check_pipe(output.stdout.len())?;
        }
    }
    if failed > 0 {
        output.status = 1;
        output.stderr = format!(
            "{}: WARNING: {failed} computed checksum(s) did NOT match",
            cx.name
        );
    }
    Ok(())
}
