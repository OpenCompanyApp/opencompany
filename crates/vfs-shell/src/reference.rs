//! Model-visible command specs and guides.
//!
//! The reference data is checked in with the shell vectors. The shell and the
//! callers that expose the catalog use these same specs so aliases, advertised
//! options and parsing stay aligned.

use crate::ShellError;
use serde::Deserialize;
use serde_json::Value;
use std::collections::BTreeMap;
use std::sync::OnceLock;

const SOURCE: &str = include_str!("../../../tests/conformance/vfs-shell/reference.json");

/// The public VFS reference and the input to command discovery and option parsing.
#[derive(Debug, Deserialize)]
pub struct Reference {
    #[serde(skip)]
    catalog: serde_json::Map<String, Value>,
    /// Canonical command names and their accepted forms.
    pub commands: BTreeMap<String, CommandSpec>,
    /// Tool descriptions and JSON schemas indexed by tool slug.
    pub tools: Value,
    /// Guide text indexed by virtual filename role.
    pub guide: BTreeMap<String, String>,
    /// Available Code Mode functions and aliases.
    pub code_catalog: Value,
    /// OpenAPI reference for VFS operations.
    pub openapi: Value,
}

/// The option grammar and documented behavior of one canonical command.
#[derive(Debug, Deserialize)]
pub struct CommandSpec {
    /// Browse, read, transform, write, destructive, archive, or external.
    pub class: String,
    /// Declared action class passed to the app's policy.
    pub action_class: Option<String>,
    /// A declared resource write even for an otherwise read-class command.
    pub writes: Option<String>,
    /// Agent-facing command summary.
    pub description: String,
    /// Implementation status in the PHP reference.
    pub status: String,
    /// Usage line shown in help.
    pub usage: String,
    /// Aliases accepted as the first word of the command.
    #[serde(default)]
    pub aliases: Vec<String>,
    /// Short flags, including their leading dash.
    #[serde(default)]
    pub short_flags: Vec<String>,
    /// Value options in supported diagnostic order.
    #[serde(default)]
    pub value_options: Vec<String>,
    /// Long flags in supported diagnostic order.
    #[serde(default)]
    pub long_flags: Vec<String>,
    /// Long alias spellings and their canonical flags in diagnostic order.
    #[serde(default = "empty_aliases")]
    pub long_aliases: Value,
    /// Whether a single dash followed by a number is a size shorthand.
    #[serde(default)]
    pub numeric_shorthand: bool,
    /// Rejection message for recognized but unsupported commands.
    pub unsupported_reason: Option<String>,
    /// Suggested alternative for unsupported commands.
    pub suggestion: Option<String>,
}

impl Reference {
    /// Serialize a single catalog entry with its canonical name.
    pub fn command_entry(&self, canonical: &str) -> Value {
        let mut entry = self.catalog.get(canonical).cloned().unwrap_or(Value::Null);
        if let Some(entry) = entry.as_object_mut() {
            entry.insert("name".to_owned(), Value::String(canonical.to_owned()));
        }
        entry
    }

    /// Look up the reference spec for a canonical name or an alias.
    pub fn resolve(&self, name: &str) -> Option<(&str, &CommandSpec)> {
        self.commands
            .get_key_value(name)
            .or_else(|| {
                self.commands
                    .iter()
                    .find(|(_, spec)| spec.aliases.iter().any(|alias| alias == name))
            })
            .map(|(name, spec)| (name.as_str(), spec))
    }
}

impl CommandSpec {
    /// Collect every accepted option spelling in error-message order.
    pub fn supported_flags(&self) -> Vec<&str> {
        let mut flags = Vec::new();
        let aliases = self
            .long_aliases
            .as_object()
            .into_iter()
            .flatten()
            .map(|(name, _)| name);
        for spelling in self
            .short_flags
            .iter()
            .chain(&self.value_options)
            .chain(&self.long_flags)
            .chain(aliases)
            .map(String::as_str)
            .chain(self.numeric_shorthand.then_some("-N"))
        {
            if !flags.contains(&spelling) {
                flags.push(spelling);
            }
        }
        flags
    }
}

fn empty_aliases() -> Value {
    Value::Object(serde_json::Map::new())
}

/// Read the PHP-rendered reference without changing key order or guide bytes.
pub fn reference() -> Result<&'static Reference, ShellError> {
    static REFERENCE: OnceLock<Result<Reference, ShellError>> = OnceLock::new();
    REFERENCE
        .get_or_init(|| {
            let mut reference: Reference =
                serde_json::from_str(SOURCE).map_err(invalid_reference)?;
            let raw: Value = serde_json::from_str(SOURCE).map_err(invalid_reference)?;
            reference.catalog = raw["commands"].as_object().cloned().unwrap_or_default();
            Ok(reference)
        })
        .as_ref()
        .map_err(Clone::clone)
}

fn invalid_reference(error: serde_json::Error) -> ShellError {
    ShellError::new(
        "internal_error",
        format!("Invalid embedded VFS reference: {error}"),
        Value::Null,
    )
}
