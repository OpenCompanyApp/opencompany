//! PHP float formatting: `zend_gcvt`.
//!
//! PHP prints floats through David Gay's `dtoa` and its own `zend_gcvt`
//! formatter, and both differ from Rust's `Display`: integral floats above
//! 10^17 switch to `1.0e+18`, small ones to `1.0e-5`, and the `(string)` cast
//! keeps 14 significant digits. The bytes matter twice: `json_encode` output
//! is hashed into cache keys and is what a provider receives, and the same
//! formatter prints scores in the JSON an agent reads.

use std::fmt::Write as _;

/// Longest digit string Rust formats in scientific notation with an explicit
/// precision; anything wider is a bug in the caller.
const MAX_DIGITS: usize = 1100;

/// `json_encode` of a float, with PHP's default `serialize_precision = -1`:
/// the shortest digits that round-trip, `1.0` printed as `1`.
pub fn json_float(value: f64) -> String {
    zend_gcvt(value, -1, 'e')
}

/// PHP's `(string) $float` with the default `precision = 14`.
pub fn float_to_string(value: f64) -> String {
    zend_gcvt(value, 14, 'E')
}

/// PHP's `zend_gcvt`: `ndigit` significant digits in fixed notation, or
/// scientific notation with `exponent` as the marker when the point sits
/// outside `-3..=ndigit`. A negative `ndigit` selects the shortest digit
/// string that round-trips and a fixed-notation window of `0..=17`.
pub fn zend_gcvt(value: f64, ndigit: i32, exponent: char) -> String {
    // zend_dtoa reports infinity and NaN as a decimal point of 9999.
    if value.is_nan() {
        return "NAN".to_owned();
    }
    if value.is_infinite() {
        return if value < 0.0 { "-INF" } else { "INF" }.to_owned();
    }

    let shortest = ndigit < 0;
    let precision = if shortest { 17 } else { ndigit.max(1) };
    let (digits, point) = digit_string(
        value.abs(),
        precision.min(MAX_DIGITS as i32) as usize,
        shortest,
    );

    let mut out = String::new();
    if value.is_sign_negative() {
        out.push('-');
    }

    // Invariant: the notation choice is zend_gcvt's, not Rust's; the cut-offs
    // below are what PHP's test suite (and the recorded vectors) pin.
    if (point >= 0 && point > precision) || point < -3 {
        // Exponential format: d.ddd, a lone digit gains ".0", then e±N without padding.
        let sci = point - 1;
        let mut mantissa = String::new();
        let _ = write!(mantissa, "{}.", &digits[..1]);
        if digits.len() == 1 {
            mantissa.push('0');
        } else {
            mantissa.push_str(&digits[1..]);
        }
        let _ = write!(
            out,
            "{}{}{}{}",
            mantissa,
            exponent,
            if sci < 0 { '-' } else { '+' },
            sci.unsigned_abs()
        );
    } else if point < 0 {
        // 0.000ddd.
        out.push_str("0.");
        for _ in 0..-point {
            out.push('0');
        }
        out.push_str(&digits);
    } else {
        // Standard format: the integer part, padded when the digits run out, then
        // the fraction. A value below one needs the leading zero written by hand.
        for index in 0..point as usize {
            out.push(digits.as_bytes().get(index).map_or(b'0', |byte| *byte) as char);
        }
        if (digits.len() as i64) > point as i64 {
            if point == 0 {
                out.push('0');
            }
            out.push('.');
            out.push_str(&digits[point as usize..]);
        }
    }

    out
}

/// The significant digits of `value.abs()` without a point, and the position
/// of the decimal point relative to their start (`1` for `12.3`, `-1` for `0.012`).
fn digit_string(value: f64, digits: usize, shortest: bool) -> (String, i32) {
    let scientific = if shortest {
        format!("{value:e}")
    } else {
        format!("{value:.*e}", digits - 1)
    };

    let (mantissa, exponent) = scientific.split_once('e').unwrap_or((&scientific, "0"));
    let point = exponent.parse::<i32>().unwrap_or(0) + 1;

    let mut mantissa: String = mantissa.chars().filter(|c| *c != '.').collect();
    if !shortest {
        // dtoa drops trailing zeros in fixed-digit mode.
        while mantissa.len() > 1 && mantissa.ends_with('0') {
            mantissa.pop();
        }
    }
    mantissa.truncate(MAX_DIGITS);

    (mantissa, point)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every vector is a line PHP printed with `(string)` and `json_encode`.
    #[test]
    fn notation_switches_where_php_does() {
        assert_eq!(json_float(1.0), "1");
        assert_eq!(json_float(-0.0), "-0");
        assert_eq!(json_float(1e16), "10000000000000000");
        assert_eq!(json_float(1e17), "1.0e+17");
        assert_eq!(json_float(1e-4), "0.0001");
        assert_eq!(json_float(1e-5), "1.0e-5");
        assert_eq!(json_float(5e-324), "5.0e-324");
        assert_eq!(json_float(0.30000000000000004), "0.30000000000000004");
        assert_eq!(float_to_string(123_456_789.123_456_79), "123456789.12346");
        assert_eq!(float_to_string(1e14), "1.0E+14");
        assert_eq!(
            float_to_string(0.0001234567890123456),
            "0.00012345678901235"
        );
        assert_eq!(float_to_string(1.0000000000000002), "1");
    }
}
