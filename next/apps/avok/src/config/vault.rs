//! Separate encryption context for persisted connection credentials.

use laravel::config::{Env, app::App};
use laravel::crypt::{Cipher, Encrypter, KeyError};

/// Built from VAULT_KEY, with the same APP_KEY fallback as the PHP vault.
pub struct Vault {
    key: Option<String>,
    cipher: Cipher,
}

impl Vault {
    /// Capture the key independently of Laravel's application encrypter.
    pub fn from_env(env: &Env) -> Self {
        let app = App::from_env(env);
        Self {
            key: env.get("VAULT_KEY").or(app.key),
            cipher: app.cipher,
        }
    }

    /// Build the configured encrypter for vault rows. Application previous-key
    /// rotation does not alter the vault's key ring.
    pub fn encrypter(&self) -> Result<Encrypter, KeyError> {
        Encrypter::from_config(&App {
            key: self.key.clone(),
            cipher: self.cipher,
            ..App::default()
        })
    }
}
