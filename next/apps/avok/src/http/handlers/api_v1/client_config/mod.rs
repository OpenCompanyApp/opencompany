//! Public boot settings for clients that have not yet signed in.

use laravel::{config::Env, container::Inject, http::Json};
use serde::Serialize;

use crate::{http::handlers::spa::Spa, models::client_config};

/// Operator-controlled, non-secret settings advertised to the SPA.
pub(crate) struct ClientSettings {
    version: String,
    realtime_url: String,
}

impl ClientSettings {
    /// Capture the release identifier and realtime collection URL. The client
    /// appends the workspace ID and stream suffix from the wire contract.
    pub(crate) fn from_env(env: &Env) -> Self {
        Self {
            version: env
                .get("APP_VERSION")
                .unwrap_or_else(|| env!("CARGO_PKG_VERSION").into()),
            realtime_url: env
                .get("REALTIME_STREAM_URL")
                .unwrap_or_else(|| "/api/v1/workspaces/".into()),
        }
    }
}

/// Workspace API upload limit advertised to clients.
pub(crate) const MAX_FILE_SIZE_BYTES: u64 = crate::config::files::MAX_UPLOAD_BYTES as u64;

/// The ClientConfig resource in the client-config OpenAPI area.
#[derive(Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) struct ClientConfig {
    app_name: String,
    version: String,
    spa_base_path: String,
    auth: AuthConfig,
    realtime: RealtimeConfig,
    uploads: UploadConfig,
}

#[derive(Serialize)]
struct AuthConfig {
    setup_required: bool,
    registration_open: bool,
    password_reset_enabled: bool,
    email_verification_required: bool,
}

/// Realtime transport advertised by the Rust backend.
#[derive(Serialize)]
#[serde(tag = "driver", rename_all = "snake_case")]
enum RealtimeConfig {
    Stream { url: String },
}

#[derive(Serialize)]
struct UploadConfig {
    max_file_size_bytes: u64,
}

/// Publish the app boot settings and installation-level onboarding flags.
pub(crate) async fn show(
    settings: Inject<ClientSettings>,
    spa: Inject<Spa>,
    files: Inject<crate::config::files::FileSettings>,
) -> laravel::Result<Json<ClientConfig>> {
    let (setup_required, registration_open) = client_config::account_flags().await?;
    Ok(Json(ClientConfig {
        app_name: laravel::config().app.name.clone(),
        version: settings.version.clone(),
        spa_base_path: spa.base_path().to_owned(),
        auth: AuthConfig {
            setup_required,
            registration_open,
            password_reset_enabled: true,
            email_verification_required: true,
        },
        realtime: RealtimeConfig::Stream {
            url: settings.realtime_url.clone(),
        },
        uploads: UploadConfig {
            max_file_size_bytes: files.max_upload_bytes as u64,
        },
    }))
}
