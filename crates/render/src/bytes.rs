//! Byte buffers that cross the serialisation boundary as base64.

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use serde::{Deserialize, Deserializer, Serialize, Serializer, de};

/// A byte buffer.
///
/// Images and rendered files are binary, while every request and result is a
/// plain value that may be sent to the render child as JSON. `Bytes` therefore
/// serialises as one base64 string (RFC 4648, with padding) instead of an array
/// of numbers, and deserialisation rejects anything that is not valid base64.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub struct Bytes(pub Vec<u8>);

impl Bytes {
    /// Wrap a byte vector.
    pub fn new(bytes: Vec<u8>) -> Self {
        Self(bytes)
    }

    /// The buffer as a slice.
    pub fn as_slice(&self) -> &[u8] {
        &self.0
    }

    /// Number of bytes in the buffer.
    pub fn len(&self) -> usize {
        self.0.len()
    }

    /// Whether the buffer is empty.
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Take ownership of the underlying vector.
    pub fn into_vec(self) -> Vec<u8> {
        self.0
    }
}

impl From<Vec<u8>> for Bytes {
    fn from(value: Vec<u8>) -> Self {
        Self(value)
    }
}

impl From<&[u8]> for Bytes {
    fn from(value: &[u8]) -> Self {
        Self(value.to_vec())
    }
}

impl From<Bytes> for Vec<u8> {
    fn from(value: Bytes) -> Self {
        value.0
    }
}

impl AsRef<[u8]> for Bytes {
    fn as_ref(&self) -> &[u8] {
        &self.0
    }
}

impl Serialize for Bytes {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&BASE64.encode(&self.0))
    }
}

impl<'de> Deserialize<'de> for Bytes {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Visitor;

        impl de::Visitor<'_> for Visitor {
            type Value = Bytes;

            fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                formatter.write_str("a base64 string")
            }

            fn visit_str<E: de::Error>(self, value: &str) -> Result<Bytes, E> {
                BASE64
                    .decode(value)
                    .map(Bytes)
                    .map_err(|err| E::custom(format!("invalid base64: {err}")))
            }
        }

        deserializer.deserialize_str(Visitor)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // The wire form is the padded standard alphabet, so other languages can
    // decode it with their ordinary base64 function.
    #[test]
    fn round_trips_through_the_standard_alphabet() {
        let bytes = Bytes::new(vec![0, 1, 2, 250, 251, 252, 253, 254, 255]);
        let json = serde_json::to_string(&bytes).unwrap();
        assert_eq!(json, "\"AAEC+vv8/f7/\"");
        assert_eq!(serde_json::from_str::<Bytes>(&json).unwrap(), bytes);
        assert_eq!(serde_json::to_string(&Bytes::default()).unwrap(), "\"\"");
    }

    #[test]
    fn rejects_text_that_is_not_base64() {
        assert!(serde_json::from_str::<Bytes>("\"not base64!\"").is_err());
        assert!(serde_json::from_str::<Bytes>("\"QQ==QQ==\"").is_err());
        assert!(serde_json::from_str::<Bytes>("12").is_err());
    }
}
