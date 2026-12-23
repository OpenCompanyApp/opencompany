//! Virtual tool docs and /bin entries, generated from the same authorized
//! runtime snapshot and PHP shell reference used by dispatch.

use async_trait::async_trait;
use opencompany_ai::ToolDefinition;
use serde_json::{Value, json};
use vfs_shell::{Content, Entry, FileKind, ShellError};

use super::{
    Binding,
    mounts::{Mount, Reach, content, entry, not_found, not_readable},
};

/// Snapshots are scoped to one invocation. They contain only definitions the
/// runtime permitted to appear in the tool catalog.
pub(super) struct CatalogMount {
    files: std::collections::BTreeMap<String, Option<String>>,
}

impl CatalogMount {
    pub(super) fn tools(definitions: &[ToolDefinition]) -> Result<Self, ShellError> {
        let reference = vfs_shell::reference()?;
        let mut files = std::collections::BTreeMap::new();
        for dir in ["vfs", "vfs/commands"] {
            files.insert(dir.into(), None);
        }
        let mut catalog = "# Tools\n".to_owned();
        for definition in definitions {
            catalog.push_str(&format!(
                "\n- `{}`: {}",
                definition.name, definition.description
            ));
        }
        files.insert("catalog.md".into(), Some(catalog));
        files.insert(
            "index.json".into(),
            Some(pretty(&json!({"tools": definitions}))?),
        );
        for (path, key) in [
            ("vfs.md", "readme"),
            ("vfs/README.md", "readme"),
            ("vfs/examples.md", "examples"),
            ("vfs/reference.md", "reference"),
        ] {
            if let Some(text) = reference.guide.get(key) {
                files.insert(path.into(), Some(text.clone()));
            }
        }
        files.insert(
            "vfs/code.json".into(),
            Some(pretty(&reference.code_catalog)?),
        );
        files.insert("vfs/openapi.json".into(), Some(pretty(&reference.openapi)?));
        let mut commands = serde_json::Map::new();
        let mut markdown = "# VFS commands\n".to_owned();
        for (name, spec) in &reference.commands {
            let path = format!("vfs/commands/{name}");
            let entry = reference.command_entry(name);
            let help = format!("# {name}\n\n{}\n\n`{}`\n", spec.description, spec.usage);
            files.insert(path.clone(), None);
            files.insert(format!("{path}/{name}.json"), Some(pretty(&entry)?));
            files.insert(format!("{path}/{name}.md"), Some(help));
            markdown.push_str(&format!("\n- `{name}`: {}", spec.description));
            commands.insert(name.clone(), entry);
        }
        files.insert(
            "vfs/commands.json".into(),
            Some(pretty(&Value::Object(commands))?),
        );
        files.insert("vfs/commands.md".into(), Some(markdown));
        Ok(Self { files })
    }

    pub(super) fn bin(definitions: &[ToolDefinition]) -> Result<Self, ShellError> {
        let mut files: std::collections::BTreeMap<_, _> = definitions
            .iter()
            .map(|definition| (definition.name.clone(), Some(command_help(definition))))
            .chain(
                vfs_shell::reference()?
                    .commands
                    .iter()
                    .filter(|(_, spec)| spec.status == "implemented")
                    .map(|(name, spec)| {
                        (
                            name.clone(),
                            Some(format!("# {name}\n\n`{}`\n", spec.usage)),
                        )
                    }),
            )
            .collect();
        for name in super::data_commands::NAMES {
            let help = super::data_commands::help(name);
            files.insert(
                (*name).to_owned(),
                Some(format!(
                    "# {name}\n\n`{}`\n\n{}\n",
                    help.usage, help.markdown
                )),
            );
        }
        Ok(Self { files })
    }

    fn lookup(&self, relative: &str) -> Option<&Option<String>> {
        self.files.get(relative).or_else(|| {
            let (prefix, token) = relative.rsplit_once('/')?;
            if prefix != "vfs/commands" {
                return None;
            }
            let (name, _) = token.rsplit_once('.')?;
            self.files.get(&format!("{prefix}/{name}/{token}"))
        })
    }
}

/// Generate command flags and help from the registered JSON Schema.
pub(super) fn command_help(definition: &ToolDefinition) -> String {
    let mut help = format!(
        "# {}\n\n{}\n\n`{} --json -` reads one JSON object from stdin.\n",
        definition.name, definition.description, definition.name,
    );
    if let Some(properties) = definition.parameters["properties"].as_object() {
        for (name, property) in properties {
            let description = property["description"].as_str().unwrap_or_default();
            help.push_str(&format!("\n- `--{name} VALUE`: {description}"));
        }
    }
    help.push('\n');
    help
}

fn pretty(value: &Value) -> Result<String, ShellError> {
    serde_json::to_string_pretty(value)
        .map_err(|_| ShellError::invalid("Tool documentation is unavailable."))
}

#[async_trait]
impl Mount for CatalogMount {
    fn description(&self) -> &'static str {
        "Registered tool documentation and VFS reference."
    }

    fn reach(&self) -> Reach {
        Reach {
            label: "Tools",
            scope: "Help for the tools the agent can use.",
            reads: &[],
            writes: Vec::new(),
        }
    }

    async fn stat(&self, _: &Binding<'_>, path: &str, relative: &str) -> Result<Entry, ShellError> {
        if relative.is_empty() {
            return Ok(entry(path, FileKind::Directory));
        }
        let value = self.lookup(relative).ok_or_else(|| not_found(path))?;
        let mut meta = entry(
            path,
            if value.is_some() {
                FileKind::File
            } else {
                FileKind::Directory
            },
        );
        meta.size = value.as_ref().map(String::len);
        Ok(meta)
    }

    async fn list(
        &self,
        _: &Binding<'_>,
        path: &str,
        relative: &str,
        limit: usize,
    ) -> Result<Vec<Entry>, ShellError> {
        if !relative.is_empty() && !matches!(self.lookup(relative), Some(None)) {
            return Err(not_readable(path));
        }
        Ok(self
            .files
            .iter()
            .filter_map(|(key, content)| {
                let (parent, name) = key.rsplit_once('/').unwrap_or(("", key));
                (parent == relative).then(|| {
                    entry(
                        &format!("{path}/{name}"),
                        if content.is_some() {
                            FileKind::File
                        } else {
                            FileKind::Directory
                        },
                    )
                })
            })
            .take(limit)
            .collect())
    }

    async fn read(
        &self,
        _: &Binding<'_>,
        path: &str,
        relative: &str,
        ceiling: usize,
    ) -> Result<Content, ShellError> {
        let value = self.lookup(relative).ok_or_else(|| not_found(path))?;
        let value = value.as_ref().ok_or_else(|| not_readable(path))?;
        content(path, value.as_bytes().to_vec(), None, ceiling)
    }
}
