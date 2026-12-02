//! Stable workspace log positions, with namespace isolation across log generations.

use std::{fmt, str::FromStr};

use schemars::JsonSchema;
use serde::{Deserialize, Deserializer, Serialize, Serializer, de};

/// Opaque log cursor. Order is meaningful only within one namespace.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct Cursor {
    namespace: [u8; 16],
    position: u64,
}

/// A token failed the canonical v1 cursor grammar.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct InvalidCursor;

impl fmt::Display for InvalidCursor {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("invalid v1 log cursor")
    }
}

impl std::error::Error for InvalidCursor {}

impl Cursor {
    /// Build a token from the gateway's persisted log namespace and committed position.
    pub const fn new(namespace: [u8; 16], position: u64) -> Self {
        Self {
            namespace,
            position,
        }
    }

    /// The namespace the gateway must compare with the current workspace log.
    pub const fn namespace(self) -> [u8; 16] {
        self.namespace
    }

    /// The position used by the gateway after scope and retention checks.
    pub const fn position(self) -> u64 {
        self.position
    }
}

impl fmt::Display for Cursor {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("v1.")?;
        for byte in self.namespace {
            write!(formatter, "{byte:02x}")?;
        }
        write!(formatter, ".{:016x}", self.position)
    }
}

impl FromStr for Cursor {
    type Err = InvalidCursor;

    fn from_str(token: &str) -> Result<Self, Self::Err> {
        let (namespace, position) = token
            .strip_prefix("v1.")
            .and_then(|value| value.split_once('.'))
            .ok_or(InvalidCursor)?;
        let is_hex = |byte: u8| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte);
        // Verify ASCII and lengths before slicing into hex pairs.
        if namespace.len() != 32
            || position.len() != 16
            || !namespace.bytes().chain(position.bytes()).all(is_hex)
        {
            return Err(InvalidCursor);
        }
        let mut bytes = [0; 16];
        for (index, byte) in bytes.iter_mut().enumerate() {
            *byte = u8::from_str_radix(&namespace[index * 2..index * 2 + 2], 16)
                .map_err(|_| InvalidCursor)?;
        }
        let position = u64::from_str_radix(position, 16).map_err(|_| InvalidCursor)?;
        Ok(Self::new(bytes, position))
    }
}

impl Serialize for Cursor {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for Cursor {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        String::deserialize(deserializer)?
            .parse()
            .map_err(de::Error::custom)
    }
}

impl JsonSchema for Cursor {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "Cursor".into()
    }

    fn json_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
        schemars::json_schema!({
            "type": "string",
            "pattern": "^v1\\.[0-9a-f]{32}\\.[0-9a-f]{16}$",
            "minLength": 52,
            "maxLength": 52,
            "description": "Opaque position in a workspace log generation."
        })
    }
}
