//! Application tests share production wiring and use Laravel's parallel database copies.

use std::path::Path;

use laravel::config::Env;
use laravel::foundation::{Application, ApplicationBuilder};
use laravel_core::config::EnvInternals;

/// Load the test dotenv files with process variables taking precedence, then
/// replace or add the given variables.
pub fn environment(vars: Vec<(String, String)>) -> Env {
    let mut env = Env::from_testing_dir(Path::new(env!("CARGO_MANIFEST_DIR")));
    env.set(vars);
    env
}

/// Entry point for #[laravel::test]. The base URL is validated before refresh_database
/// can derive or open a numbered test copy.
pub fn configure() -> ApplicationBuilder {
    let env = environment(vec![
        ("APP_ENV".into(), "testing".into()),
        ("APP_URL".into(), "http://localhost".into()),
        ("QUEUE_CONNECTION".into(), "sync".into()),
        ("CACHE_STORE".into(), "memory".into()),
        ("SESSION_DRIVER".into(), "memory".into()),
        ("BCRYPT_ROUNDS".into(), "4".into()),
        (
            "APP_KEY".into(),
            laravel::crypt::Encrypter::generate_key(laravel::crypt::Cipher::Aes256Cbc),
        ),
    ]);
    crate::app::configure(env).unwrap_or_else(|error| panic!("test configuration failed: {error}"))
}

/// Use the production routes with a rollback transaction per test.
pub fn create() -> Application {
    configure().refresh_database().create()
}

/// Seed the web identity for a request using Laravel's `with_session` helper.
pub fn acting_as(user_id: &str) -> serde_json::Value {
    let key = laravel::crypt::Encrypter::from_config(&laravel::config().app)
        .expect("test application key");
    let fingerprint = laravel_core::crypt::hmac::sign(key.key(), [b"".as_slice()]);
    serde_json::json!({crate::http::auth::SESSION_KEY: {"id": user_id, "fingerprint": fingerprint}})
}
