//! App boundary for virtual reads, directory checks and governed writes.

use crate::ShellError;

/// Exact bytes and an optimistic version from the same authorized read.
pub struct Content {
    /// Content bytes without any display truncation marker.
    pub bytes: Vec<u8>,
    /// Version to pass back when appending.
    pub version: Option<String>,
}

/// The app evaluates the composed shell/write permission before a file mutation.
pub struct WriteAuthorization<'a> {
    /// Original command line for policy and audit.
    pub command: &'a str,
    /// Trimmed line used as the replay subject.
    pub subject: &'a str,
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
    /// Recursive scans must not descend into an alias entry they encounter.
    pub alias: bool,
}

/// A workspace-bound view of the VFS. The app resolves mounts and authorizes
/// operations under the active execution context.
pub trait Filesystem {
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

    /// Read full, permission-filtered content within the hard byte ceiling.
    fn read_content(&mut self, path: &str, ceiling: usize) -> Result<Content, ShellError>;

    /// Evaluate the composed permission gate. A pending approval stops the line.
    fn authorize_write(&mut self, request: WriteAuthorization<'_>) -> Result<(), ShellError>;

    /// Write exact bytes after the shell/write gate passes. The mount still
    /// applies resource permissions and atomically checks the version.
    fn overwrite(
        &mut self,
        path: &str,
        bytes: &[u8],
        expected_version: Option<&str>,
    ) -> Result<(), ShellError>;

    /// Apply a targeted text patch through the app policy and version check.
    fn patch_text(
        &mut self,
        path: &str,
        patch_json: &str,
        expected_version: Option<&str>,
    ) -> Result<(), ShellError>;
}
