//! Compatibility for historical avatar URLs. All other storage reads require
//! an authorized Files, message or document endpoint.

use laravel::{
    routing::Params,
    storage::{self, FileResponse},
};

/// Serve only generated SVGs from the legacy public avatar directory.
/// An explicit storage route prevents the SPA's static fallback from reaching
/// a historical public/storage symlink.
pub(crate) async fn avatar(Params(path): Params<String>) -> laravel::Result<FileResponse> {
    let avatar = path
        .strip_prefix("avatars/")
        .and_then(|path| path.strip_suffix(".svg"))
        .filter(|id| {
            (1..=255).contains(&id.len())
                && id
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
        })
        .ok_or_else(|| laravel::abort(404))?;
    Ok(storage::disk("public")?
        .response(&format!("avatars/{avatar}.svg"))?
        .content_type("image/svg+xml"))
}
