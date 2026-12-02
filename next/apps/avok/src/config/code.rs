//! Installation-owned path and digest for the isolated mruby subprocess.

use std::path::PathBuf;

use bowerbird_ruby_engine::Client;
use laravel::config::Env;

pub(crate) const RUNTIME: &str = bowerbird_ruby_engine::protocol::PROFILE;

/// Runtime configuration never comes from submitted code or a queue message.
#[derive(Clone)]
pub(crate) struct Code {
    binary: PathBuf,
    expected_sha256: Option<String>,
}

impl Code {
    /// Resolve the PHP-compatible environment settings at app boot.
    pub(crate) fn from_env(env: &Env) -> Self {
        Self {
            binary: env
                .get::<String>("RUBY_ENGINE_BINARY")
                .map_or_else(|| PathBuf::from("bin/ruby-engine"), PathBuf::from),
            expected_sha256: env
                .get::<String>("RUBY_ENGINE_SHA256")
                .filter(|value| !value.is_empty())
                .or_else(|| {
                    std::fs::read_to_string("/usr/local/share/ruby-engine.sha256")
                        .ok()?
                        .split_whitespace()
                        .next()
                        .map(str::to_owned)
                }),
        }
    }

    /// Check the exact installed binary before giving the client permission to
    /// start it. The path is installation-owned and must be immutable to tenants.
    pub(crate) async fn verified(&self) -> laravel::Result<(Client, String)> {
        let path = self.binary.clone();
        let expected = self.expected_sha256.clone();
        tokio::task::spawn_blocking(move || {
            use sha2::{Digest, Sha256};
            let unavailable = || {
                laravel::Error::msg(
                    "The configured Ruby engine is unavailable or failed verification.",
                )
            };
            let path = path.canonicalize().map_err(|_| unavailable())?;
            let bytes = std::fs::read(&path).map_err(|_| unavailable())?;
            let digest = hex::encode(Sha256::digest(bytes));
            if expected.is_some_and(|expected| !digest.eq_ignore_ascii_case(&expected)) {
                return Err(unavailable());
            }
            Ok((Client::new(path).map_err(|_| unavailable())?, digest))
        })
        .await
        .map_err(|_| laravel::Error::msg("Ruby engine verification failed."))?
    }
}
