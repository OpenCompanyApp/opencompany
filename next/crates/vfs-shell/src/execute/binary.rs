//! Binary views and transcoding over full virtual input. Byte output can
//! travel through a pipe or redirect even when it cannot be displayed.

use super::{CommandContext, Result, Segment, filters, read::natural, registry};
use crate::{Options, ShellError};

pub(super) fn dispatch(cx: &mut CommandContext<'_, '_>) -> Result<Segment> {
    let args = registry::args(cx.name, cx.spec, cx.argv, cx.literal, cx.glob)?;
    let content = filters::input(cx, &args, 0)?;
    let stdout = match cx.name {
        "xxd" => xxd(cx, &args, &content)?,
        "strings" => strings(cx, &args, &content)?,
        _ => iconv(cx, &args, &content)?,
    };
    Ok(Segment {
        stdout,
        class: Some("read-transform"),
        ..Segment::default()
    })
}

/// Print offsets, grouped hex and printable ASCII, or reverse raw hex.
fn xxd(cx: &mut CommandContext<'_, '_>, args: &Options<'_>, content: &[u8]) -> Result<Vec<u8>> {
    let plain = args.has("-p");
    if args.has("-r") {
        if !plain {
            return Err(ShellError::unsupported(
                "xxd reverse mode supports only plain hex: xxd -r -p.",
            ));
        }
        let digits: Vec<_> = content
            .iter()
            .copied()
            .filter(u8::is_ascii_hexdigit)
            .collect();
        return hex::decode(digits)
            .map_err(|_| ShellError::invalid("xxd -r -p requires an even number of hex digits."));
    }
    let option = |key| natural(args, "xxd", key);
    let offset = option("-s")?.unwrap_or(0);
    let limit = option("-l")?.unwrap_or(usize::MAX);
    let slice = content.get(offset..).unwrap_or_default();
    let slice = &slice[..slice.len().min(limit)];
    let width = option("-c")?
        .unwrap_or(if plain { 30 } else { 16 })
        .clamp(1, 256);
    let group = option("-g")?.unwrap_or(2).clamp(1, width);
    let fields = width * 2 + width.div_ceil(group) - 1;
    let encode = |bytes: &[u8]| {
        if args.has("-u") {
            hex::encode_upper(bytes)
        } else {
            hex::encode(bytes)
        }
    };
    let mut out = Vec::new();
    for (index, line) in slice.chunks(width).enumerate() {
        cx.run.budget.check_time()?;
        if plain {
            out.extend(encode(line).bytes());
        } else {
            let at = offset + index * width;
            out.extend(format!("{at:08x}: ").bytes());
            let grouped = line.chunks(group).map(encode).collect::<Vec<_>>().join(" ");
            out.extend(format!("{grouped:<fields$}  ").bytes());
            out.extend(line.iter().map(|&byte| {
                if (b' '..=b'~').contains(&byte) {
                    byte
                } else {
                    b'.'
                }
            }));
        }
        out.push(b'\n');
        cx.run.check_pipe(out.len())?;
    }
    Ok(out)
}

/// Collect contiguous runs of printable ASCII, including horizontal tabs.
fn strings(cx: &mut CommandContext<'_, '_>, args: &Options<'_>, content: &[u8]) -> Result<Vec<u8>> {
    let minimum = natural(args, "strings", "-n")?.unwrap_or(4).max(1);
    let mut out = Vec::new();
    for run in content.split(|b| *b != b'\t' && !(b' '..=b'~').contains(b)) {
        if run.len() >= minimum {
            cx.run.budget.check_time()?;
            out.extend_from_slice(run);
            out.push(b'\n');
            cx.run.check_pipe(out.len())?;
        }
    }
    Ok(out)
}

/// The WHATWG encoding labels differ from iconv for ASCII and ISO-8859-1.
enum Encoding {
    Ascii,
    Latin1,
    Utf8,
    Utf16(bool),
    Other(&'static encoding_rs::Encoding),
}

impl Encoding {
    fn lookup(label: &str) -> Option<Self> {
        match label.to_ascii_uppercase().as_str() {
            "ASCII" | "US-ASCII" | "ANSI_X3.4-1968" => Some(Self::Ascii),
            "ISO-8859-1" | "ISO8859-1" | "LATIN1" | "LATIN-1" => Some(Self::Latin1),
            "UTF-8" | "UTF8" => Some(Self::Utf8),
            "UTF-16LE" => Some(Self::Utf16(true)),
            "UTF-16BE" => Some(Self::Utf16(false)),
            spelling => encoding_rs::Encoding::for_label_no_replacement(spelling.as_bytes())
                .map(Self::Other),
        }
    }

    /// Drop malformed sequences only when requested. Preserve valid U+FFFD.
    fn decode(&self, bytes: &[u8], ignore: bool) -> Option<String> {
        match self {
            Self::Ascii => (ignore || bytes.is_ascii()).then(|| {
                bytes
                    .iter()
                    .copied()
                    .filter(u8::is_ascii)
                    .map(char::from)
                    .collect()
            }),
            Self::Latin1 => Some(bytes.iter().copied().map(char::from).collect()),
            Self::Utf8 if ignore => Some(bytes.utf8_chunks().map(|chunk| chunk.valid()).collect()),
            Self::Utf8 => std::str::from_utf8(bytes).ok().map(str::to_owned),
            Self::Utf16(le) => {
                if !ignore && !bytes.len().is_multiple_of(2) {
                    return None;
                }
                let words = bytes.chunks_exact(2).map(|pair| {
                    let pair = [pair[0], pair[1]];
                    if *le {
                        u16::from_le_bytes(pair)
                    } else {
                        u16::from_be_bytes(pair)
                    }
                });
                char::decode_utf16(words)
                    .filter_map(|c| match c {
                        Err(_) if ignore => None,
                        decoded => Some(decoded.ok()),
                    })
                    .collect()
            }
            Self::Other(codec) => {
                let (decoded, had_errors) = codec.decode_without_bom_handling(bytes);
                if ignore && had_errors {
                    // Decode without replacement so actual replacement characters survive.
                    use encoding_rs::DecoderResult;
                    let mut decoder = codec.new_decoder_without_bom_handling();
                    let mut source = bytes;
                    let mut out = String::new();
                    loop {
                        out.reserve(decoder.max_utf8_buffer_length(source.len())?);
                        let (status, used) =
                            decoder.decode_to_string_without_replacement(source, &mut out, true);
                        source = &source[used..];
                        match status {
                            DecoderResult::InputEmpty => break Some(out),
                            DecoderResult::Malformed(..) => {}
                            DecoderResult::OutputFull => out.reserve(4),
                        }
                    }
                } else {
                    (!had_errors).then(|| decoded.into_owned())
                }
            }
        }
    }

    /// Encode exact output, omitting only unrepresentable characters in ignore mode.
    fn encode(&self, text: &str, ignore: bool) -> Option<Vec<u8>> {
        match self {
            Self::Utf8 => Some(text.as_bytes().to_vec()),
            Self::Utf16(le) => Some(
                text.encode_utf16()
                    .flat_map(|word| {
                        if *le {
                            word.to_le_bytes()
                        } else {
                            word.to_be_bytes()
                        }
                    })
                    .collect(),
            ),
            Self::Ascii | Self::Latin1 => {
                let max = if matches!(self, Self::Ascii) {
                    127
                } else {
                    255
                };
                text.chars()
                    .filter_map(|c| {
                        let value = u32::from(c);
                        if value <= max {
                            Some(Some(value as u8))
                        } else if ignore {
                            None
                        } else {
                            Some(None)
                        }
                    })
                    .collect()
            }
            Self::Other(codec) => {
                use encoding_rs::EncoderResult;
                let mut encoder = codec.new_encoder();
                let mut source = text;
                let mut out = Vec::new();
                loop {
                    out.reserve(
                        encoder.max_buffer_length_from_utf8_without_replacement(source.len())?,
                    );
                    let (status, used) =
                        encoder.encode_from_utf8_to_vec_without_replacement(source, &mut out, true);
                    source = &source[used..];
                    match status {
                        EncoderResult::InputEmpty => break Some(out),
                        EncoderResult::Unmappable(_) if ignore => {}
                        EncoderResult::Unmappable(_) => break None,
                        EncoderResult::OutputFull => out.reserve(16),
                    }
                }
            }
        }
    }
}

/// Convert the selected encodings without invoking a host program.
fn iconv(cx: &mut CommandContext<'_, '_>, args: &Options<'_>, content: &[u8]) -> Result<Vec<u8>> {
    let from = args.value("-f").unwrap_or("UTF-8");
    let to = args.value("-t").unwrap_or("UTF-8");
    let (target, suffix_ignore) = to
        .strip_suffix("//IGNORE")
        .map_or((to, false), |label| (label, true));
    let ignore = args.has("-c") || suffix_ignore;
    let display = if args.has("-c") {
        format!("{to}//IGNORE")
    } else {
        to.to_owned()
    };
    let invalid = || {
        ShellError::hint(
            format!("iconv could not convert the input from {from} to {display}."),
            "Pass -c to drop characters that cannot be converted.",
        )
    };
    let text = Encoding::lookup(from)
        .and_then(|encoding| encoding.decode(content, ignore))
        .ok_or_else(invalid)?;
    cx.run.budget.check_time()?;
    let out = Encoding::lookup(target)
        .and_then(|encoding| encoding.encode(&text, ignore))
        .ok_or_else(invalid)?;
    cx.run.check_pipe(out.len())?;
    Ok(out)
}
