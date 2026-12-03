//! PHP credentials and encrypted rows survive the cutover.

use app::config::vault::Vault;
use laravel::{
    config::{Env, app::App},
    crypt::Encrypter,
    hash,
};
use serde::Deserialize;

#[derive(Deserialize)]
struct Fixture {
    app_key: String,
    vault_key: String,
    plaintext: String,
    app_ciphertext: String,
    vault_ciphertext: String,
    password: String,
    bcrypt_hash: String,
}

#[tokio::test]
async fn php_ciphertext_and_password_are_readable_by_rust() {
    let fixture: Fixture = serde_json::from_str(include_str!("fixtures/php-crypto.json")).unwrap();
    let env = Env::from_iter([
        ("APP_KEY", fixture.app_key.as_str()),
        ("VAULT_KEY", fixture.vault_key.as_str()),
    ]);
    let app = Encrypter::from_config(&App::from_env(&env)).unwrap();
    let vault = Vault::from_env(&env).encrypter().unwrap();
    assert_eq!(
        app.decrypt_string(&fixture.app_ciphertext).unwrap(),
        fixture.plaintext
    );
    assert_eq!(
        vault.decrypt_string(&fixture.vault_ciphertext).unwrap(),
        fixture.plaintext
    );
    assert!(app.decrypt_string(&fixture.vault_ciphertext).is_err());
    assert!(vault.decrypt_string(&fixture.app_ciphertext).is_err());
    assert!(fixture.bcrypt_hash.starts_with("$2y$"));
    assert!(hash::check(fixture.password, &fixture.bcrypt_hash).await);
    assert!(!hash::check("wrong-password", &fixture.bcrypt_hash).await);
}
