//! Route normalized virtual paths to workspace-domain adapters. A mount never
//! infers the workspace or effective principal from a path.

use std::{collections::BTreeMap, sync::Arc};

use async_trait::async_trait;
use opencompany_authz::policy::ActionClass;
use serde_json::{Value, json};
use vfs_shell::{Content, Entry, FileKind, LiteralSearch, PageLimits, ShellError};

use super::Binding;
use crate::http::api_v1::{ApiError, ErrorCode, ErrorEnvelope};

/// One VFS subtree. Implementations resolve a fresh visibility decision for
/// each request, including requests using canonical IDs.
#[async_trait]
pub(super) trait Mount: Send + Sync {
    fn description(&self) -> &'static str;

    /// Tell people what agents can do here. Keep it in step with `write`.
    fn reach(&self) -> Reach;

    async fn stat(
        &self,
        actor: &Binding<'_>,
        path: &str,
        relative: &str,
    ) -> Result<Entry, ShellError>;

    async fn list(
        &self,
        actor: &Binding<'_>,
        path: &str,
        relative: &str,
        limit: usize,
    ) -> Result<Vec<Entry>, ShellError>;

    async fn read(
        &self,
        actor: &Binding<'_>,
        path: &str,
        relative: &str,
        ceiling: usize,
    ) -> Result<Content, ShellError>;
    /// Provide scoped candidate files for an exact live-content search.
    async fn literal_candidates(
        &self,
        _: &Binding<'_>,
        _: &str,
        _: &str,
        _: &LiteralSearch,
    ) -> Result<Vec<Entry>, ShellError> {
        Ok(Vec::new())
    }
    /// Return adapter-owned record boundaries and keyset state for virtual collections.
    async fn page(
        &self,
        _: &Binding<'_>,
        _: &str,
        _: &str,
        _: PageLimits,
        _: Option<Value>,
    ) -> Result<Option<ReadChunk>, ShellError> {
        Ok(None)
    }
    /// Generated inventories can supply a stable, workspace-filtered keyset.
    async fn list_page(
        &self,
        _: &Binding<'_>,
        _: &str,
        _: &str,
        _: usize,
        _: Option<&str>,
    ) -> Result<Option<ListChunk>, ShellError> {
        Ok(None)
    }
    /// Stage a mutation in the invocation's private view. Reads must resolve
    /// against that view. The runner alone can publish the complete set after
    /// the program finishes. Adapters keep storage and external side effects
    /// out of staging.
    async fn write(
        &self,
        _: &Binding<'_>,
        path: &str,
        _: &str,
        _: &Write,
    ) -> Result<Changed, ShellError> {
        Err(not_writable(path))
    }
}

/// The outer limits of a mount, written for people. Grants, folder rules and
/// the represented person narrow them for each call.
pub(super) struct Reach {
    pub label: &'static str,
    pub scope: &'static str,
    /// Domain read tools with a grant of their own, next to the shared read tools.
    pub reads: &'static [&'static str],
    /// Empty for a read-only mount.
    pub writes: Vec<ReachWrite>,
}

/// One kind of write that a mount supports. Two grants decide it.
pub(super) struct ReachWrite {
    pub action: &'static str,
    /// Decided with `class`. This is `vfs_write`, unless the area has its own gate.
    pub gate: &'static str,
    pub class: ActionClass,
    /// Decided as a reversible edit, so only a rule can restrict it.
    pub tool: &'static str,
}

impl ReachWrite {
    pub(super) fn edit(action: &'static str, tool: &'static str) -> Self {
        Self {
            action,
            gate: "vfs_write",
            class: ActionClass::ReversibleEdit,
            tool,
        }
    }

    /// A delete moves the item to the trash.
    pub(super) fn trash(tool: &'static str) -> Self {
        Self {
            action: "delete",
            gate: "vfs_write",
            class: ActionClass::Delete,
            tool,
        }
    }
}

/// Effect passed from the shell to a mount. No adapter can fall back to an
/// operating-system write or reinterpret the target as another workspace.
pub(super) enum Write {
    Content {
        text: String,
        version: Option<String>,
        mode: WriteMode,
    },
    Edits {
        version: Option<String>,
        edits: Vec<Anchor>,
        preview: bool,
    },
    Overwrite {
        bytes: Vec<u8>,
        version: Option<String>,
    },
    Rendered {
        bytes: Vec<u8>,
        mime: String,
        base: Option<String>,
    },
    Patch {
        source: String,
        version: Option<String>,
    },
    Directory,
    Create,
    Touch,
    Remove {
        recursive: bool,
    },
    Truncate,
    Copy {
        source: String,
    },
    Move {
        destination: String,
        replace: bool,
    },
}

impl Write {
    /// Actual write class for audit. The runtime still applies the existing
    /// declared class as its up-front approval floor for this invocation.
    pub(super) fn action_class(&self) -> &'static str {
        match self {
            Self::Remove { .. } => "delete",
            _ => "reversible_edit",
        }
    }

    pub(super) fn operation(&self) -> &'static str {
        match self {
            Self::Overwrite { .. } | Self::Content { .. } => "write",
            Self::Rendered { .. } => "render",
            Self::Patch { .. } | Self::Edits { .. } => "patch",
            Self::Directory => "mkdir",
            Self::Create | Self::Touch => "touch",
            Self::Remove { .. } => "remove",
            Self::Truncate => "truncate",
            Self::Copy { .. } => "copy",
            Self::Move { .. } => "move",
        }
    }
}

/// Whole-content replacement mode from the direct tool.
pub(super) enum WriteMode {
    Create,
    Overwrite,
    Append,
}

/// One explicit anchored edit from the recorded tool schema.
#[derive(serde::Deserialize)]
pub(super) struct Anchor {
    pub old_text: String,
    pub new_text: String,
    #[serde(default)]
    pub replace_all: bool,
}

/// A mount supplies object identity from its authorized domain result.
pub(super) struct Changed {
    pub entry: Entry,
    pub status: &'static str,
    pub detail: serde_json::Value,
}

/// A virtual collection page before the facade seals its cursor.
pub(super) struct ReadChunk {
    pub bytes: Vec<u8>,
    pub returned: usize,
    pub next: Option<Value>,
    pub poll: Option<Value>,
}

pub(super) struct ListChunk {
    pub entries: Vec<Entry>,
    pub next: Option<Value>,
}

pub(super) fn pretty_json(path: &str, value: &Value) -> Result<Vec<u8>, ShellError> {
    let mut buffer = Vec::new();
    let mut serializer = serde_json::Serializer::with_formatter(
        &mut buffer,
        serde_json::ser::PrettyFormatter::with_indent(b"    "),
    );
    serde::Serialize::serialize(value, &mut serializer).map_err(|_| not_readable(path))?;
    Ok(buffer)
}

pub(super) fn listing_content(
    path: &str,
    entries: Vec<Entry>,
    ceiling: usize,
) -> Result<Content, ShellError> {
    let names = entries
        .into_iter()
        .map(|item| item.name)
        .collect::<Vec<_>>()
        .join("\n");
    content(path, names.into_bytes(), None, ceiling)
}

pub(super) fn generated_entry(
    path: &str,
    kind: &str,
    id: &str,
    reason: &str,
    tool: &str,
    hint: &str,
) -> Entry {
    let mut item = entry(path, FileKind::File);
    item.capabilities = vec!["read".into()];
    item.metadata.extend([
        ("backend_type".into(), json!(kind)),
        ("backend_id".into(), json!(id)),
        ("read_only_reason".into(), json!(reason)),
        ("mutation_tool".into(), json!(tool)),
        ("mutation_hint".into(), json!(hint)),
    ]);
    item
}

/// Per-run routing table. Prefixes end on a component boundary and duplicates
/// are refused so a new area cannot silently replace an existing policy.
#[derive(Clone, Default)]
pub(super) struct MountRegistry(BTreeMap<&'static str, Arc<dyn Mount>>);

impl MountRegistry {
    pub(super) fn register(
        &mut self,
        prefix: &'static str,
        mount: impl Mount + 'static,
    ) -> Result<(), ShellError> {
        if prefix == "/" || !valid_path(prefix) || self.0.contains_key(prefix) {
            return Err(ShellError::invalid(
                "Invalid or duplicate VFS mount prefix.",
            ));
        }
        self.0.insert(prefix, Arc::new(mount));
        Ok(())
    }

    /// Pick the most specific registered subtree. The mount root has an empty
    /// relative path. Similar-looking siblings such as /docs-old do not match.
    pub(super) fn resolve<'a>(&self, path: &'a str) -> Result<(&dyn Mount, &'a str), ShellError> {
        if !valid_path(path) {
            return Err(ShellError::invalid("Expected a normalized VFS path."));
        }
        self.0
            .iter()
            .filter_map(|(prefix, mount)| {
                let remainder = path.strip_prefix(prefix)?;
                let relative = if remainder.is_empty() {
                    remainder
                } else {
                    remainder.strip_prefix('/')?
                };
                Some((prefix.len(), mount.as_ref(), relative))
            })
            .max_by_key(|(length, _, _)| *length)
            .map(|(_, mount, rest)| (mount, rest))
            .ok_or_else(|| not_found(path))
    }

    pub(super) fn roots(&self) -> impl Iterator<Item = Entry> + '_ {
        // The raw directory follows PHP registration order; shell ls sorts
        // the selected page by name in both implementations.
        const BUILTINS: &[&str] = &[
            "/me",
            "/agents",
            "/docs",
            "/files",
            "/tables",
            "/lists",
            "/tasks",
            "/channels",
            "/tools",
            "/routines",
            "/approvals",
            "/workspace",
        ];
        BUILTINS
            .iter()
            .filter_map(|path| self.0.get_key_value(path))
            .chain(self.0.iter().filter(|(path, _)| !BUILTINS.contains(path)))
            .filter_map(|(path, mount)| {
                // /bin is an execution namespace, not a PHP data mount.
                if *path == "/bin" || path[1..].contains('/') {
                    return None;
                }
                let mut entry = entry(path, FileKind::Directory);
                entry.alias = *path == "/me";
                entry
                    .metadata
                    .insert("description".into(), json!(mount.description()));
                Some(entry)
            })
    }

    /// List the reach of each top-level mount, in path order.
    pub(super) fn reaches(&self) -> impl Iterator<Item = (&'static str, Reach)> + '_ {
        self.0
            .iter()
            .filter(|(path, _)| !path[1..].contains('/'))
            .map(|(path, mount)| (*path, mount.reach()))
    }

    pub(super) async fn literal_candidates(
        &self,
        actor: &Binding<'_>,
        path: &str,
        mut search: LiteralSearch,
    ) -> Result<Vec<Entry>, ShellError> {
        if search.max_files == 0 || search.max_depth == 0 {
            return Ok(Vec::new());
        }
        let mut candidates = Vec::new();
        if path == "/" {
            search.max_depth -= 1;
            for root in self.roots().filter(|root| !root.alias) {
                let (mount, relative) = self.resolve(&root.path)?;
                let hints = mount
                    .literal_candidates(actor, &root.path, relative, &search)
                    .await?;
                search.max_files = search.max_files.saturating_sub(hints.len());
                candidates.extend(hints);
                if search.max_files == 0 {
                    break;
                }
            }
        } else {
            let (mount, relative) = self.resolve(path)?;
            candidates = mount
                .literal_candidates(actor, path, relative, &search)
                .await?;
        }
        Ok(candidates)
    }
}

/// All dispatch paths are normalized virtual paths. OS paths are never used.
pub(super) fn valid_path(path: &str) -> bool {
    path.starts_with('/')
        && !path.contains('\0')
        && path.len() <= 4096
        && vfs_shell::normalize_path(path, "/") == path
}

pub(super) fn entry(path: &str, kind: FileKind) -> Entry {
    Entry {
        path: path.into(),
        name: path.rsplit('/').next().unwrap_or_default().into(),
        kind,
        size: None,
        version: None,
        canonical_path: Some(path.into()),
        capabilities: match kind {
            FileKind::Directory => vec!["browse".into(), "read".into(), "search".into()],
            FileKind::File => vec!["read".into(), "search".into()],
        },
        metadata: Default::default(),
        alias: false,
    }
}

pub(super) fn not_found(path: &str) -> ShellError {
    ShellError::new(
        "not_found",
        format!("Path not found: {path}"),
        json!({"path": path}),
    )
}

pub(super) fn not_readable(path: &str) -> ShellError {
    ShellError::new(
        "not_readable",
        format!("Path is not a readable file: {path}"),
        json!({"path": path}),
    )
}

pub(super) fn not_writable(path: &str) -> ShellError {
    ShellError::new(
        "not_writable",
        format!("Path is not writable through VFS: {path}"),
        json!({"path": path}),
    )
}

/// Do not relay storage errors or authorize existence tests through a denial.
pub(super) fn domain_error(path: &str, error: laravel::Error) -> ShellError {
    if let Some(shell) = error.downcast_ref::<ShellError>() {
        return shell.clone();
    }
    match error.status().as_u16() {
        // The policy engine explains a refusal in a fixed sentence about the
        // rule. Mounts report a resource the caller may not see as missing, so
        // the reason never confirms that a hidden resource exists.
        403 => match error.downcast_ref::<ApiError>().map(|denied| &denied.body) {
            Some(ErrorEnvelope {
                code: ErrorCode::AuthorizationReason(reason),
                message,
                ..
            }) => ShellError::new(
                "permission_denied",
                message.clone(),
                json!({"path": path, "reason": reason}),
            ),
            _ => ShellError::new(
                "permission_denied",
                "VFS access denied.",
                json!({"path": path}),
            ),
        },
        404 => not_found(path),
        409 | 412 | 428 => ShellError::new(
            "conflict",
            "The object changed. Read it again before writing.",
            json!({"path": path}),
        ),
        400 | 422 => ShellError::invalid("The operation was rejected by the mount."),
        _ => ShellError::new("internal_error", "The VFS operation failed.", json!([])),
    }
}

pub(super) fn content(
    path: &str,
    bytes: Vec<u8>,
    version: Option<String>,
    ceiling: usize,
) -> Result<Content, ShellError> {
    if bytes.len() > ceiling {
        return Err(ShellError::new(
            "file_too_large",
            "File exceeds the VFS content limit.",
            json!({"path": path}),
        ));
    }
    Ok(Content { bytes, version })
}

/// PHP's friendly label collapses whitespace to dashes and strips punctuation.
pub(super) fn slug(label: &str) -> String {
    slug_or_empty(label).unwrap_or_else(|| "untitled".into())
}

pub(super) fn slug_or_empty(label: &str) -> Option<String> {
    let ascii = deunicode::deunicode(label);
    let mut name = String::new();
    let mut separator = false;
    for character in ascii.chars() {
        if character.is_ascii_alphanumeric() || character == '_' {
            if separator && !name.is_empty() {
                name.push('-');
            }
            name.push(character.to_ascii_lowercase());
            separator = false;
        } else if character.is_ascii_whitespace() || character == '-' {
            separator = true;
        }
    }
    (!name.is_empty()).then_some(name)
}

/// Stable disambiguation for names that have the same slug in a visible set.
pub(super) fn suffix(slug: &str, id: &str) -> String {
    let id8: String = id.chars().take(8).collect();
    format!("{slug}--{id8}")
}

#[cfg(test)]
mod tests {
    use super::MountRegistry;
    use crate::domains::vfs::docs::DocsMount;

    #[test]
    fn most_specific_component_prefix_wins() {
        let mut registry = MountRegistry::default();
        assert!(registry.register("/docs", DocsMount).is_ok());
        assert!(registry.register("/docs/by-remote", DocsMount).is_ok());
        assert!(registry.register("/docs", DocsMount).is_err());
        assert!(
            registry
                .resolve("/docs/by-remote/item")
                .is_ok_and(|(_, rest)| rest == "item")
        );
        assert!(
            registry
                .resolve("/docs/by-remote-old")
                .is_ok_and(|(_, rest)| rest == "by-remote-old")
        );
        assert!(registry.resolve("/docs-old").is_err());
        assert!(registry.resolve("/docs/../secret").is_err());
    }
}
