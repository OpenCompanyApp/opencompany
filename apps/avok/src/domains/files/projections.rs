//! Workspace-local, disposable projections of authorized Files bytes. Keys
//! include the workspace, format, bytes and extractor revision. Cache hits
//! have exactly the same authorization requirement as misses.

use laravel::{cache, time::ToSpan};
use opencompany_extract::{DocumentKind, Extraction};

/// Build a cache key only after the mount authorizes and reads the original.
pub(crate) fn key(workspace: laravel::str::Uuid, bytes: &[u8], kind: DocumentKind) -> String {
    let hash = opencompany_extract::content_hash(bytes);
    format!(
        "files:projection:{workspace}:{}",
        opencompany_extract::cache_key(&hash, kind)
    )
}

/// Read the optional cache. Expiration and cache availability cannot change
/// access to the underlying file.
pub(crate) async fn get(key: &str) -> Option<Extraction> {
    cache::get(key).await.ok().flatten()
}

/// Store a derived report for reuse by other reads in the same workspace.
pub(crate) async fn remember(key: &str, report: &Extraction) {
    let _ = cache::put(key, report, 24.hours()).await;
}
