//! Pure virtual path normalization independent of OS path rules and mounts.

/// Resolve relative input against cwd and collapse dot and empty components.
/// A leading slash always anchors a path at the virtual root.
pub fn normalize_path(path: &str, cwd: &str) -> String {
    let path = path.trim_matches([' ', '\t', '\n', '\r', '\0', '\x0b']);
    let base = if path.starts_with('/') { "" } else { cwd };
    let mut components = Vec::new();
    for component in base.split('/').chain(path.split('/')) {
        match component {
            "" | "." => {}
            ".." => {
                components.pop();
            }
            name => components.push(name),
        }
    }
    format!("/{}", components.join("/"))
}
