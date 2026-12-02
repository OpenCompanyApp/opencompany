//! The transcript shape the context services work on.
//!
//! The retry services ([`crate::pruning`], [`crate::dedup`]) only inspect
//! tool result messages; every other message passes through untouched. The
//! application keeps those in its own representation `T`, so nothing here
//! depends on a provider SDK.
//!
//! Tool call arguments are JSON objects. Their key order is preserved, which
//! matters for signatures: PHP compares encoded arguments after sorting their
//! keys, but never sorts nested objects.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

/// One tool result inside a tool result message.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
pub struct ToolResult {
    /// Id of the tool call this answers.
    pub id: String,
    /// Tool slug.
    pub name: String,
    /// Arguments of the tool call. An empty object travels as `[]`, the way
    /// PHP encodes an empty array.
    #[serde(with = "php_arguments")]
    pub arguments: Map<String, Value>,
    /// What the tool returned: a string, or the decoded JSON of any other
    /// value. A string result is the PHP string; an array or object is the
    /// PHP array.
    pub result: Value,
    /// Id under which the full result was stored, when it was stored.
    #[serde(default)]
    pub result_id: Option<String>,
}

/// A message of a transcript.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
pub enum Message<T> {
    /// Tool results for earlier tool calls.
    #[serde(rename = "tool_results")]
    ToolResults(Vec<ToolResult>),
    /// Any other message, opaque to this crate.
    #[serde(rename = "other")]
    Other(T),
}

impl<T> Message<T> {
    /// The tool results of a tool result message.
    pub fn tool_results(&self) -> Option<&[ToolResult]> {
        match self {
            Self::ToolResults(results) => Some(results),
            Self::Other(_) => None,
        }
    }

    /// The tool results of a tool result message, mutably.
    pub fn tool_results_mut(&mut self) -> Option<&mut Vec<ToolResult>> {
        match self {
            Self::ToolResults(results) => Some(results),
            Self::Other(_) => None,
        }
    }
}

/// Tells the type (`"read"`, `"write"`, ...) of a tool by slug, as the
/// application's tool registry knows it. `None` means the slug is unknown.
///
/// Only read results are ever replaced or superseded: a write result is the
/// only record that a side effect already happened, and must survive a retry.
pub trait ToolTypes {
    /// The type of the tool with this slug.
    fn tool_type(&self, slug: &str) -> Option<&str>;
}

impl ToolTypes for std::collections::BTreeMap<String, String> {
    fn tool_type(&self, slug: &str) -> Option<&str> {
        self.get(slug).map(String::as_str)
    }
}

impl ToolTypes for serde_json::Map<String, Value> {
    fn tool_type(&self, slug: &str) -> Option<&str> {
        self.get(slug).and_then(Value::as_str)
    }
}

/// `true` when the registry says the tool is a read tool.
pub(crate) fn is_read(tools: &dyn ToolTypes, slug: &str) -> bool {
    tools.tool_type(slug) == Some("read")
}

/// PHP decodes a JSON object to an array and encodes an empty array as `[]`,
/// so an empty argument object is stored and read back as an empty list.
mod php_arguments {
    use serde::{Deserialize, Deserializer, Serialize, Serializer, de::Error};
    use serde_json::{Map, Value};

    /// Keeps the PHP checkpoint representation for empty arguments.
    pub fn serialize<S: Serializer>(
        arguments: &Map<String, Value>,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        if arguments.is_empty() {
            Value::Array(Vec::new()).serialize(serializer)
        } else {
            arguments.serialize(serializer)
        }
    }

    /// Reads argument objects and the legacy empty array representation.
    pub fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Map<String, Value>, D::Error> {
        // Deserializing Value directly also preserves serde_json's exact
        // number representation with arbitrary_precision enabled.
        match Value::deserialize(deserializer)? {
            Value::Object(arguments) => Ok(arguments),
            Value::Array(items) if items.is_empty() => Ok(Map::new()),
            _ => Err(D::Error::custom("tool call arguments must be an object")),
        }
    }
}
