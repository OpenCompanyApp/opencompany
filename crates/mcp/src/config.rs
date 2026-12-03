//! Import of an MCP client configuration file.
//!
//! Every MCP client has its own JSON file with a list of servers, and they agree on
//! one shape: an object keyed by server name, under `mcpServers` (Claude Desktop,
//! Claude Code, Cursor, Windsurf, Cline) or `servers` (VS Code). This module reads
//! both keys and returns the entries as they were written, each with its name. It is
//! the PHP `McpConfigImporter`, whose output the vectors in `tests/conformance/mcp`
//! record.
//!
//! # What import does not do
//!
//! It does not connect, validate a URL, run anything, or decide what a server is.
//! That is deliberate: a configuration can name a **stdio** server (`command`,
//! `args`, `env`), and stdio servers never run in the application process. The
//! direction puts them on a connected host's local MCP bridge. An imported entry is
//! therefore data for the application to classify: [`ImportedServer::kind`] says
//! whether the entry names a URL or a command, and the application offers the
//! remote ones to add and the local ones to a host.
//!
//! Unknown members of an entry are kept, not dropped: the application decides what
//! it understands, and a member this crate has never heard of is not a reason to
//! lose a server's settings.
//!
//! # Malformed documents
//!
//! Like PHP, one bad entry fails the whole import with the entry's name, instead of
//! importing a subset silently. The errors are typed; PHP threw a `TypeError`.

use std::collections::BTreeMap;

use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::{Map, Value};

use crate::error::{ConfigError, Error};

/// The members a configuration uses for its server list, in the order they are
/// tried: `mcpServers` first, then `servers`.
pub const SERVER_KEYS: [&str; 2] = ["mcpServers", "servers"];

/// One server from an imported configuration.
///
/// It serialises the way PHP's importer produced an entry: `name` first, merged
/// with the entry's own members. Unknown members are kept.
#[derive(Debug, Clone, PartialEq)]
pub struct ImportedServer {
    /// The key the server was listed under, unless the entry carries its own `name`.
    pub name: String,
    /// The entry as it was written, `name` included. Unknown members are kept.
    pub config: Map<String, Value>,
}

impl Serialize for ImportedServer {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        // `config` already holds `name`, so the entry alone is the merged shape.
        self.config.serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for ImportedServer {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let config = Map::deserialize(deserializer)?;
        let name = config
            .get("name")
            .and_then(Value::as_str)
            .ok_or_else(|| serde::de::Error::missing_field("name"))?
            .to_owned();
        Ok(Self { name, config })
    }
}

/// What an imported entry says about reaching its server.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ServerKind {
    /// The entry names a URL: an HTTP (Streamable HTTP or legacy SSE) server.
    Remote,
    /// The entry names a command: a stdio server, which never runs in the
    /// application process.
    Local,
    /// The entry names neither.
    Unknown,
}

impl ImportedServer {
    /// Whether the entry names a URL or a command.
    pub fn kind(&self) -> ServerKind {
        if member_str(&self.config, "url").is_some() {
            ServerKind::Remote
        } else if member_str(&self.config, "command").is_some() {
            ServerKind::Local
        } else {
            ServerKind::Unknown
        }
    }

    /// The entry's `url` member, when it is a string.
    pub fn url(&self) -> Option<&str> {
        member_str(&self.config, "url")
    }

    /// The entry's `headers` member, when it is an object of strings.
    ///
    /// Header values are often credentials. The application sends them to the
    /// server; they do not belong in a log.
    pub fn headers(&self) -> Option<BTreeMap<String, String>> {
        let Value::Object(headers) = self.config.get("headers")? else {
            return None;
        };
        headers
            .iter()
            .map(|(name, value)| Some((name.clone(), value.as_str()?.to_owned())))
            .collect()
    }
}

fn member_str<'a>(config: &'a Map<String, Value>, member: &str) -> Option<&'a str> {
    config.get(member).and_then(Value::as_str)
}

/// Reads the server list out of a configuration document.
///
/// `mcpServers` is used when it is present and not `null`; otherwise `servers`;
/// otherwise the document lists no servers. An empty `mcpServers` does not fall
/// through to `servers`, exactly as PHP's `??` behaved. A server list that is a
/// JSON array is read the way PHP read it: every entry is named by its position.
///
/// # Errors
///
/// [`ConfigError::NotAnObject`] when the document is neither an object nor an
/// array, [`ConfigError::ServersNotAnObject`] when the server member is neither,
/// and [`ConfigError::EntryNotAnObject`] for an entry that is `null` or not an
/// object.
pub fn import(config: &Value) -> Result<Vec<ImportedServer>, Error> {
    // PHP cannot tell a list from a map: a JSON array has no `mcpServers` member,
    // so it is an empty document, as it was for `McpConfigImporter`.
    let empty_document = Map::new();
    let document = match config {
        Value::Object(document) => document,
        Value::Array(_) => &empty_document,
        _ => return Err(Error::InvalidConfig(ConfigError::NotAnObject)),
    };
    // The first member that is present and not `null`, as PHP's `??` chain chose.
    let list = SERVER_KEYS.into_iter().find_map(|key| {
        document
            .get(key)
            .filter(|value| !value.is_null())
            .map(|value| (key, value))
    });
    // A server list is an object keyed by name, or a list: PHP read a list's
    // indexes as its keys, so a listed server is named by its position.
    let entries: Vec<(String, &Value)> = match list {
        Some((_, Value::Object(servers))) => servers
            .iter()
            .map(|(key, value)| (key.clone(), value))
            .collect(),
        Some((_, Value::Array(items))) => items
            .iter()
            .enumerate()
            .map(|(index, value)| (index.to_string(), value))
            .collect(),
        Some((member, _)) => {
            return Err(Error::InvalidConfig(ConfigError::ServersNotAnObject {
                member: member.to_owned(),
            }));
        }
        None => Vec::new(),
    };
    let mut imported = Vec::with_capacity(entries.len());
    for (key, entry) in entries {
        let Value::Object(entry) = entry else {
            return Err(Error::InvalidConfig(ConfigError::EntryNotAnObject {
                entry: key,
            }));
        };
        // The entry's own `name` wins over its key, as `array_merge` let it.
        let mut config = entry.clone();
        let name = config
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or(key.as_str())
            .to_owned();
        config.insert("name".to_owned(), Value::String(name.clone()));
        imported.push(ImportedServer { name, config });
    }
    Ok(imported)
}

/// Reads the server list out of JSON text.
///
/// # Errors
///
/// [`ConfigError::NotAnObject`] when the text is not JSON, or is neither an
/// object nor an array, and what [`import`] reports.
pub fn import_str(text: &str) -> Result<Vec<ImportedServer>, Error> {
    let config: Value =
        serde_json::from_str(text).map_err(|_| Error::InvalidConfig(ConfigError::NotAnObject))?;
    import(&config)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn an_entry_tells_a_url_server_from_a_command_server() {
        let servers = import(&json!({"mcpServers": {
            "linear": {"type": "http", "url": "https://mcp.linear.app/mcp", "headers": {"Authorization": "Bearer x"}},
            "fs": {"command": "npx", "args": ["-y", "server"]},
            "odd": {"type": "sse"}
        }}))
        .expect("valid");

        assert_eq!(servers[0].kind(), ServerKind::Remote);
        assert_eq!(servers[0].url(), Some("https://mcp.linear.app/mcp"));
        assert_eq!(
            servers[0]
                .headers()
                .and_then(|headers| headers.get("Authorization").cloned()),
            Some("Bearer x".to_owned())
        );
        assert_eq!(servers[1].headers(), None);
        assert_eq!(servers[1].kind(), ServerKind::Local);
        assert_eq!(servers[1].url(), None);
        assert_eq!(servers[2].kind(), ServerKind::Unknown);
    }

    #[test]
    fn text_that_is_not_json_is_a_config_error() {
        assert_eq!(
            import_str("not json"),
            Err(Error::InvalidConfig(ConfigError::NotAnObject))
        );
        assert_eq!(import_str("[]"), Ok(Vec::new()));
        // A list has no `mcpServers` member, as in PHP.
        assert_eq!(import_str("[1]"), Ok(Vec::new()));
        assert_eq!(
            import_str("1"),
            Err(Error::InvalidConfig(ConfigError::NotAnObject))
        );
        assert_eq!(import_str("{}"), Ok(Vec::new()));
    }

    #[test]
    fn a_list_of_servers_names_each_by_its_position() {
        let servers = import(&json!({"mcpServers": [
            {"url": "https://zero.example/mcp"},
            {"url": "https://one.example/mcp"}
        ]}))
        .expect("valid");

        let names: Vec<&str> = servers.iter().map(|server| server.name.as_str()).collect();
        assert_eq!(names, ["0", "1"]);
    }
}
