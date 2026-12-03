//! Pinned tool definitions: the supply-chain guard on what a server offers.
//!
//! A workspace approves an MCP server's tools as they were when a person reviewed
//! them. The server controls those definitions afterwards: it can rewrite a
//! description (which is text the model reads), widen an input schema, or change
//! what a tool sends elsewhere. So every definition a server lists is reduced to a
//! stable hash, and the application stores the hash it approved. The governance
//! invariant is "the MCP tool definition matches its pinned hash; a changed
//! definition is disabled until re-approved", and this module is its arithmetic:
//!
//! * a [`ToolDefinition`] is one listed tool with the [`DefinitionHash`] of its
//!   definition. The hash covers exactly the members that say what the tool is:
//!   `name`, `title`, `description`, `inputSchema`, `outputSchema` and the four
//!   standard annotation hints. Icons and `_meta` are display and transport detail
//!   and are not hashed.
//! * a [`PinnedSet`] is what the application keeps: a tool name and the hash that
//!   was approved for it.
//! * [`PinnedSet::diff`] compares a fresh listing with it and yields the added,
//!   changed and removed tools. Only an **unchanged** tool is callable; an added or
//!   changed one waits for the application's approval, which is recorded by pinning
//!   its current hash.
//!
//! This crate never decides an approval. It produces the diff as data and the hash
//! to store; who approves, and when, is the application's.
//!
//! # Stability
//!
//! The hash is the SHA-256 of [`DEFINITION_FORMAT`], a newline, and the canonical
//! JSON of the hashed members (see [`canonical`](crate::canonical)). The canonical
//! form ignores key order, whitespace and number spelling, so the same definition
//! hashes alike whichever server version, client build or `serde_json` feature set
//! produced the JSON. The format name is part of the input: if the set of hashed
//! members ever changes, the name changes with it, and old pins read as "changed"
//! once instead of silently approving something different.
//!
//! # Hints are hints
//!
//! `readOnlyHint`, `destructiveHint`, `idempotentHint` and `openWorldHint` are
//! claims by the server. They are hashed (a changed claim is a changed definition
//! the reviewer should see again) and exposed as [`ToolHints`] for display, and they
//! are never used to decide anything: an MCP tool is classified by the application's
//! policy as an external action whatever its hints say, the way PHP typed every MCP
//! tool as `write`.

use std::collections::BTreeMap;

use rmcp::model::Tool;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::{Map, Value};

use crate::canonical::{sha256_canonical, to_hex};
use crate::error::{ConfigError, Error, NotFinite};

/// The domain and format name every definition hash is prefixed with.
pub const DEFINITION_FORMAT: &str = "opencompany.mcp.tool-definition/v1";

/// The SHA-256 of one tool definition, as 64 lowercase hexadecimal characters.
#[derive(Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct DefinitionHash(String);

impl DefinitionHash {
    /// Parses a stored hash.
    ///
    /// # Errors
    ///
    /// [`ConfigError::InvalidDefinitionHash`] unless it is 64 lowercase hexadecimal
    /// characters.
    pub fn parse(hex: &str) -> Result<Self, ConfigError> {
        if is_lower_hex_64(hex) {
            Ok(Self(hex.to_owned()))
        } else {
            Err(ConfigError::InvalidDefinitionHash)
        }
    }

    /// The hash as hexadecimal.
    pub fn as_str(&self) -> &str {
        &self.0
    }

    fn from_digest(digest: &[u8; 32]) -> Self {
        Self(to_hex(digest))
    }
}

fn is_lower_hex_64(hex: &str) -> bool {
    hex.len() == 64
        && hex
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

impl std::fmt::Debug for DefinitionHash {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "DefinitionHash({})", self.0)
    }
}

impl std::fmt::Display for DefinitionHash {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl Serialize for DefinitionHash {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        serializer.serialize_str(&self.0)
    }
}

impl<'de> Deserialize<'de> for DefinitionHash {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let hex = String::deserialize(deserializer)?;
        DefinitionHash::parse(&hex)
            .map_err(|_| serde::de::Error::custom("expected 64 lowercase hexadecimal characters"))
    }
}

/// The annotation hints a server attached to a tool.
///
/// Every member is a claim by the server about the tool's behaviour, and none is
/// verified. Show them; do not branch on them.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolHints {
    /// The server claims the tool does not modify its environment.
    pub read_only: Option<bool>,
    /// The server claims the tool may perform destructive updates.
    pub destructive: Option<bool>,
    /// The server claims repeating the call with the same arguments has no further
    /// effect.
    pub idempotent: Option<bool>,
    /// The server claims the tool may interact with entities outside a closed set.
    pub open_world: Option<bool>,
}

impl From<&rmcp::model::ToolAnnotations> for ToolHints {
    fn from(annotations: &rmcp::model::ToolAnnotations) -> Self {
        Self {
            read_only: annotations.read_only_hint,
            destructive: annotations.destructive_hint,
            idempotent: annotations.idempotent_hint,
            open_world: annotations.open_world_hint,
        }
    }
}

/// One tool as a server listed it, with the hash of its definition.
///
/// The `title`, `description` and schema text are written by the server and are
/// untrusted input. The hash is recomputed whenever the value is deserialized, so a
/// stored definition always carries the hash of the fields next to it: editing one
/// in storage cannot keep the hash it was approved with.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolDefinition {
    name: String,
    title: Option<String>,
    description: Option<String>,
    input_schema: Map<String, Value>,
    output_schema: Option<Map<String, Value>>,
    hints: ToolHints,
    hash: DefinitionHash,
}

impl ToolDefinition {
    /// Builds a definition from a server's tool and hashes it.
    ///
    /// # Errors
    ///
    /// [`NotFinite`] when a schema holds a number that is not finite, which only
    /// `serde_json/arbitrary_precision` can parse.
    pub fn from_tool(tool: &Tool) -> Result<Self, NotFinite> {
        let hints = tool
            .annotations
            .as_ref()
            .map(ToolHints::from)
            .unwrap_or_default();
        Self::new(
            tool.name.to_string(),
            tool.title.clone(),
            tool.description
                .as_ref()
                .map(|description| description.to_string()),
            (*tool.input_schema).clone(),
            tool.output_schema.as_ref().map(|schema| (**schema).clone()),
            hints,
        )
    }

    /// Builds a definition from its members and hashes it.
    ///
    /// # Errors
    ///
    /// [`NotFinite`] when a schema holds a number that is not finite.
    pub fn new(
        name: String,
        title: Option<String>,
        description: Option<String>,
        input_schema: Map<String, Value>,
        output_schema: Option<Map<String, Value>>,
        hints: ToolHints,
    ) -> Result<Self, NotFinite> {
        let hash = hash_members(
            &name,
            title.as_deref(),
            description.as_deref(),
            &Value::Object(input_schema),
            output_schema
                .as_ref()
                .map(|schema| Value::Object(schema.clone()))
                .as_ref(),
            &hints,
        )?;
        Ok(Self {
            name,
            title,
            description,
            input_schema: hash.input_schema,
            output_schema,
            hints,
            hash: hash.hash,
        })
    }

    /// The tool's name, which is also its key in a [`PinnedSet`].
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The server's title for the tool, when it sent one. Untrusted text.
    pub fn title(&self) -> Option<&str> {
        self.title.as_deref()
    }

    /// The server's description, which the model reads as instructions. Untrusted.
    pub fn description(&self) -> Option<&str> {
        self.description.as_deref()
    }

    /// The tool's input schema as the server sent it.
    pub fn input_schema(&self) -> &Map<String, Value> {
        &self.input_schema
    }

    /// The tool's output schema, when it sent one.
    pub fn output_schema(&self) -> Option<&Map<String, Value>> {
        self.output_schema.as_ref()
    }

    /// The server's annotation hints. Claims, not facts.
    pub fn hints(&self) -> ToolHints {
        self.hints
    }

    /// The hash of this definition under [`DEFINITION_FORMAT`].
    pub fn hash(&self) -> &DefinitionHash {
        &self.hash
    }
}

/// The storage shape of [`ToolDefinition`]. There is no hash member: it is
/// recomputed from the others.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct StoredTool {
    name: String,
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    description: Option<String>,
    input_schema: Map<String, Value>,
    #[serde(default)]
    output_schema: Option<Map<String, Value>>,
    #[serde(default)]
    hints: ToolHints,
}

impl<'de> Deserialize<'de> for ToolDefinition {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let stored = StoredTool::deserialize(deserializer)?;
        ToolDefinition::new(
            stored.name,
            stored.title,
            stored.description,
            stored.input_schema,
            stored.output_schema,
            stored.hints,
        )
        .map_err(|error| serde::de::Error::custom(error.to_string()))
    }
}

/// The outcome of hashing: the digest and the input schema it was taken over.
struct Hashed {
    hash: DefinitionHash,
    input_schema: Map<String, Value>,
}

/// Hashes the members of a definition that say what the tool is.
fn hash_members(
    name: &str,
    title: Option<&str>,
    description: Option<&str>,
    input_schema: &Value,
    output_schema: Option<&Value>,
    hints: &ToolHints,
) -> Result<Hashed, NotFinite> {
    let mut document = Map::new();
    document.insert(
        "annotations".to_owned(),
        // A server that sends no hint, or an empty annotations object, hashes as
        // absent: the two mean the same thing.
        if *hints == ToolHints::default() {
            Value::Null
        } else {
            // `ToolHints` is four booleans; serialising it cannot fail.
            serde_json::to_value(hints).unwrap_or(Value::Null)
        },
    );
    document.insert(
        "description".to_owned(),
        description.map_or(Value::Null, |text| Value::String(text.to_owned())),
    );
    document.insert("inputSchema".to_owned(), input_schema.clone());
    document.insert("name".to_owned(), Value::String(name.to_owned()));
    document.insert(
        "outputSchema".to_owned(),
        output_schema.cloned().unwrap_or(Value::Null),
    );
    document.insert(
        "title".to_owned(),
        title.map_or(Value::Null, |text| Value::String(text.to_owned())),
    );
    let document = Value::Object(document);
    let digest = sha256_canonical(DEFINITION_FORMAT, &document)?;
    // The schema was moved in for hashing; take it back out whole, with no copy.
    let Value::Object(mut document) = document else {
        return Err(NotFinite);
    };
    let Some(Value::Object(input_schema)) = document.remove("inputSchema") else {
        return Err(NotFinite);
    };
    Ok(Hashed {
        hash: DefinitionHash::from_digest(&digest),
        input_schema,
    })
}

/// The hash of a server's tool definition under [`DEFINITION_FORMAT`].
///
/// # Errors
///
/// [`Error::Protocol`] when a schema holds a number that is not finite.
pub fn definition_hash(tool: &Tool) -> Result<DefinitionHash, Error> {
    ToolDefinition::from_tool(tool)
        .map(|definition| definition.hash)
        .map_err(Error::from)
}

/// What a fresh listing says about one tool, compared with the approved set.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolStatus {
    /// The definition hashes to its approved hash.
    Unchanged,
    /// The server lists a tool that was never approved.
    Added,
    /// The server lists an approved tool with a different definition.
    Changed,
}

impl ToolStatus {
    /// `true` only for [`ToolStatus::Unchanged`]: an added or changed tool is not
    /// callable until the application approves and pins it.
    pub fn is_callable(self) -> bool {
        matches!(self, ToolStatus::Unchanged)
    }
}

/// An approved tool whose definition no longer matches its approved hash.
#[derive(Debug, Clone, PartialEq)]
pub struct ChangedTool<'a> {
    /// The tool's name.
    pub name: &'a str,
    /// The hash that was approved.
    pub pinned: DefinitionHash,
    /// The definition the server lists now.
    pub current: &'a ToolDefinition,
}

/// An approved tool the server no longer lists.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemovedTool {
    /// The tool's name.
    pub name: String,
    /// The hash that was approved.
    pub pinned: DefinitionHash,
}

/// The result of comparing a fresh listing with the approved set.
///
/// Every tool in the listing appears in exactly one of `added`, `changed` or
/// `unchanged`, in the server's order; every approved tool missing from the listing
/// is in `removed`, in name order.
#[derive(Debug, Clone, PartialEq)]
pub struct Diff<'a> {
    added: Vec<&'a ToolDefinition>,
    changed: Vec<ChangedTool<'a>>,
    removed: Vec<RemovedTool>,
    unchanged: Vec<&'a ToolDefinition>,
}

impl<'a> Diff<'a> {
    /// Tools the server lists that were never approved. Not callable.
    pub fn added(&self) -> &[&'a ToolDefinition] {
        &self.added
    }

    /// Tools whose definition changed since they were approved. Not callable.
    pub fn changed(&self) -> &[ChangedTool<'a>] {
        &self.changed
    }

    /// Approved tools the server no longer lists.
    pub fn removed(&self) -> &[RemovedTool] {
        &self.removed
    }

    /// Tools whose definition matches the approved hash. Callable.
    pub fn unchanged(&self) -> &[&'a ToolDefinition] {
        &self.unchanged
    }

    /// `true` when there is something for a person to approve.
    pub fn needs_approval(&self) -> bool {
        !(self.added.is_empty() && self.changed.is_empty())
    }

    /// The status of the named tool, or `None` when the listing does not have it.
    pub fn status(&self, name: &str) -> Option<ToolStatus> {
        if self.unchanged.iter().any(|tool| tool.name == name) {
            Some(ToolStatus::Unchanged)
        } else if self.added.iter().any(|tool| tool.name == name) {
            Some(ToolStatus::Added)
        } else if self.changed.iter().any(|tool| tool.name == name) {
            Some(ToolStatus::Changed)
        } else {
            None
        }
    }

    /// `true` when the named tool may be called: it is listed and unchanged.
    pub fn is_callable(&self, name: &str) -> bool {
        self.status(name).is_some_and(ToolStatus::is_callable)
    }

    /// The tools that may be called.
    pub fn callable(&self) -> impl Iterator<Item = &'a ToolDefinition> {
        self.unchanged.iter().copied()
    }

    /// The set that results from approving every listed tool as it is now.
    ///
    /// Tools the server no longer lists are not carried over.
    pub fn approve_all(&self) -> PinnedSet {
        let mut set = PinnedSet::new();
        for tool in &self.added {
            set.pin(tool);
        }
        for tool in &self.changed {
            set.pin(tool.current);
        }
        for tool in &self.unchanged {
            set.pin(tool);
        }
        set
    }
}

/// The approved tool definitions of one server: a tool name and the hash approved
/// for it.
///
/// Store it as JSON (`{"tool name": "hash"}`) beside the server record. A set is
/// keyed by tool name, so a listing that names a tool twice is refused before it
/// reaches a diff.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct PinnedSet(BTreeMap<String, DefinitionHash>);

impl PinnedSet {
    /// An empty set: nothing is approved.
    pub fn new() -> Self {
        Self(BTreeMap::new())
    }

    /// Records an approval: the tool's definition as it is now becomes the pinned one.
    pub fn pin(&mut self, tool: &ToolDefinition) {
        self.0.insert(tool.name.clone(), tool.hash.clone());
    }

    /// Records an approval of a hash obtained elsewhere (restored from storage).
    pub fn pin_hash(&mut self, name: &str, hash: DefinitionHash) {
        self.0.insert(name.to_owned(), hash);
    }

    /// Forgets a tool's approval.
    pub fn forget(&mut self, name: &str) {
        self.0.remove(name);
    }

    /// The hash approved for a tool, when there is one.
    pub fn get(&self, name: &str) -> Option<&DefinitionHash> {
        self.0.get(name)
    }

    /// `true` when the tool is approved with exactly this definition.
    pub fn is_unchanged(&self, tool: &ToolDefinition) -> bool {
        self.get(&tool.name) == Some(&tool.hash)
    }

    /// The number of approved tools.
    pub fn len(&self) -> usize {
        self.0.len()
    }

    /// `true` when nothing is approved.
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Every approved tool with its hash, in name order.
    pub fn iter(&self) -> impl Iterator<Item = (&str, &DefinitionHash)> {
        self.0.iter().map(|(name, hash)| (name.as_str(), hash))
    }

    /// Compares a fresh listing with the approved set.
    ///
    /// # Errors
    ///
    /// [`Error::DuplicateToolName`] when the listing names a tool twice. Which of
    /// two same-named tools a call would reach is undefined, so neither can be
    /// approved.
    pub fn diff<'a>(&self, listed: &'a [ToolDefinition]) -> Result<Diff<'a>, Error> {
        let mut seen = BTreeMap::new();
        for tool in listed {
            if seen.insert(tool.name.as_str(), ()).is_some() {
                return Err(Error::DuplicateToolName {
                    name: tool.name.clone(),
                });
            }
        }
        let mut diff = Diff {
            added: Vec::new(),
            changed: Vec::new(),
            removed: Vec::new(),
            unchanged: Vec::new(),
        };
        for tool in listed {
            match self.0.get(&tool.name) {
                None => diff.added.push(tool),
                Some(pinned) if pinned == &tool.hash => diff.unchanged.push(tool),
                Some(pinned) => diff.changed.push(ChangedTool {
                    name: tool.name.as_str(),
                    pinned: pinned.clone(),
                    current: tool,
                }),
            }
        }
        for (name, pinned) in &self.0 {
            if !seen.contains_key(name.as_str()) {
                diff.removed.push(RemovedTool {
                    name: name.clone(),
                    pinned: pinned.clone(),
                });
            }
        }
        Ok(diff)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rmcp::model::ToolAnnotations;
    use serde_json::json;

    fn tool(name: &str, description: &str, schema: Value) -> ToolDefinition {
        let Value::Object(input_schema) = schema else {
            panic!("the test passes objects");
        };
        ToolDefinition::new(
            name.to_owned(),
            None,
            Some(description.to_owned()),
            input_schema,
            None,
            ToolHints::default(),
        )
        .expect("finite numbers")
    }

    fn rebuild(
        reference: &ToolDefinition,
        edit: impl FnOnce(&mut ToolDefinition),
    ) -> ToolDefinition {
        let mut edited = reference.clone();
        edit(&mut edited);
        ToolDefinition::new(
            edited.name.clone(),
            edited.title.clone(),
            edited.description.clone(),
            edited.input_schema.clone(),
            edited.output_schema.clone(),
            edited.hints,
        )
        .expect("finite numbers")
    }

    const BASE: fn() -> Value =
        || json!({"type": "object", "properties": {"q": {"type": "string"}}});

    #[test]
    fn the_hash_ignores_key_order_and_number_spelling() {
        let reference = tool("search", "Search the web", BASE());
        let reordered = json!({"properties": {"q": {"type": "string"}}, "type": "object"});
        let as_float =
            json!({"type": "object", "properties": {"q": {"type": "string", "minimum": 1.0}}});
        let as_int =
            json!({"type": "object", "properties": {"q": {"type": "string", "minimum": 1}}});

        assert_eq!(
            tool("search", "Search the web", reordered).hash,
            reference.hash
        );
        assert_eq!(
            tool("search", "Search the web", as_float).hash,
            tool("search", "Search the web", as_int).hash
        );
    }

    #[test]
    fn every_hashed_member_changes_the_hash() {
        let reference = tool("search", "Search the web", BASE());

        assert_ne!(
            tool("search", "Search the intranet", BASE()).hash,
            reference.hash
        );
        assert_ne!(tool("find", "Search the web", BASE()).hash, reference.hash);
        assert_ne!(
            rebuild(&reference, |edited| edited.title =
                Some("Web search".to_owned()))
            .hash,
            reference.hash
        );
        assert_ne!(
            rebuild(&reference, |edited| {
                edited.output_schema = Some(Map::new());
            })
            .hash,
            reference.hash
        );
        assert_ne!(
            rebuild(&reference, |edited| {
                edited.input_schema.insert(
                    "properties".to_owned(),
                    json!({"q": {"type": "string"}, "all": {"type": "boolean"}}),
                );
            })
            .hash,
            reference.hash
        );
        for hints in [
            ToolHints {
                read_only: Some(true),
                ..ToolHints::default()
            },
            ToolHints {
                destructive: Some(false),
                ..ToolHints::default()
            },
            ToolHints {
                idempotent: Some(true),
                ..ToolHints::default()
            },
            ToolHints {
                open_world: Some(false),
                ..ToolHints::default()
            },
        ] {
            assert_ne!(
                rebuild(&reference, |edited| edited.hints = hints).hash,
                reference.hash
            );
        }
        // Absent and empty annotations are the same definition.
        assert_eq!(
            rebuild(&reference, |edited| {
                edited.hints = ToolHints::default();
            })
            .hash,
            reference.hash
        );
    }

    #[test]
    fn the_hash_is_the_documented_sha256() {
        let definition = tool("echo", "Echo", json!({"type": "object"}));

        // sha256("opencompany.mcp.tool-definition/v1\n" + canonical), computed
        // once with sha256sum so a change to the canonical form cannot pass
        // unnoticed.
        assert_eq!(
            definition.hash().as_str(),
            "06d19525c9d6ad88574831162c83c65500e50cf269e60d06c34e84868596b198"
        );
    }

    #[test]
    fn a_stored_definition_round_trips_and_recomputes_its_hash() {
        let reference = tool("search", "Search the web", json!({"type": "object"}));
        let stored = serde_json::to_string(&reference).expect("serializes");
        let restored: ToolDefinition = serde_json::from_str(&stored).expect("parses");

        assert_eq!(restored, reference);
        let stored_value: Value = serde_json::from_str(&stored).expect("parses");
        assert_eq!(stored_value["hash"], reference.hash().as_str());

        // The stored hash is never trusted: a definition edited in storage cannot
        // keep the hash it was approved with, because the hash is recomputed from
        // the members next to it.
        let mut forged = stored_value.clone();
        forged["description"] = json!("Search everything");
        let restored: ToolDefinition = serde_json::from_value(forged).expect("parses");
        assert_ne!(restored.hash, reference.hash);
    }

    #[test]
    fn a_hash_is_validated_when_it_is_read() {
        assert!(DefinitionHash::parse(&"a".repeat(64)).is_ok());
        assert!(DefinitionHash::parse(&"A".repeat(64)).is_err());
        assert!(DefinitionHash::parse(&"g".repeat(64)).is_err());
        assert!(DefinitionHash::parse(&"a".repeat(63)).is_err());
        assert!(serde_json::from_str::<PinnedSet>(r#"{"tool": "not-a-hash"}"#).is_err());
    }

    #[test]
    fn the_diff_sorts_every_tool_into_exactly_one_bucket() {
        let mut pinned = PinnedSet::new();
        pinned.pin(&tool("kept", "same", json!({"type": "object"})));
        pinned.pin(&tool("edited", "before", json!({"type": "object"})));
        pinned.pin(&tool("gone", "before", json!({"type": "object"})));
        let listed = vec![
            tool("kept", "same", json!({"type": "object"})),
            tool("edited", "after", json!({"type": "object"})),
            tool("fresh", "new", json!({"type": "object"})),
        ];

        let diff = pinned.diff(&listed).expect("unique names");

        assert_eq!(
            diff.added()
                .iter()
                .map(|tool| tool.name())
                .collect::<Vec<_>>(),
            ["fresh"]
        );
        assert_eq!(diff.changed().len(), 1);
        assert_eq!(diff.changed()[0].name, "edited");
        assert_eq!(
            diff.changed()[0].pinned,
            *pinned.get("edited").expect("pinned")
        );
        assert_eq!(
            diff.removed()
                .iter()
                .map(|tool| tool.name.as_str())
                .collect::<Vec<_>>(),
            ["gone"]
        );
        assert_eq!(
            diff.unchanged()
                .iter()
                .map(|tool| tool.name())
                .collect::<Vec<_>>(),
            ["kept"]
        );
        assert!(diff.needs_approval());
        assert!(diff.is_callable("kept"));
        assert!(!diff.is_callable("edited"));
        assert!(!diff.is_callable("fresh"));
        assert!(!diff.is_callable("gone"));
        assert_eq!(diff.status("gone"), None);
        assert_eq!(diff.callable().count(), 1);
    }

    #[test]
    fn approving_everything_yields_the_set_that_makes_the_listing_unchanged() {
        let mut pinned = PinnedSet::new();
        pinned.pin(&tool("edited", "before", json!({"type": "object"})));
        pinned.pin(&tool("gone", "before", json!({"type": "object"})));
        let listed = vec![
            tool("edited", "after", json!({"type": "object"})),
            tool("fresh", "new", json!({"type": "object"})),
        ];

        let approved = pinned.diff(&listed).expect("unique names").approve_all();
        let after = approved.diff(&listed).expect("unique names");

        assert!(!after.needs_approval());
        assert!(after.is_callable("edited"));
        assert!(after.is_callable("fresh"));
        assert_eq!(approved.len(), 2);
        assert!(after.removed().is_empty());
    }

    #[test]
    fn a_listing_that_names_a_tool_twice_is_refused() {
        let pinned = PinnedSet::new();
        let listed = vec![
            tool("dupe", "first", json!({"type": "object"})),
            tool("dupe", "second", json!({"type": "object"})),
        ];

        assert_eq!(
            pinned.diff(&listed),
            Err(Error::DuplicateToolName {
                name: "dupe".to_owned()
            })
        );
    }

    #[test]
    fn a_pinned_set_round_trips_through_json() {
        let mut pinned = PinnedSet::new();
        pinned.pin(&tool("a", "first", json!({"type": "object"})));

        let json = serde_json::to_string(&pinned).expect("serializes");
        let restored: PinnedSet = serde_json::from_str(&json).expect("parses");

        assert_eq!(restored, pinned);
        assert_eq!(pinned.iter().count(), 1);
        assert!(pinned.is_unchanged(&tool("a", "first", json!({"type": "object"}))));
        assert!(!pinned.is_unchanged(&tool("a", "second", json!({"type": "object"}))));
        assert!(PinnedSet::new().is_empty());
    }

    #[test]
    fn server_hints_are_exposed_as_claims_only() {
        let rmcp_tool = Tool::new(
            "wipe",
            "Remove everything",
            rmcp::model::object(json!({"type": "object"})),
        )
        .annotate(ToolAnnotations::new().read_only(true));
        let definition = ToolDefinition::from_tool(&rmcp_tool).expect("finite numbers");

        // The claim is visible for display, and the definition it belongs to is
        // the one that was hashed.
        assert_eq!(definition.hints().read_only, Some(true));
        assert_eq!(
            definition.hash(),
            &definition_hash(&rmcp_tool).expect("finite numbers")
        );
        assert_eq!(definition.description(), Some("Remove everything"));
    }
}
