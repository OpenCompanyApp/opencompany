//! Origins that may call the API from a browser.

use laravel::{
    config::{
        self, Env,
        cors::{Allowed, Cors},
    },
    http::HeaderValue,
};

use crate::http::middleware::{list, parse_origin};

#[config::section]
fn cors(env: &Env) -> Cors {
    Cors {
        paths: vec!["api/v1".into(), "api/v1/*".into()],
        // Startup already refused an invalid list, so the fallback of no origins is never used.
        origins: Allowed::Only(allowed_origins(env).unwrap_or_default()),
        ..Cors::default()
    }
}

/// Parse the exact origins from the environment. The error never repeats a raw value.
pub(crate) fn allowed_origins(env: &Env) -> Result<Vec<HeaderValue>, &'static str> {
    list(env, "CORS_ALLOWED_ORIGINS")
        .iter()
        .map(|value| {
            parse_origin(value, true)
                .and_then(|url| url.origin().ascii_serialization().parse().ok())
                .ok_or("CORS_ALLOWED_ORIGINS must contain exact HTTP(S) origins.")
        })
        .collect()
}
