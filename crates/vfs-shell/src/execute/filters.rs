//! Byte-preserving filters over full virtual content and pipe input.

use super::{CommandContext, Result, Segment, registry, search::byte_lines};
use crate::{Options, ShellError};
use base64::{
    Engine as _, alphabet,
    engine::{DecodePaddingMode, GeneralPurpose, GeneralPurposeConfig},
};
use pcre2::bytes::Regex;
use serde_json::json;
use std::cmp::Ordering;

mod text;

pub(super) fn dispatch(cx: &mut CommandContext<'_, '_>) -> Result<Segment> {
    let args = registry::args(cx.name, cx.spec, cx.argv, cx.literal, cx.glob)?;
    let stdout = match cx.name {
        "base64" => base64(&args, &input(cx, &args, 0)?)?,
        "sort" => sort(&args, &input(cx, &args, 0)?)?,
        _ => return text::dispatch(cx, &args),
    };
    Ok(Segment {
        stdout,
        class: Some("read-transform"),
        ..Segment::default()
    })
}

/// Join file streams with a newline only where the previous content needs one.
pub(super) fn input(
    cx: &mut CommandContext<'_, '_>,
    args: &Options<'_>,
    offset: usize,
) -> Result<Vec<u8>> {
    let paths = cx.run.paths(args, offset)?;
    if paths.is_empty() {
        return Ok(cx.stdin.to_vec());
    }
    let mut content = Vec::new();
    for path in paths {
        cx.checkpoint()?;
        let source = if path == "-" {
            std::borrow::Cow::Borrowed(cx.stdin)
        } else {
            std::borrow::Cow::Owned(cx.run.read(&path)?.bytes)
        };
        if !content.is_empty() && !content.ends_with(b"\n") {
            content.push(b'\n');
        }
        cx.run
            .check_pipe(content.len().saturating_add(source.len()))?;
        content.extend_from_slice(&source);
    }
    Ok(content)
}

fn base64(args: &Options<'_>, content: &[u8]) -> Result<Vec<u8>> {
    let engine = GeneralPurpose::new(
        &alphabet::STANDARD,
        GeneralPurposeConfig::new()
            .with_decode_padding_mode(DecodePaddingMode::Indifferent)
            .with_decode_allow_trailing_bits(true),
    );
    if args.has("-d") || args.has("-D") {
        let cleaned: Vec<_> = content
            .iter()
            .copied()
            .filter(|byte| !byte.is_ascii_whitespace())
            .collect();
        return engine
            .decode(cleaned)
            .map_err(|_| ShellError::invalid("base64: invalid input."));
    }
    let width = args
        .value("-w")
        .map(|raw| {
            raw.parse::<usize>().map_err(|_| {
                ShellError::new(
                    "invalid_request",
                    format!("base64 -w requires an integer value, got \"{raw}\"."),
                    json!({"command":"base64","option":"-w"}),
                )
            })
        })
        .transpose()?
        .unwrap_or(76);
    let bytes = engine.encode(content).into_bytes();
    if bytes.is_empty() {
        return Ok(bytes);
    }
    let width = if width == 0 { bytes.len() } else { width };
    Ok(bytes
        .chunks(width)
        .flat_map(|line| line.iter().copied().chain(*b"\n"))
        .collect())
}

struct Key {
    start: usize,
    offset: usize,
    end: Option<usize>,
    modifiers: Vec<u8>,
}

impl Key {
    fn parse(regex: &Regex, spec: &str, global: &[u8]) -> Result<Self> {
        let invalid = || {
            ShellError::new(
                "invalid_request",
                format!("sort: invalid key \"{spec}\"."),
                json!({"hint":"Use -k F[,F] with optional modifiers, e.g. -k 2,2n or -k3r."}),
            )
        };
        let value = regex
            .captures(spec.as_bytes())
            .map_err(|_| invalid())?
            .ok_or_else(invalid)?;
        let number = |at| {
            value
                .get(at)
                .and_then(|part| std::str::from_utf8(part.as_bytes()).ok())
                .map(|part| part.parse::<usize>().unwrap_or(usize::MAX))
        };
        let letters: Vec<u8> = [3, 6]
            .into_iter()
            .filter_map(|index| value.get(index))
            .flat_map(|part| part.as_bytes().iter().copied())
            .collect();
        Ok(Self {
            start: number(1).unwrap_or(1).max(1),
            offset: number(2).unwrap_or(1).saturating_sub(1),
            end: number(4),
            modifiers: if letters.is_empty() {
                global.to_vec()
            } else {
                letters
            },
        })
    }

    /// The default separator keeps each field's preceding whitespace, and
    /// start columns count bytes as in PHP.
    fn extract<'a>(&self, line: &'a [u8], separator: Option<u8>) -> &'a [u8] {
        let (start, end) = if let Some(separator) = separator {
            let mut offset = 0usize;
            let mut first = None;
            let mut last = 0;
            for (index, field) in line.split(|byte| *byte == separator).enumerate() {
                let field_end = offset + field.len();
                if index + 1 == self.start {
                    first = Some(offset);
                }
                if index + 1 > self.end.unwrap_or(usize::MAX) {
                    break;
                }
                last = field_end;
                offset = field_end.saturating_add(1);
            }
            (first.unwrap_or(line.len()), last)
        } else {
            let mut field = 0;
            let mut offset = 0;
            let mut start = line.len();
            let mut end = 0;
            while offset < line.len() {
                let begin = offset;
                while offset < line.len() && line[offset].is_ascii_whitespace() {
                    offset += 1;
                }
                if offset == line.len() {
                    break;
                }
                while offset < line.len() && !line[offset].is_ascii_whitespace() {
                    offset += 1;
                }
                field += 1;
                if field == self.start {
                    start = begin;
                }
                if field > self.end.unwrap_or(usize::MAX) {
                    break;
                }
                end = offset;
            }
            (start, end)
        };
        let start = start.saturating_add(self.offset).min(end);
        let value = &line[start..end];
        if separator.is_none() {
            trim(value)
        } else {
            value
        }
    }
}

/// Sort stable runs by the declared keys, keeping the first input row for
/// equal keys when --unique is set.
fn sort(args: &Options<'_>, content: &[u8]) -> Result<Vec<u8>> {
    let separator = match args.value("-t") {
        Some("\\t") => Some(b'\t'),
        Some(word) if word.len() == 1 => Some(word.as_bytes()[0]),
        Some(_) => {
            return Err(ShellError::invalid(
                "sort -t requires a single-character separator.",
            ));
        }
        None => None,
    };
    let global: Vec<_> = b"nhVMfbr"
        .iter()
        .copied()
        .filter(|letter| args.has(&format!("-{}", char::from(*letter))))
        .collect();
    let key_grammar =
        Regex::new(r"^(\d+)(?:\.(\d+))?([bdfhMnrV]*)(?:,(\d+)(?:\.(\d+))?([bdfhMnrV]*))?$")
            .map_err(|_| ShellError::invalid("Invalid sort key grammar."))?;
    let keys: Vec<_> = args
        .values
        .get("-k")
        .into_iter()
        .flatten()
        .map(|spec| Key::parse(&key_grammar, spec, &global))
        .collect::<Result<_>>()?;
    let compare = |a: &[u8], b: &[u8]| {
        if keys.is_empty() {
            return values(a, b, &global);
        }
        keys.iter()
            .map(|key| {
                values(
                    key.extract(a, separator),
                    key.extract(b, separator),
                    &key.modifiers,
                )
            })
            .find(|cmp| !cmp.is_eq())
            .unwrap_or(Ordering::Equal)
    };
    let mut lines: Vec<_> = byte_lines(content).collect();
    let tie_break = !args.has("-s") && !args.has("-u");
    lines.sort_by(|a, b| {
        let cmp = compare(a, b);
        if cmp.is_eq() && tie_break {
            if args.has("-r") { b.cmp(a) } else { a.cmp(b) }
        } else {
            cmp
        }
    });
    if args.has("-u") {
        lines.dedup_by(|a, b| compare(a, b).is_eq());
    }
    Ok(lines
        .into_iter()
        .flat_map(|line| line.iter().copied().chain(*b"\n"))
        .collect())
}

fn trim(value: &[u8]) -> &[u8] {
    let start = value
        .iter()
        .position(|byte| !byte.is_ascii_whitespace())
        .unwrap_or(value.len());
    &value[start..]
}

fn values(a: &[u8], b: &[u8], modifiers: &[u8]) -> Ordering {
    let (a, b) = if modifiers.contains(&b'b') {
        (trim(a), trim(b))
    } else {
        (a, b)
    };
    let cmp = if modifiers.contains(&b'n') || modifiers.contains(&b'h') {
        let human = !modifiers.contains(&b'n');
        number(a, human).total_cmp(&number(b, human))
    } else if modifiers.contains(&b'V') {
        if modifiers.contains(&b'f') {
            version_order(&a.to_ascii_lowercase(), &b.to_ascii_lowercase())
        } else {
            version_order(a, b)
        }
    } else if modifiers.contains(&b'M') {
        let month = |raw: &[u8]| {
            let raw = trim(raw);
            let name = raw.get(..3).map(<[u8]>::to_ascii_uppercase);
            [
                b"JAN", b"FEB", b"MAR", b"APR", b"MAY", b"JUN", b"JUL", b"AUG", b"SEP", b"OCT",
                b"NOV", b"DEC",
            ]
            .iter()
            .position(|month| name.as_deref() == Some(month.as_slice()))
        };
        month(a).cmp(&month(b))
    } else if modifiers.contains(&b'f') {
        a.iter()
            .map(u8::to_ascii_lowercase)
            .cmp(b.iter().map(u8::to_ascii_lowercase))
    } else {
        a.cmp(b)
    };
    if modifiers.contains(&b'r') {
        cmp.reverse()
    } else {
        cmp
    }
}

fn number(raw: &[u8], human: bool) -> f64 {
    let bytes = trim(raw);
    let start = usize::from(matches!(bytes.first(), Some(b'+' | b'-')));
    let mut end = start;
    let mut decimal = false;
    while let Some(&byte) = bytes.get(end) {
        if byte == b'.' && !decimal {
            decimal = true;
        } else if !byte.is_ascii_digit() {
            break;
        }
        end += 1;
    }
    let number: f64 = std::str::from_utf8(&bytes[..end])
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(0.);
    if human {
        let suffix = trim(&bytes[end..]).first().map(u8::to_ascii_uppercase);
        let power = b"KMGTP"
            .iter()
            .position(|unit| Some(*unit) == suffix)
            .map_or(0, |n| n + 1);
        number * 1024_f64.powi(power as i32)
    } else if number == 0. {
        0.
    } else {
        number
    }
}

/// Compare PHP version components. Non-alphanumeric runs delimit
/// components, as do transitions between digits and letters.
fn version_order(a: &[u8], b: &[u8]) -> Ordering {
    if a.is_empty() || b.is_empty() {
        return a.is_empty().cmp(&b.is_empty()).reverse();
    }
    let mut left = VersionParts(a);
    let mut right = VersionParts(b);
    loop {
        let cmp = match (left.next(), right.next()) {
            (Some(a), Some(b)) if a[0].is_ascii_digit() && b[0].is_ascii_digit() => {
                let digits = |part: &[u8]| {
                    part.iter().fold(0_i64, |value, &byte| {
                        value
                            .saturating_mul(10)
                            .saturating_add(i64::from(byte - b'0'))
                    })
                };
                digits(a).cmp(&digits(b))
            }
            (Some(a), Some(b)) => version_stage(a).cmp(&version_stage(b)),
            (Some(a), None) => return extra_version_part(a),
            (None, Some(b)) => return extra_version_part(b).reverse(),
            (None, None) => return Ordering::Equal,
        };
        if !cmp.is_eq() {
            return cmp;
        }
    }
}

/// Keep empty trailing components out of the comparison while distinguishing
/// a numeric continuation from a prerelease suffix.
fn extra_version_part(part: &[u8]) -> Ordering {
    if part[0].is_ascii_digit() {
        Ordering::Greater
    } else {
        version_stage(part).cmp(&version_stage(b"0"))
    }
}

fn version_stage(part: &[u8]) -> i8 {
    if part[0].is_ascii_digit() {
        return 4;
    }
    [
        (&b"dev"[..], 0),
        (b"alpha", 1),
        (b"a", 1),
        (b"beta", 2),
        (b"b", 2),
        (b"RC", 3),
        (b"rc", 3),
        (b"pl", 5),
        (b"p", 5),
    ]
    .iter()
    .find(|(prefix, _)| part.starts_with(prefix))
    .map_or(-1, |(_, rank)| *rank)
}

struct VersionParts<'a>(&'a [u8]);

impl<'a> Iterator for VersionParts<'a> {
    type Item = &'a [u8];

    fn next(&mut self) -> Option<Self::Item> {
        let start = self.0.iter().position(u8::is_ascii_alphanumeric)?;
        let part = &self.0[start..];
        let digit = part[0].is_ascii_digit();
        let end = part
            .iter()
            .position(|byte| !byte.is_ascii_alphanumeric() || byte.is_ascii_digit() != digit)
            .unwrap_or(part.len());
        self.0 = &part[end..];
        Some(&part[..end])
    }
}
