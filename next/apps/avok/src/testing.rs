//! Application tests share production wiring and use Laravel's parallel database copies.

use std::path::Path;

use laravel::config::Env;
use laravel::foundation::Application;
use laravel_core::config::EnvInternals;

/// Load the test dotenv files with process variables taking precedence.
pub fn environment() -> Env {
    Env::from_testing_dir(Path::new(env!("CARGO_MANIFEST_DIR")))
}

/// Entry point for #[laravel::test]. The base URL is validated before refresh_database
/// can derive or open a numbered test copy.
pub fn create() -> Application {
    let mut env = environment();
    env.set(vec![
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
    crate::app::configure(env)
        .unwrap_or_else(|error| panic!("test configuration failed: {error}"))
        .refresh_database()
        .create()
}
