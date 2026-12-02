//! App boundary for virtual reads, directory checks and governed writes.

use crate::ShellError;

/// Exact bytes and an optimistic version from the same authorized read.
pub struct Content {
    /// Content bytes without any display truncation marker.
    pub bytes: Vec<u8>,
    /// Version to pass back when appending.
    pub version: Option<String>,
}

/// The app evaluates the composed shell/write permission before a redirect.
pub struct RedirectAuthorization<'a> {
    /// Original command line for policy and audit.
    pub command: &'a str,
    /// Trimmed line used as the replay subject.
    pub subject: &'a str,
    /// Normalized target of this redirect.
    pub path: &'a str,
}

/// A workspace-bound view of the VFS. The app resolves mounts and authorizes
/// operations under the active execution context.
pub trait Filesystem {
    /// Fail before preflight if the binding is absent or mismatched.
    fn assert_bound_workspace(&mut self) -> Result<(), ShellError>;

    /// Confirm the actor can browse a directory.
    fn check_directory(&mut self, path: &str) -> Result<(), ShellError>;

    /// Read full, permission-filtered content within the hard byte ceiling.
    fn read_content(&mut self, path: &str, ceiling: usize) -> Result<Content, ShellError>;

    /// Evaluate the composed permission gate. A pending approval stops the line.
    fn authorize_redirect(&mut self, request: RedirectAuthorization<'_>) -> Result<(), ShellError>;

    /// Write exact bytes after the redirect gate passes. The mount still
    /// applies resource permissions and atomically checks the version.
    fn overwrite(
        &mut self,
        path: &str,
        bytes: &[u8],
        expected_version: Option<&str>,
    ) -> Result<(), ShellError>;
}
