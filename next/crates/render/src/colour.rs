//! sRGB colours as used in chart and SVG output.

use std::fmt;

use serde::{Deserialize, Deserializer, Serialize, Serializer, de};

/// An opaque sRGB colour.
///
/// On the wire it is `#rrggbb` (the `#` and letter case are optional), the one
/// colour notation that works in SVG, Excel and every chart library.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Colour {
    /// Red component, 0 to 255.
    pub r: u8,
    /// Green component, 0 to 255.
    pub g: u8,
    /// Blue component, 0 to 255.
    pub b: u8,
}

/// A string that is not a hex colour.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{0:?} is not a colour; write it as #rrggbb")]
pub struct InvalidColour(pub String);

impl Colour {
    /// Build a colour from its components.
    pub const fn rgb(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b }
    }

    /// Parse `#rrggbb`, `rrggbb`, `#rgb` or `rgb` (case-insensitive).
    pub fn parse(text: &str) -> Result<Self, InvalidColour> {
        let invalid = || InvalidColour(text.to_owned());
        let hex = text.strip_prefix('#').unwrap_or(text);
        let bytes = hex.as_bytes();
        // One hex digit is one half of a byte; `#rgb` doubles it (`#fff` is white).
        let digit = |byte: u8| u8::from_str_radix(&(byte as char).to_string(), 16).ok();
        let channel = |pair: &[u8]| {
            std::str::from_utf8(pair)
                .ok()
                .and_then(|pair| u8::from_str_radix(pair, 16).ok())
        };
        let rgb: [Option<u8>; 3] = match bytes {
            [r, g, b] => {
                [digit(*r), digit(*g), digit(*b)].map(|value| value.map(|value| value * 17))
            }
            [..] if bytes.len() == 6 => [
                channel(&bytes[0..2]),
                channel(&bytes[2..4]),
                channel(&bytes[4..6]),
            ],
            _ => [None, None, None],
        };
        match rgb {
            [Some(r), Some(g), Some(b)] => Ok(Self { r, g, b }),
            _ => Err(invalid()),
        }
    }

    /// The colour as `#rrggbb`.
    pub fn hex(&self) -> String {
        format!("#{:02x}{:02x}{:02x}", self.r, self.g, self.b)
    }
}

impl fmt::Display for Colour {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.hex())
    }
}

impl Serialize for Colour {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.hex())
    }
}

impl<'de> Deserialize<'de> for Colour {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer.deserialize_str(ColourVisitor)
    }
}

struct ColourVisitor;

impl de::Visitor<'_> for ColourVisitor {
    type Value = Colour;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("a colour as #rrggbb")
    }

    fn visit_str<E: de::Error>(self, value: &str) -> Result<Self::Value, E> {
        Colour::parse(value).map_err(E::custom)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Shorthand and missing-hash spellings are what agents write; named CSS
    // colours are refused because they would render differently across formats.
    #[test]
    fn parses_hex_spellings() {
        let expected = Colour::rgb(0x4e, 0x79, 0xa7);
        assert_eq!(Colour::parse("#4e79a7").unwrap(), expected);
        assert_eq!(Colour::parse("4E79A7").unwrap(), expected);
        assert_eq!(Colour::parse("#fff").unwrap(), Colour::rgb(255, 255, 255));
        assert_eq!(expected.to_string(), "#4e79a7");
        for text in ["red", "#ff", "#fffff", "#fffffg", "rgb(1,2,3)", ""] {
            assert!(Colour::parse(text).is_err(), "{text}");
        }
        assert_eq!(serde_json::to_string(&expected).unwrap(), "\"#4e79a7\"");
    }
}
