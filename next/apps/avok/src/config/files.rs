//! Installation-owned limits and trusted S3-compatible endpoints.

use laravel::config::Env;

/// Upper transport cap shared with messenger and the Files request parser.
pub const MAX_UPLOAD_BYTES: usize = 100 * 1024 * 1024;

/// Limits for a single upload and total retained bytes per workspace.
#[derive(Clone)]
pub struct FileSettings {
    pub max_upload_bytes: usize,
    pub workspace_quota_bytes: i64,
    pub s3_endpoints: Vec<String>,
}

impl FileSettings {
    /// Read tenant-independent limits. Custom S3 destinations are operator-controlled
    /// because the framework storage client can reach private endpoints.
    pub fn from_env(env: &Env) -> Self {
        Self {
            max_upload_bytes: env
                .get::<usize>("FILES_MAX_UPLOAD_BYTES")
                .unwrap_or(MAX_UPLOAD_BYTES)
                .clamp(1, MAX_UPLOAD_BYTES),
            workspace_quota_bytes: env
                .get::<i64>("FILES_WORKSPACE_QUOTA_BYTES")
                .unwrap_or(10 * 1024 * 1024 * 1024)
                .max(0),
            s3_endpoints: env
                .get::<String>("FILES_S3_ENDPOINTS")
                .unwrap_or_default()
                .split(',')
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(|value| value.trim_end_matches('/').to_owned())
                .collect(),
        }
    }
}
