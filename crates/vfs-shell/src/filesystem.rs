//! App boundary for virtual reads, directory checks and governed writes.

use crate::{ExecutionMode, IntendedChange, ShellError};

/// Exact bytes and an optimistic version from the same authorized read.
pub struct Content {
    /// Content bytes without any display truncation marker.
    pub bytes: Vec<u8>,
    /// Version to pass back when appending.
    pub version: Option<String>,
}

/// Independent budgets for one display read.
#[derive(Clone, Copy)]
pub struct PageLimits {
    /// Maximum returned records.
    pub entries: usize,
    /// Maximum bytes displayed before any shell truncation marker.
    pub bytes: usize,
    /// Maximum backend rows scanned to fill one page.
    pub scanned: usize,
    /// Ceiling for a full read performed by a fallback adapter.
    pub content: usize,
}

/// Bounds a literal text index lookup used to prioritize a recursive walk.
pub struct LiteralSearch {
    /// Exact text to match.
    pub pattern: String,
    /// Include candidates that differ in case.
    pub ignore_case: bool,
    /// Maximum depth below the requested directory.
    pub max_depth: usize,
    /// Maximum candidates to return.
    pub max_files: usize,
    /// Include entries with names starting with a dot.
    pub hidden: bool,
}

/// One permission-filtered display page. The mount owns its cursor.
pub struct ReadPage {
    /// Unadorned bytes, possibly a prefix of a clipped ordinary file.
    pub bytes: Vec<u8>,
    /// Opaque continuation token, if there is another page.
    pub next_cursor: Option<String>,
    /// Opaque cursor for polling a feed after this page drained it.
    pub poll_cursor: Option<String>,
    /// Records served before this page.
    pub seen_before: usize,
    /// Records returned by this page.
    pub returned: usize,
    /// Full file size where the mount knows it.
    pub total_bytes: Option<usize>,
    /// Whether this ordinary file hit the display byte limit.
    pub clipped: bool,
}

/// The app evaluates the composed shell/write permission before a file mutation.
pub struct WriteAuthorization<'a> {
    /// Dry-run authorization must check visibility and policy without
    /// submitting an approval or committing any effects.
    pub mode: ExecutionMode,
    /// Stable batch item currently staging this mutation, if any.
    pub item_key: Option<&'a str>,
    /// Original command line for policy and audit.
    pub command: &'a str,
    /// Trimmed line used as the replay subject.
    pub subject: &'a str,
    /// Strictest class declared by the commands in the line.
    pub action_class: &'a str,
    /// Normalized target of this mutation.
    pub path: &'a str,
}

/// Type of a visible VFS path.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum FileKind {
    /// Traversable directory.
    Directory,
    /// File or file-like record.
    File,
}

/// Mount-owned listing continuation, after access filtering.
pub struct ListPage {
    /// Entries in the mount's stable paging order.
    pub entries: Vec<Entry>,
    /// Authenticated continuation, if the mount has another page.
    pub next_cursor: Option<String>,
    /// Number of visible entries before this page.
    pub seen_before: usize,
}

/// Permission-filtered result from a mount listing or stat.
pub struct Entry {
    /// Name within the parent directory.
    pub name: String,
    /// Path agents can use for a fresh authorized operation.
    pub path: String,
    /// File or directory type.
    pub kind: FileKind,
    /// Size in bytes, when known without a content read.
    pub size: Option<usize>,
    /// Canonical path used to deduplicate aliases representing one object.
    pub canonical_path: Option<String>,
    /// Current version from the authorized stat.
    pub version: Option<String>,
    /// Capability names exposed by the mount.
    pub capabilities: Vec<String>,
    /// Mount metadata, including MIME type and RFC 3339 modification time.
    pub metadata: serde_json::Map<String, serde_json::Value>,
    /// Recursive scans must not descend into an alias entry they encounter.
    pub alias: bool,
}

/// A virtual mutation staged by the host in the current workspace view.
pub enum Mutation<'a> {
    /// Create a directory and any missing ancestors.
    Directory(&'a str),
    /// Create an empty file without replacing an existing entry.
    Create(&'a str),
    /// Update metadata or create an empty file.
    Touch(&'a str),
    /// Copy an entry to an unoccupied destination.
    Copy {
        /// Authorized source path.
        source: &'a str,
        /// Authorized destination path.
        destination: &'a str,
    },
    /// Move an entry and optionally replace an existing file atomically.
    Move {
        /// Authorized source path.
        source: &'a str,
        /// Authorized destination path.
        destination: &'a str,
        /// Allow replacement of a file at the destination.
        replace: bool,
    },
    /// Remove an entry through the mount's governed deletion path.
    Remove {
        /// Authorized path.
        path: &'a str,
        /// Allow removal of a nonempty directory.
        recursive: bool,
    },
    /// Empty the contents of an existing file.
    Truncate(&'a str),
}

/// Status and canonical path reported by a mount after staging a mutation.
pub struct MutationResult {
    /// Mount status, for example "created" or "trashed".
    pub status: String,
    /// Path reported by the mount.
    pub path: String,
}

/// A workspace-bound view of the VFS. The app resolves mounts and authorizes
/// operations under the active execution context. All mutations and later
/// reads share this adapter. A host can supply a per-run copy-on-write
/// overlay and commit its changes after execution. Commit, rollback, and
/// approval of the completed change set remain host responsibilities.
pub trait Filesystem {
    /// Supply authorized file hints for a literal walk. The executor re-reads
    /// each hint and applies its normal matcher and shared walk budget.
    fn literal_candidates(&mut self, _: &str, _: LiteralSearch) -> Vec<Entry> {
        Vec::new()
    }

    /// Select the run's workspace view before the first command. Accepting
    /// dry-run requires a disposable overlay. Every mutation method stages
    /// into it and later reads see the staged state. Drop or discard the
    /// overlay at the end of the invocation and never commit it.
    fn begin_execution(&mut self, mode: ExecutionMode) -> Result<(), ShellError> {
        if mode == ExecutionMode::DryRun {
            return Err(ShellError::unsupported(
                "This filesystem cannot stage dry-run changes.",
            ));
        }
        Ok(())
    }

    /// Collect all changes staged in the dry-run overlay. The adapter applies
    /// access checks and returns full change evidence, independently of stdout.
    fn intended_changes(&mut self) -> Result<Vec<IntendedChange>, ShellError> {
        Err(ShellError::unsupported(
            "This filesystem cannot report dry-run changes.",
        ))
    }

    /// Discard any dry-run state once the shell has collected the preview,
    /// including when execution fails. A disposable adapter may drop its
    /// overlay with the adapter itself.
    fn discard_preview(&mut self) {}

    /// Tag staged effects with the active batch item. Restore the enclosing
    /// item (or clear the tag) when the item returns.
    fn set_item_key(&mut self, _key: Option<&str>) {}

    /// Fail before preflight if the binding is absent or mismatched.
    fn assert_bound_workspace(&mut self) -> Result<(), ShellError>;

    /// Confirm the actor can browse a directory.
    fn check_directory(&mut self, path: &str) -> Result<(), ShellError>;

    /// Return visible metadata without granting any subsequent operation.
    fn stat(&mut self, path: &str) -> Result<Entry, ShellError>;

    /// List visible immediate children within both returned and scanned limits.
    fn list_bounded(
        &mut self,
        path: &str,
        max_entries: usize,
        max_scanned: usize,
    ) -> Result<Vec<Entry>, ShellError>;

    /// Return a listing page. Mounts with continuations authenticate and
    /// bind the token before using any offset or backend state.
    fn list_page(
        &mut self,
        path: &str,
        limits: PageLimits,
        cursor: Option<&str>,
    ) -> Result<ListPage, ShellError> {
        if cursor.is_some() {
            return Err(crate::paging::invalid_cursor());
        }
        Ok(ListPage {
            entries: self.list_bounded(path, limits.entries.saturating_add(1), limits.scanned)?,
            next_cursor: None,
            seen_before: 0,
        })
    }

    /// The host's current clock, injectable for deterministic shell replay.
    fn now(&self) -> std::time::SystemTime {
        std::time::SystemTime::now()
    }

    /// Identifiers exposed by the virtual environment within this binding.
    fn shell_identity(&self) -> Option<(&str, &str)> {
        None
    }

    /// Authenticate and decode shell-owned continuation state.
    fn open_cursor(&mut self, _cursor: &str) -> Result<crate::CursorPayload, ShellError> {
        Err(crate::paging::invalid_cursor())
    }

    /// Authenticate shell-owned continuation state before giving it to a caller.
    fn seal_cursor(&mut self, _payload: &crate::CursorPayload) -> Result<String, ShellError> {
        Err(ShellError::unsupported(
            "This filesystem cannot issue shell continuation tokens.",
        ))
    }

    /// Read full, permission-filtered content within the hard byte ceiling.
    fn read_content(&mut self, path: &str, ceiling: usize) -> Result<Content, ShellError>;

    /// Mounts authenticate and bind continuations before using their state.
    /// Ordinary files use a single page and take no continuation token.
    fn read_page(
        &mut self,
        path: &str,
        limits: PageLimits,
        cursor: Option<&str>,
    ) -> Result<ReadPage, ShellError> {
        if cursor.is_some() {
            return Err(crate::paging::invalid_cursor());
        }
        let mut bytes = self.read_content(path, limits.content)?.bytes;
        let length = bytes.len();
        bytes.truncate(limits.bytes);
        Ok(ReadPage {
            bytes,
            next_cursor: None,
            poll_cursor: None,
            seen_before: 0,
            returned: 1,
            total_bytes: Some(length),
            clipped: length > limits.bytes,
        })
    }

    /// Evaluate the composed permission gate. A pending approval stops the line.
    fn authorize_write(&mut self, request: WriteAuthorization<'_>) -> Result<(), ShellError>;

    /// Stage a structural mutation in the active overlay. The mount rechecks
    /// source and destination permissions and enforces preconditions
    /// atomically. Remove uses the mount's trash semantics where supported.
    fn mutate(&mut self, _operation: Mutation<'_>) -> Result<MutationResult, ShellError> {
        Err(ShellError::unsupported(
            "This mount does not support this mutation.",
        ))
    }

    /// Supply an unpredictable temporary-name component from the host.
    fn temporary_name_component(&mut self, _length: usize) -> Result<String, ShellError> {
        Err(ShellError::unsupported(
            "This mount cannot allocate temporary names.",
        ))
    }

    /// Stage a typed binary rendering through the host's governed file mount.
    fn write_rendered(
        &mut self,
        _: &str,
        _: Vec<u8>,
        _: String,
        _: Option<String>,
    ) -> Result<MutationResult, ShellError> {
        Err(ShellError::unsupported(
            "This VFS has no render destination.",
        ))
    }

    /// Identify paths where a text transformation writes ordinary file bytes.
    /// Workspace records use their mount's structured or anchored patch API.
    fn is_plain_file_path(&self, path: &str) -> bool {
        path.split('/').nth(1) == Some("files")
    }

    /// Write or stage exact bytes after the shell/write gate passes. The mount still
    /// applies resource permissions and atomically checks the version.
    fn overwrite(
        &mut self,
        path: &str,
        bytes: &[u8],
        expected_version: Option<&str>,
    ) -> Result<(), ShellError>;

    /// Apply or stage a targeted text patch through the app policy and version check.
    fn patch_text(
        &mut self,
        path: &str,
        patch_json: &str,
        expected_version: Option<&str>,
    ) -> Result<(), ShellError>;
}
