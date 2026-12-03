//! Text transforms keep file boundaries where required and preserve byte
//! selections for utilities whose VFS option contract is byte-oriented.

use super::{CommandContext, Result, Segment, ShellError, byte_lines, input};
use crate::{Options, printf::escapes};
use indexmap::IndexMap;
use rand::seq::{IndexedRandom, SliceRandom};
use std::collections::BTreeMap;

pub(super) fn dispatch(cx: &mut CommandContext<'_, '_>, args: &Options<'_>) -> Result<Segment> {
    let mut result = Segment {
        class: Some("read-transform"),
        ..Segment::default()
    };
    result.stdout = match cx.name {
        "uniq" => uniq(cx, args)?,
        "cut" => cut(cx, args)?,
        "tr" => translate(cx, args)?,
        "tac" => {
            let content = input(cx, args, 0)?;
            let mut lines: Vec<_> = byte_lines(&content).collect();
            lines.reverse();
            let mut result = Vec::new();
            for line in lines {
                push_line(cx, &mut result, line)?;
            }
            result
        }
        "rev" | "nl" | "fold" | "expand" | "unexpand" => line_transform(cx, args)?,
        "column" => column(cx, args)?,
        "fmt" => paragraph(cx, args)?,
        "paste" => paste(cx, args)?,
        "tsort" => topology(cx, args)?,
        "look" => {
            let mut prefix = args
                .operands
                .first()
                .ok_or_else(|| ShellError::invalid("look requires a prefix."))?
                .as_bytes()
                .to_vec();
            let ignore_case = args.has("-f");
            if ignore_case {
                prefix.make_ascii_lowercase();
            }
            let content = input(cx, args, 1)?;
            let mut out = Vec::new();
            for line in byte_lines(&content) {
                if line.get(..prefix.len()).is_some_and(|start| {
                    if ignore_case {
                        start.eq_ignore_ascii_case(&prefix)
                    } else {
                        start == prefix
                    }
                }) {
                    push_line(cx, &mut out, line)?;
                }
            }
            result.status = u8::from(out.is_empty());
            out
        }
        "join" => join(cx, args)?,
        "shuf" => shuf(cx, args)?,
        _ => return Err(ShellError::invalid("Unknown VFS text filter.")),
    };
    Ok(result)
}

/// Append bounded data without allocating a row larger than the pipe ceiling.
fn push(cx: &CommandContext<'_, '_>, out: &mut Vec<u8>, bytes: &[u8]) -> Result<()> {
    cx.run.check_pipe(out.len().saturating_add(bytes.len()))?;
    out.extend_from_slice(bytes);
    Ok(())
}

fn push_line(cx: &CommandContext<'_, '_>, out: &mut Vec<u8>, row: &[u8]) -> Result<()> {
    push(cx, out, row)?;
    push(cx, out, b"\n")
}

fn spaces(cx: &CommandContext<'_, '_>, out: &mut Vec<u8>, n: usize) -> Result<()> {
    let length = out.len().saturating_add(n);
    cx.run.check_pipe(length)?;
    out.resize(length, b' ');
    Ok(())
}

fn number(args: &Options<'_>, command: &str, key: &str, default: usize) -> Result<usize> {
    Ok(super::super::read::natural(args, command, key)?.unwrap_or(default))
}

/// Compare runs by a byte window after the requested fields and bytes.
fn uniq(cx: &mut CommandContext<'_, '_>, args: &Options<'_>) -> Result<Vec<u8>> {
    if args.operands.len() > 1 {
        return Err(ShellError::unsupported(
            "uniq OUTPUT operands are not supported; redirect stdout instead (uniq in > /files/out).",
        ));
    }
    let skip_fields = number(args, "uniq", "-f", 0)?;
    let skip_bytes = number(args, "uniq", "-s", 0)?;
    let width = number(args, "uniq", "-w", usize::MAX)?;
    let input = input(cx, args, 0)?;
    let mut lines = byte_lines(&input).peekable();
    let mut out = Vec::new();
    while let Some(line) = lines.next() {
        cx.run.budget.check_time()?;
        let key = uniq_key(line, skip_fields, skip_bytes, width);
        let mut count = 1;
        while lines.peek().is_some_and(|line| {
            let next = uniq_key(line, skip_fields, skip_bytes, width);
            if args.has("-i") {
                key.eq_ignore_ascii_case(next)
            } else {
                key == next
            }
        }) {
            cx.run.budget.check_time()?;
            count += 1;
            lines.next();
        }
        if (args.has("-d") && count == 1) || (args.has("-u") && count != 1) {
            continue;
        }
        if args.has("-c") {
            push(cx, &mut out, format!("{count:>7} ").as_bytes())?;
        }
        push_line(cx, &mut out, line)?;
    }
    Ok(out)
}

fn uniq_key(line: &[u8], fields: usize, bytes: usize, width: usize) -> &[u8] {
    let mut tail = line;
    for _ in 0..fields {
        let start = tail.iter().position(|byte| !byte.is_ascii_whitespace());
        let Some(start) = start else {
            // PHP's field expression only removes a complete field prefix.
            tail = line;
            break;
        };
        tail = &tail[start..];
        let end = tail
            .iter()
            .position(u8::is_ascii_whitespace)
            .unwrap_or(tail.len());
        tail = &tail[end..];
    }
    let tail = &tail[bytes.min(tail.len())..];
    &tail[..width.min(tail.len())]
}

/// Parse inclusive ranges, including open ends. Reversed ends select no positions.
fn ranges(raw: &str) -> Result<Vec<(usize, usize)>> {
    let invalid = || {
        ShellError::hint(
            format!("cut: invalid field or character list \"{raw}\"."),
            "Examples: -f1, -f1,3, -f2-4, -f3-, -c1-10",
        )
    };
    let digits = |s: &str| s.bytes().all(|byte| byte.is_ascii_digit());
    let mut parsed: Vec<_> = raw
        .split(',')
        .map(|range| {
            let (start, end) = range
                .split_once('-')
                .map_or((range, None), |(start, end)| (start, Some(end)));
            if !digits(start)
                || end.is_some_and(|end| !digits(end))
                || (start.is_empty() && end.unwrap_or("").is_empty())
            {
                return Err(invalid());
            }
            let start = if start.is_empty() {
                1
            } else {
                start.parse::<usize>().unwrap_or(usize::MAX).max(1)
            };
            let end = match end {
                None => start,
                Some("") => usize::MAX,
                Some(end) => end.parse().unwrap_or(usize::MAX),
            };
            Ok((start, end))
        })
        .collect::<Result<_>>()?;
    // Merge overlapping ranges once so selecting each byte is logarithmic
    // even when an argument contains many comma-separated positions.
    parsed.retain(|(start, end)| start <= end);
    parsed.sort_unstable();
    let mut merged: Vec<(usize, usize)> = Vec::new();
    for (start, end) in parsed {
        if let Some(last) = merged
            .last_mut()
            .filter(|last| start <= last.1.saturating_add(1))
        {
            last.1 = last.1.max(end);
        } else {
            merged.push((start, end));
        }
    }
    Ok(merged)
}

fn cut(cx: &mut CommandContext<'_, '_>, args: &Options<'_>) -> Result<Vec<u8>> {
    let delimiter = match args.value("-d") {
        None | Some("\\t") => "\t",
        Some(raw) => raw,
    };
    let [delimiter] = delimiter.as_bytes() else {
        return Err(ShellError::hint(
            "cut: the delimiter must be a single character.",
            "Use awk -F '...' for multi-character separators.",
        ));
    };
    let output_separator = args
        .value("--output-delimiter")
        .map_or(std::slice::from_ref(delimiter), str::as_bytes);
    let bytes = args.value("-c").or(args.value("-b"));
    let ranges = ranges(bytes.or(args.value("-f")).ok_or_else(|| {
        ShellError::invalid(
            "cut: you must specify a list of bytes, characters, or fields (-b, -c, or -f).",
        )
    })?)?;
    let complement = args.has("--complement");
    let selected = |i| {
        let position = i + 1;
        ranges
            .get(ranges.partition_point(|range| range.1 < position))
            .is_some_and(|range| range.0 <= position)
            != complement
    };
    let input = input(cx, args, 0)?;
    let mut out = Vec::new();
    for line in byte_lines(&input) {
        cx.run.budget.check_time()?;
        if bytes.is_some() {
            out.extend(
                line.iter()
                    .enumerate()
                    .filter(|(i, _)| selected(*i))
                    .map(|(_, b)| *b),
            );
        } else if line.contains(delimiter) {
            let mut first = true;
            for (index, cell) in line.split(|byte| byte == delimiter).enumerate() {
                if selected(index) {
                    if !first {
                        push(cx, &mut out, output_separator)?;
                    }
                    push(cx, &mut out, cell)?;
                    first = false;
                }
            }
        } else if !args.has("-s") {
            push(cx, &mut out, line)?;
        } else {
            continue;
        }
        push(cx, &mut out, b"\n")?;
    }
    Ok(out)
}

/// Expand the VFS tr subset into bytes before building the translation map.
fn tr_set(raw: &str) -> Vec<u8> {
    const CLASSES: &[(&str, &str)] = &[
        (
            "[:alpha:]",
            "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ",
        ),
        ("[:digit:]", "0123456789"),
        (
            "[:alnum:]",
            "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789",
        ),
        ("[:lower:]", "abcdefghijklmnopqrstuvwxyz"),
        ("[:upper:]", "ABCDEFGHIJKLMNOPQRSTUVWXYZ"),
        ("[:space:]", " \t\n\r\x0b\x0c"),
        ("[:blank:]", " \t"),
        ("[:punct:]", r##"!"#$%&'()*+,-./:;<=>?@[\]^_`{|}~"##),
    ];
    let mut set = raw.to_owned();
    for (class, letters) in CLASSES {
        set = set.replace(class, letters);
    }
    let mut escaped = Vec::new();
    let mut cursor = set.as_bytes();
    while let Some((&byte, rest)) = cursor.split_first() {
        cursor = rest;
        if byte == b'\\'
            && let Some((&next, tail)) = rest.split_first()
            && matches!(next, b'n' | b't' | b'r' | b'\\')
        {
            escaped.push(match next {
                b'n' => b'\n',
                b't' => b'\t',
                b'r' => b'\r',
                _ => b'\\',
            });
            cursor = tail;
        } else {
            escaped.push(byte);
        }
    }
    let mut out = Vec::new();
    let mut cursor = escaped.as_slice();
    while let Some((&first, rest)) = cursor.split_first() {
        if let [b'-', last, tail @ ..] = rest {
            if first <= *last {
                out.extend(first..=*last);
            } else {
                out.extend([first, b'-', *last]);
            }
            cursor = tail;
        } else {
            out.push(first);
            cursor = rest;
        }
    }
    out
}

fn translate(cx: &mut CommandContext<'_, '_>, args: &Options<'_>) -> Result<Vec<u8>> {
    let delete = args.has("-d");
    let squeeze = args.has("-s");
    let set_count = if delete && !squeeze || squeeze && !delete && args.operands.len() == 1 {
        1
    } else {
        2
    };
    if args.operands.len() < set_count {
        return Err(ShellError::invalid(if set_count == 1 {
            "tr requires a character set."
        } else {
            "tr requires source and target character sets."
        }));
    }
    let mut first = tr_set(args.operands[0]);
    let second = if set_count == 2 {
        tr_set(args.operands[1])
    } else {
        Vec::new()
    };
    if args.has("-c") || args.has("-C") {
        let mut contained = [false; 256];
        for byte in first {
            contained[usize::from(byte)] = true;
        }
        first = (0..=u8::MAX)
            .filter(|byte| !contained[usize::from(*byte)])
            .collect();
    }
    let mut map: [Option<u8>; 256] = std::array::from_fn(|i| Some(i as u8));
    if delete {
        if first.is_empty() {
            map[0] = None;
        }
        for &byte in &first {
            map[usize::from(byte)] = None;
        }
    } else if set_count == 2 {
        for (i, &byte) in first.iter().enumerate() {
            map[usize::from(byte)] = second.get(i).or_else(|| second.last()).copied();
        }
    }
    let mut squeezable = [false; 256];
    if squeeze {
        for byte in if set_count == 2 { second } else { first } {
            squeezable[usize::from(byte)] = true;
        }
    }
    let content = input(cx, args, set_count)?;
    let mut out = Vec::with_capacity(content.len());
    for bytes in content.chunks(8192) {
        cx.run.budget.check_time()?;
        for byte in bytes.iter().filter_map(|&byte| map[usize::from(byte)]) {
            if !(squeezable[usize::from(byte)] && out.last() == Some(&byte)) {
                out.push(byte);
            }
        }
    }
    Ok(out)
}

/// Render the commands whose state resets for every source line.
fn line_transform(cx: &mut CommandContext<'_, '_>, args: &Options<'_>) -> Result<Vec<u8>> {
    let content = input(cx, args, 0)?;
    let mut out = Vec::new();
    let signed = |key, default| {
        args.value(key)
            .map(|raw| raw.parse::<i64>().unwrap_or(0))
            .unwrap_or(default)
    };
    let mut line_number = signed("-v", 1);
    let step = signed("-i", 1).max(1);
    let style = args.value("-b").unwrap_or("t");
    let separator = args.value("-s").unwrap_or("\t");
    if cx.name == "nl" && !matches!(style, "a" | "t" | "n") {
        return Err(ShellError::invalid(
            "nl -b supports a (all lines), t (non-empty lines), and n (none).",
        ));
    }
    let width = match cx.name {
        "fold" => number(args, "fold", "-w", 80)?.max(1),
        "nl" => signed("-w", 6).max(1) as usize,
        _ => 1,
    };
    let tab = number(args, cx.name, "-t", 8)?.max(1);
    for line in byte_lines(&content) {
        cx.run.budget.check_time()?;
        match cx.name {
            "nl" => {
                if style == "n" || style == "t" && line.iter().all(u8::is_ascii_whitespace) {
                    spaces(cx, &mut out, width.saturating_add(separator.len()))?;
                } else {
                    let rendered = line_number.to_string();
                    spaces(cx, &mut out, width.saturating_sub(rendered.len()))?;
                    push(cx, &mut out, rendered.as_bytes())?;
                    push(cx, &mut out, separator.as_bytes())?;
                    line_number = line_number.saturating_add(step);
                }
                push(cx, &mut out, line)?;
            }
            "rev" => {
                for c in String::from_utf8_lossy(line).chars().rev() {
                    push(cx, &mut out, c.encode_utf8(&mut [0; 4]).as_bytes())?;
                }
            }
            "fold" => {
                let text = String::from_utf8_lossy(line);
                if text.chars().count() <= width {
                    push(cx, &mut out, line)?;
                } else if args.has("-s") {
                    wrap(cx, &mut out, line, width, true)?;
                } else {
                    for (i, c) in text.chars().enumerate() {
                        if i > 0 && i.is_multiple_of(width) {
                            push(cx, &mut out, b"\n")?;
                        }
                        push(cx, &mut out, c.encode_utf8(&mut [0; 4]).as_bytes())?;
                    }
                }
            }
            "expand" => tabs(cx, &mut out, line, tab, false, !args.has("-i"))?,
            _ => tabs(
                cx,
                &mut out,
                line,
                tab,
                true,
                args.has("-a") || args.value("-t").is_some(),
            )?,
        }
        push(cx, &mut out, b"\n")?;
    }
    Ok(out)
}

/// Expand or combine spaces at tab stops. Leading-only mode ends at text.
fn tabs(
    cx: &CommandContext<'_, '_>,
    out: &mut Vec<u8>,
    line: &[u8],
    tab: usize,
    unexpand: bool,
    all: bool,
) -> Result<()> {
    let mut column = 0usize;
    let mut initial = true;
    let mut pending = 0;
    for c in String::from_utf8_lossy(line).chars() {
        if unexpand && c == ' ' && (initial || all) {
            pending += 1;
            column = column.saturating_add(1);
            if column.is_multiple_of(tab) {
                push(cx, out, if pending > 1 { b"\t" } else { b" " })?;
                pending = 0;
            }
            continue;
        }
        spaces(cx, out, pending)?;
        pending = 0;
        if c == '\t' && (unexpand || initial || all) {
            let count = tab - column % tab;
            if unexpand {
                push(cx, out, b"\t")?;
            } else {
                spaces(cx, out, count)?;
            }
            column = column.saturating_add(count);
        } else {
            push(cx, out, c.encode_utf8(&mut [0; 4]).as_bytes())?;
            column = column.saturating_add(1);
        }
        initial &= matches!(c, '\t' | ' ');
    }
    spaces(cx, out, pending)
}

/// Match wordwrap's single ASCII space breaks and optional long word cuts.
fn wrap(
    cx: &CommandContext<'_, '_>,
    out: &mut Vec<u8>,
    text: &[u8],
    width: usize,
    cut: bool,
) -> Result<()> {
    let mut start = 0;
    let mut space = None;
    for (i, &byte) in text.iter().enumerate() {
        if byte == b' ' {
            if i - start >= width {
                push_line(cx, out, &text[start..i])?;
                start = i + 1;
                space = None;
            } else {
                space = Some(i);
            }
        } else if i - start >= width {
            if let Some(position) = space.take() {
                push_line(cx, out, &text[start..position])?;
                start = position + 1;
            } else if cut {
                push_line(cx, out, &text[start..i])?;
                start = i;
            }
        }
    }
    push(cx, out, &text[start..])
}

/// Normalize whitespace inside paragraphs and retain one paragraph separator.
fn paragraph(cx: &mut CommandContext<'_, '_>, args: &Options<'_>) -> Result<Vec<u8>> {
    let width = number(args, "fmt", "-w", 75)?.max(1);
    let content = input(cx, args, 0)?;
    let mut out = Vec::new();
    let mut paragraph = Vec::new();
    for line in byte_lines(&content).chain([&b""[..]]) {
        cx.run.budget.check_time()?;
        if line.iter().all(u8::is_ascii_whitespace) {
            if !paragraph.is_empty() {
                if !out.is_empty() {
                    push(cx, &mut out, b"\n")?;
                }
                wrap(cx, &mut out, &paragraph, width, false)?;
                push(cx, &mut out, b"\n")?;
                paragraph.clear();
            }
        } else {
            for word in line
                .split(u8::is_ascii_whitespace)
                .filter(|word| !word.is_empty())
            {
                if !paragraph.is_empty() {
                    push(cx, &mut paragraph, b" ")?;
                }
                push(cx, &mut paragraph, word)?;
            }
        }
    }
    Ok(out)
}

/// Split on an explicit possibly multibyte separator, or collapse whitespace.
fn cells<'a>(line: &'a [u8], separator: Option<&[u8]>) -> Vec<&'a [u8]> {
    if let Some(separator) = separator {
        let mut rest = line;
        let mut fields = Vec::new();
        while let Some(index) = rest.windows(separator.len()).position(|at| at == separator) {
            fields.push(&rest[..index]);
            rest = &rest[index + separator.len()..];
        }
        fields.push(rest);
        fields
    } else {
        let words: Vec<_> = line
            .split(u8::is_ascii_whitespace)
            .filter(|part| !part.is_empty())
            .collect();
        if words.is_empty() { vec![b""] } else { words }
    }
}

fn column(cx: &mut CommandContext<'_, '_>, args: &Options<'_>) -> Result<Vec<u8>> {
    let separator = args.value("-s").map(str::as_bytes);
    let glue = args.value("-o").unwrap_or("  ").as_bytes();
    if separator.is_some_and(<[u8]>::is_empty) {
        return Err(ShellError::invalid(
            "column: the separator must not be empty.",
        ));
    }
    let input = input(cx, args, 0)?;
    let mut out = Vec::new();
    if !args.has("-t") && separator.is_none() {
        for line in byte_lines(&input) {
            push_line(cx, &mut out, line)?;
        }
        return Ok(out);
    }
    let mut widths = Vec::new();
    let length = |field: &[u8]| String::from_utf8_lossy(field).chars().count();
    for line in byte_lines(&input) {
        cx.run.budget.check_time()?;
        for (i, field) in cells(line, separator).iter().enumerate() {
            let size = length(field);
            if let Some(width) = widths.get_mut(i) {
                *width = size.max(*width);
            } else {
                widths.push(size);
            }
        }
    }
    for line in byte_lines(&input) {
        cx.run.budget.check_time()?;
        let start = out.len();
        for (i, (field, width)) in cells(line, separator).into_iter().zip(&widths).enumerate() {
            if i > 0 {
                push(cx, &mut out, glue)?;
            }
            push(cx, &mut out, field)?;
            spaces(cx, &mut out, width.saturating_sub(length(field)))?;
        }
        while out.len() > start
            && out
                .last()
                .is_some_and(|b| b.is_ascii_whitespace() || *b == 0)
        {
            out.pop();
        }
        push(cx, &mut out, b"\n")?;
    }
    Ok(out)
}

/// Preserve input columns separately. Only the first dash consumes stdin.
fn paste(cx: &mut CommandContext<'_, '_>, args: &Options<'_>) -> Result<Vec<u8>> {
    let delimiter = args
        .value("-d")
        .map_or_else(|| vec![b'\t'], |raw| escapes(raw.as_bytes(), false).0);
    let text = String::from_utf8_lossy(&delimiter);
    let delimiters: Vec<_> = text
        .char_indices()
        .map(|(i, c)| &text.as_bytes()[i..i + c.len_utf8()])
        .collect();
    let delimiter_at = |index: usize| {
        if delimiters.is_empty() {
            &b""[..]
        } else {
            delimiters[index % delimiters.len()]
        }
    };
    let mut paths = cx.run.paths(args, 0)?;
    if paths.is_empty() {
        paths.push("-".to_owned());
    }
    let mut stdin = cx.stdin;
    let mut contents = Vec::new();
    let mut total = 0usize;
    for path in paths {
        cx.checkpoint()?;
        let content = if path == "-" {
            std::borrow::Cow::Borrowed(std::mem::take(&mut stdin))
        } else {
            cx.run.input_file(&path, stdin)?
        };
        total = total.saturating_add(content.len());
        cx.run.check_pipe(total)?;
        contents.push(content);
    }
    let mut out = Vec::new();
    if args.has("-s") {
        for content in &contents {
            for (index, line) in byte_lines(content).enumerate() {
                cx.run.budget.check_time()?;
                if index > 0 {
                    push(cx, &mut out, delimiter_at(index - 1))?;
                }
                push(cx, &mut out, line)?;
            }
            push(cx, &mut out, b"\n")?;
        }
    } else {
        let mut columns: Vec<_> = contents
            .iter()
            .map(|content| byte_lines(content).peekable())
            .collect();
        while columns.iter_mut().any(|column| column.peek().is_some()) {
            cx.run.budget.check_time()?;
            for (index, column) in columns.iter_mut().enumerate() {
                if index > 0 {
                    push(cx, &mut out, delimiter_at(index - 1))?;
                }
                push(cx, &mut out, column.next().unwrap_or_default())?;
            }
            push(cx, &mut out, b"\n")?;
        }
    }
    Ok(out)
}

/// Depth-first postorder with an explicit stack and stable encounter order.
fn topology(cx: &mut CommandContext<'_, '_>, args: &Options<'_>) -> Result<Vec<u8>> {
    let input = input(cx, args, 0)?;
    let mut words = input
        .split(u8::is_ascii_whitespace)
        .filter(|word| !word.is_empty());
    let mut nodes: IndexMap<&[u8], Vec<&[u8]>> = IndexMap::new();
    while let Some(from) = words.next() {
        cx.run.budget.check_time()?;
        let to = words
            .next()
            .ok_or_else(|| ShellError::invalid("tsort: input contains an odd number of tokens."))?;
        let edges = nodes.entry(from).or_default();
        if from != to {
            edges.push(to);
        }
        nodes.entry(to).or_default();
    }
    let mut finished = indexmap::IndexSet::new();
    let mut active = indexmap::IndexSet::new();
    for &root in nodes.keys() {
        let mut stack = vec![(root, false)];
        while let Some((node, leaving)) = stack.pop() {
            cx.run.budget.check_time()?;
            if leaving {
                active.swap_remove(node);
                finished.insert(node);
            } else if !finished.contains(node) {
                if !active.insert(node) {
                    return Err(ShellError::invalid("tsort: input contains a loop."));
                }
                stack.push((node, true));
                if let Some(edges) = nodes.get(node) {
                    stack.extend(edges.iter().rev().map(|&child| (child, false)));
                }
            }
        }
    }
    let mut out = Vec::new();
    for node in finished.into_iter().rev() {
        push_line(cx, &mut out, node)?;
    }
    Ok(out)
}

/// Match each left row against the right rows sharing its key in input order.
fn join(cx: &mut CommandContext<'_, '_>, args: &Options<'_>) -> Result<Vec<u8>> {
    let separator = match args.value("-t") {
        Some("\\t") => Some(&b"\t"[..]),
        other => other.map(str::as_bytes),
    };
    if separator.is_some_and(<[u8]>::is_empty) {
        return Err(ShellError::invalid(
            "join: the separator must not be empty.",
        ));
    }
    let both = number(args, "join", "-j", 1)?.max(1);
    let left_key = number(args, "join", "-1", both)?.max(1) - 1;
    let right_key = number(args, "join", "-2", both)?.max(1) - 1;
    let paths = cx.run.paths(args, 0)?;
    let [left, right] = paths.as_slice() else {
        return Err(ShellError::invalid(
            "join requires exactly two files (- for stdin).",
        ));
    };
    let right = cx.run.input_file(right, cx.stdin)?;
    let left = cx.run.input_file(left, cx.stdin)?;
    let mut index: BTreeMap<&[u8], Vec<Vec<&[u8]>>> = BTreeMap::new();
    for line in byte_lines(&right) {
        cx.run.budget.check_time()?;
        let row = cells(line, separator);
        index
            .entry(row.get(right_key).copied().unwrap_or_default())
            .or_default()
            .push(row);
    }
    let glue = separator.unwrap_or(b" ");
    let mut out = Vec::new();
    for line in byte_lines(&left) {
        cx.run.budget.check_time()?;
        let row = cells(line, separator);
        let key = row.get(left_key).copied().unwrap_or_default();
        if let Some(matches) = index.get(key) {
            for right in matches {
                cx.run.budget.check_time()?;
                push(cx, &mut out, key)?;
                for (key_index, cells) in [(left_key, &row), (right_key, right)] {
                    for cell in cells
                        .iter()
                        .enumerate()
                        .filter_map(|(i, cell)| (i != key_index).then_some(cell))
                    {
                        push(cx, &mut out, glue)?;
                        push(cx, &mut out, cell)?;
                    }
                }
                push(cx, &mut out, b"\n")?;
            }
        }
    }
    Ok(out)
}

/// Sample through Rust's RNG and bound each emitted record before allocating it.
fn shuf(cx: &mut CommandContext<'_, '_>, args: &Options<'_>) -> Result<Vec<u8>> {
    let input;
    let mut items: Vec<_> = if args.has("-e") {
        args.operands
            .iter()
            .map(|operand| operand.as_bytes())
            .collect()
    } else {
        input = self::input(cx, args, 0)?;
        byte_lines(&input).collect()
    };
    let count = number(args, "shuf", "-n", items.len())?;
    let delimiter = if args.has("-z") { b"\0" } else { b"\n" };
    let mut rng = rand::rng();
    let mut out = Vec::new();
    if args.has("-r") {
        if !items.is_empty() {
            for _ in 0..count.max(1) {
                cx.run.budget.check_time()?;
                if let Some(item) = items.choose(&mut rng) {
                    push(cx, &mut out, item)?;
                    push(cx, &mut out, delimiter)?;
                }
            }
        }
    } else {
        items.shuffle(&mut rng);
        for item in items.into_iter().take(count) {
            push(cx, &mut out, item)?;
            push(cx, &mut out, delimiter)?;
        }
    }
    Ok(out)
}
