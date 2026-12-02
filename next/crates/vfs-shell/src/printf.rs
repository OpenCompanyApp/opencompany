//! The shared bounded formatter returns raw bytes for pipes and redirections.

use crate::ShellError;
use std::borrow::Cow;

const MAX_FIELD: usize = 1_048_576;
const MAX_OUTPUT: usize = 4_194_304;

type Result<T> = std::result::Result<T, ShellError>;

/// Formats shell argv using the first word as the format.
/// Raw byte escapes are preserved for use by downstream virtual commands.
pub fn shell_printf(argv: &[String]) -> Result<Vec<u8>> {
    let (format, args) = argv.split_first().ok_or_else(|| {
        ShellError::hint("printf requires a format string.", r#"printf "%s\n" value"#)
    })?;
    let (format, _) = escapes(format.as_bytes(), false);
    let args: Vec<_> = args.iter().map(|arg| PrintfValue::Text(arg)).collect();
    render(&format, &args, true)
}

/// AWK values keep their type for conversions such as numeric %c.
#[derive(Clone, Copy)]
pub enum PrintfValue<'a> {
    /// String data from argv or an AWK expression.
    Text(&'a str),
    /// Integral AWK expression.
    Integer(i64),
    /// Floating point AWK expression.
    Float(f64),
}

/// Formats AWK values once. The AWK lexer has already resolved format escapes.
pub fn awk_printf(format: &[u8], args: &[PrintfValue<'_>]) -> Result<Vec<u8>> {
    render(format, args, false)
}

#[derive(Default, Clone, Copy)]
struct Fields<'a> {
    flags: &'a [u8],
    width: &'a [u8],
    precision: Option<&'a [u8]>,
    conversion: u8,
}

impl<'a> Fields<'a> {
    /// Recognize a supported spec at the current percent sign. Unsupported
    /// conversions remain literal text, including an incomplete final percent.
    fn scan(rest: &'a [u8]) -> Option<(Self, usize)> {
        let mut end = 1;
        let flags = take_while(rest, &mut end, |byte| b"-+ 0#'".contains(&byte));
        let width = field(rest, &mut end);
        let precision = (rest.get(end) == Some(&b'.')).then(|| {
            end += 1;
            field(rest, &mut end)
        });
        let conversion = *rest.get(end)?;
        b"diouxXeEfFgGcsbq%".contains(&conversion).then_some((
            Self {
                flags,
                width,
                precision,
                conversion,
            },
            end + 1,
        ))
    }

    /// Resolve dynamic values, enforcing width and precision before allocation.
    fn measure(self, args: &[PrintfValue<'_>], index: &mut usize) -> Result<Measure> {
        let mut left = self.flags.contains(&b'-');
        let width = if self.width.is_empty() {
            None
        } else if self.width == b"*" {
            let width = next_arg(args, index).integer();
            left |= width < 0;
            Some(check_field(&width.unsigned_abs().to_string(), "width")?)
        } else {
            Some(check_field(as_ascii(self.width), "width")?)
        };
        let precision = self
            .precision
            .map(|precision| {
                if precision == b"*" {
                    check_field(
                        &next_arg(args, index).integer().max(0).to_string(),
                        "precision",
                    )
                } else {
                    check_field(as_ascii(precision), "precision")
                }
            })
            .transpose()?;
        Ok(Measure {
            width: width.unwrap_or_default(),
            precision,
            left,
            zero: self.flags.contains(&b'0') && !left,
            sign: if self.flags.contains(&b'+') {
                "+"
            } else if self.flags.contains(&b' ') {
                " "
            } else {
                ""
            },
            alternate: self.flags.contains(&b'#'),
        })
    }
}

/// A checked conversion size and presentation flags.
struct Measure {
    width: usize,
    precision: Option<usize>,
    left: bool,
    zero: bool,
    sign: &'static str,
    alternate: bool,
}

impl Measure {
    fn pad(&self, mut text: Vec<u8>, zero: bool) -> Vec<u8> {
        let width = self
            .width
            .saturating_sub(String::from_utf8_lossy(&text).chars().count());
        if self.left {
            text.resize(text.len() + width, b' ');
            text
        } else {
            let mut out = vec![if zero { b'0' } else { b' ' }; width];
            out.extend(text);
            out
        }
    }

    fn signed(&self, negative: bool, digits: String, zero: bool) -> Vec<u8> {
        let sign = if negative { "-" } else { self.sign };
        let mut text = sign.as_bytes().to_vec();
        if zero {
            text.resize(
                self.width.saturating_sub(digits.len()).max(text.len()),
                b'0',
            );
        }
        text.extend(digits.into_bytes());
        self.pad(text, false)
    }

    /// Convert one directive. The boolean result indicates a %b stop escape.
    fn convert(&self, conv: u8, arg: PrintfValue<'_>, shell: bool) -> Result<(Vec<u8>, bool)> {
        let mut stopped = false;
        let text = match conv {
            b's' | b'c' => {
                let text = if conv == b'c' {
                    match arg {
                        PrintfValue::Text(text) => text.chars().next(),
                        other => u32::try_from(other.integer()).ok().and_then(char::from_u32),
                    }
                    .map_or_else(String::new, |ch| ch.to_string())
                    .into_bytes()
                } else {
                    arg.text()
                        .chars()
                        .take(self.precision.unwrap_or(usize::MAX))
                        .collect::<String>()
                        .into_bytes()
                };
                self.pad(text, false)
            }
            b'q' | b'b' => {
                let mut text = if conv == b'b' {
                    let (text, stop) = escapes(arg.text().as_bytes(), true);
                    stopped = stop;
                    text
                } else {
                    if !shell {
                        return Err(ShellError::hint(
                            "awk printf does not support %q.",
                            "Use %s.",
                        ));
                    }
                    quote(&arg.text())
                };
                if let Some(precision) = self.precision {
                    text.truncate(precision);
                }
                self.pad(text, false)
            }
            b'd' | b'i' | b'u' => {
                let value = arg.integer();
                let digits = pad_digits(value.unsigned_abs().to_string(), self.precision);
                self.signed(value < 0, digits, self.zero && self.precision.is_none())
            }
            b'o' | b'x' | b'X' => {
                let value = arg.integer() as u64;
                let (prefix, digits) = match conv {
                    b'o' => ("0", format!("{value:o}")),
                    b'x' => ("0x", format!("{value:x}")),
                    _ => ("0X", format!("{value:X}")),
                };
                let digits = pad_digits(digits, self.precision);
                let text = if self.alternate && value != 0 {
                    format!("{prefix}{digits}")
                } else {
                    digits
                };
                self.pad(text.into_bytes(), self.zero && self.precision.is_none())
            }
            _ => {
                let value = arg.number();
                let digits = float_body(
                    conv,
                    value.abs(),
                    self.precision.unwrap_or(6),
                    self.alternate,
                );
                self.signed(value < 0.0, digits, self.zero)
            }
        };
        Ok((text, stopped))
    }
}

impl PrintfValue<'_> {
    fn text(&self) -> Cow<'_, str> {
        match self {
            Self::Text(text) => Cow::Borrowed(text),
            Self::Integer(value) => Cow::Owned(value.to_string()),
            Self::Float(value) => Cow::Owned(value.to_string()),
        }
    }

    fn number(self) -> f64 {
        match self {
            Self::Text(text) => parse_number(text).number(),
            Self::Integer(value) => value as f64,
            Self::Float(value) => value,
        }
    }

    fn integer(self) -> i64 {
        match self {
            Self::Text(text) => parse_number(text).integer(),
            Self::Integer(value) => value,
            Self::Float(value) => {
                // PHP truncates the floating point value and wraps large
                // finite results modulo 2^64 on a 64-bit runtime.
                if !value.is_finite() {
                    return 0;
                }
                const U64_RANGE: f64 = 18_446_744_073_709_551_616.0;
                let wrapped = value.trunc() % U64_RANGE;
                if wrapped >= 0.0 {
                    wrapped as u64 as i64
                } else {
                    (wrapped.abs() as u64 as i64).wrapping_neg()
                }
            }
        }
    }
}

/// Preserve integer precision while accepting the same numeric prefix
/// grammar used when PHP printf receives strings.
fn parse_number(text: &str) -> PrintfValue<'static> {
    let text = text.trim_matches([' ', '\t', '\n', '\r', '\0', '\x0b']);
    let signless = text.trim_start_matches(['+', '-']);
    if let Some(hex) = signless
        .strip_prefix("0x")
        .or_else(|| signless.strip_prefix("0X"))
        && !hex.is_empty()
        && hex.bytes().all(|byte| byte.is_ascii_hexdigit())
    {
        let value = hex.bytes().fold(0_u64, |value, byte| {
            value.wrapping_mul(16).wrapping_add(u64::from(digit(byte)))
        }) as i64;
        return PrintfValue::Integer(if text.starts_with('-') {
            value.wrapping_neg()
        } else {
            value
        });
    }
    let bytes = text.as_bytes();
    let mut end = usize::from(
        bytes
            .first()
            .is_some_and(|byte| matches!(byte, b'+' | b'-')),
    );
    let front = take_while(bytes, &mut end, |byte| byte.is_ascii_digit()).len();
    let decimal = bytes.get(end) == Some(&b'.');
    let fraction = if decimal {
        end += 1;
        take_while(bytes, &mut end, |byte| byte.is_ascii_digit()).len()
    } else {
        0
    };
    if front + fraction == 0 {
        let character = if text.starts_with(['\'', '"']) {
            text.chars().nth(1)
        } else {
            None
        };
        return PrintfValue::Integer(character.map_or(0, |ch| i64::from(u32::from(ch))));
    }
    let mut exponent = false;
    if matches!(bytes.get(end), Some(b'e' | b'E')) {
        let mut following = end + 1;
        if matches!(bytes.get(following), Some(b'+' | b'-')) {
            following += 1;
        }
        if !take_while(bytes, &mut following, |byte| byte.is_ascii_digit()).is_empty() {
            exponent = true;
            end = following;
        }
    }
    let prefix = &text[..end];
    if decimal || exponent {
        PrintfValue::Float(prefix.parse().unwrap_or(0.0))
    } else {
        PrintfValue::Integer(prefix.parse().unwrap_or_else(|_| {
            if prefix.starts_with('-') {
                i64::MIN
            } else {
                i64::MAX
            }
        }))
    }
}

/// Render once for AWK, or consume all arguments by repeating shell formats.
/// The limit applies across all passes, including output discarded by callers.
fn render(format: &[u8], args: &[PrintfValue<'_>], shell: bool) -> Result<Vec<u8>> {
    let mut index = 0;
    let mut out = Vec::new();
    loop {
        let before = index;
        let mut position = 0;
        let mut consumed = 0;
        while let Some(percent) = format[position..].iter().position(|byte| *byte == b'%') {
            let start = position + percent;
            let Some((fields, length)) = Fields::scan(&format[start..]) else {
                position = start + 1;
                continue;
            };
            append(&mut out, &format[consumed..start])?;
            position = start + length;
            consumed = position;
            if fields.conversion == b'%' {
                append(&mut out, b"%")?;
                continue;
            }
            let measure = fields.measure(args, &mut index)?;
            let (part, stop) =
                measure.convert(fields.conversion, next_arg(args, &mut index), shell)?;
            append(&mut out, &part)?;
            if stop {
                return Ok(out);
            }
        }
        append(&mut out, &format[consumed..])?;
        if !shell || index == before || index >= args.len() {
            return Ok(out);
        }
    }
}

/// Decode the shell's backslash escapes. %b and echo may stop at a \c;
/// a format string itself preserves that escape as literal text.
pub(crate) fn escapes(text: &[u8], argument: bool) -> (Vec<u8>, bool) {
    let mut output = Vec::with_capacity(text.len());
    let mut index = 0;
    while let Some(&byte) = text.get(index) {
        index += 1;
        if byte != b'\\' {
            output.push(byte);
            continue;
        }
        let Some(&escaped) = text.get(index) else {
            output.push(byte);
            break;
        };
        index += 1;
        match escaped {
            b'n' => output.push(b'\n'),
            b't' => output.push(b'\t'),
            b'r' => output.push(b'\r'),
            b'a' => output.push(7),
            b'b' => output.push(8),
            b'f' => output.push(12),
            b'v' => output.push(11),
            b'e' => output.push(27),
            b'\\' | b'"' | b'\'' => output.push(escaped),
            b'c' if argument => return (output, true),
            b'x' => {
                let mut end = index;
                let available = &text[..text.len().min(index + 2)];
                let digits = take_while(available, &mut end, |byte| byte.is_ascii_hexdigit());
                if digits.is_empty() {
                    output.extend(b"\\x");
                } else {
                    output.push(digits.iter().fold(0_u8, |n, &ch| (n << 4) + digit(ch)));
                    index = end;
                }
            }
            b'0'..=b'7' => {
                let extra = if escaped == b'0' && argument { 3 } else { 2 };
                let available = &text[..text.len().min(index + extra)];
                let digits = take_while(available, &mut index, |byte| matches!(byte, b'0'..=b'7'));
                output.push(
                    digits
                        .iter()
                        .fold(digit(escaped), |n, &ch| (n << 3) + digit(ch)),
                );
            }
            _ => output.extend([byte, escaped]),
        }
    }
    (output, false)
}

/// Quote a word using escapes understood by the VFS lexer.
fn quote(text: &str) -> Vec<u8> {
    if text.is_empty() {
        return b"''".to_vec();
    }
    if text.bytes().any(|byte| byte < 32 || byte == 127) {
        return format!("'{}'", text.replace('\'', "'\\''")).into_bytes();
    }
    let mut escaped = Vec::with_capacity(text.len());
    for byte in text.bytes() {
        if byte.is_ascii() && !byte.is_ascii_alphanumeric() && !b"_./:@%+=,-".contains(&byte) {
            escaped.push(b'\\');
        }
        escaped.push(byte);
    }
    escaped
}

fn next_arg<'a>(args: &[PrintfValue<'a>], index: &mut usize) -> PrintfValue<'a> {
    let arg = args.get(*index).copied().unwrap_or(PrintfValue::Text(""));
    *index += 1;
    arg
}

fn digit(byte: u8) -> u8 {
    if byte.is_ascii_digit() {
        byte - b'0'
    } else {
        byte.to_ascii_lowercase() - b'a' + 10
    }
}

fn as_ascii(bytes: &[u8]) -> &str {
    // All field spans were restricted to ASCII digits by the scanner.
    std::str::from_utf8(bytes).unwrap_or_default()
}

fn field<'a>(text: &'a [u8], at: &mut usize) -> &'a [u8] {
    if text.get(*at) == Some(&b'*') {
        *at += 1;
        return b"*";
    }
    take_while(text, at, |byte| byte.is_ascii_digit())
}

fn take_while<'a>(text: &'a [u8], at: &mut usize, predicate: impl Fn(u8) -> bool) -> &'a [u8] {
    let start = *at;
    while text.get(*at).is_some_and(|&byte| predicate(byte)) {
        *at += 1;
    }
    &text[start..*at]
}

fn check_field(text: &str, name: &str) -> Result<usize> {
    let value = text.parse::<usize>().unwrap_or(MAX_FIELD + 1);
    if text.is_empty() {
        return Ok(0);
    }
    if text.len() > 7 || value > MAX_FIELD {
        return Err(ShellError::hint(
            format!("printf {name} {text} exceeds the maximum of {MAX_FIELD}."),
            "Use a smaller field width or precision.",
        ));
    }
    Ok(value)
}

fn append(out: &mut Vec<u8>, part: &[u8]) -> Result<()> {
    if part.len() > MAX_OUTPUT.saturating_sub(out.len()) {
        return Err(ShellError::hint(
            format!("printf output exceeds {MAX_OUTPUT} bytes."),
            "Use smaller widths or fewer arguments.",
        ));
    }
    out.extend_from_slice(part);
    Ok(())
}

fn pad_digits(digits: String, precision: Option<usize>) -> String {
    let zeros = "0".repeat(precision.unwrap_or(0).saturating_sub(digits.len()));
    zeros + &digits
}

/// PHP number_format uses half-up decimal rounding. Round the shortest
/// decimal representation before padding large precisions.
fn fixed(value: f64, precision: usize) -> String {
    let text = value.to_string();
    let (whole, fraction) = text.split_once('.').unwrap_or((&text, ""));
    let keep = precision.min(fraction.len());
    let mut digits = Vec::from(whole.as_bytes());
    digits.extend_from_slice(&fraction.as_bytes()[..keep]);
    if fraction
        .as_bytes()
        .get(keep)
        .is_some_and(|byte| *byte >= b'5')
    {
        let mut carry = true;
        for digit in digits.iter_mut().rev() {
            if *digit != b'9' {
                *digit += 1;
                carry = false;
                break;
            }
            *digit = b'0';
        }
        if carry {
            digits.insert(0, b'1');
        }
    }
    let mut rounded = String::from_utf8(digits).unwrap_or_default();
    if precision > 0 {
        rounded.insert(rounded.len() - keep, '.');
        rounded.extend(std::iter::repeat_n('0', precision - keep));
    }
    rounded
}

/// Convert e/E and g/G with an explicit exponent sign and at least two digits.
fn floating_exponent(value: f64, precision: usize, upper: bool, trim: bool) -> (String, i32) {
    let raw = format!("{value:.precision$e}");
    let (mantissa, exponent) = raw.split_once('e').unwrap_or((&raw, "0"));
    let exponent = exponent.parse::<i32>().unwrap_or(0);
    let mantissa = if trim {
        mantissa.trim_end_matches('0').trim_end_matches('.')
    } else {
        mantissa
    };
    let letter = if upper { 'E' } else { 'e' };
    (format!("{mantissa}{letter}{exponent:+03}"), exponent)
}

fn float_body(conv: u8, value: f64, precision: usize, alternate: bool) -> String {
    let upper = conv.is_ascii_uppercase();
    if !value.is_finite() {
        let special = if value.is_nan() { "nan" } else { "inf" };
        return if upper {
            special.to_uppercase()
        } else {
            special.to_owned()
        };
    }
    match conv.to_ascii_lowercase() {
        b'f' => fixed(value, precision),
        b'e' => floating_exponent(value, precision, upper, false).0,
        _ => {
            let fraction = precision.max(1) - 1;
            let (scientific, exponent) = floating_exponent(value, fraction, upper, !alternate);
            if exponent < -4 || exponent > fraction as i32 {
                return scientific;
            }
            let fixed = fixed(value, fraction.saturating_add_signed(-(exponent as isize)));
            if !alternate && fixed.contains('.') {
                fixed.trim_end_matches('0').trim_end_matches('.').to_owned()
            } else {
                fixed
            }
        }
    }
}
