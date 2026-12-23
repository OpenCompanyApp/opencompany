//! Telegram Mini App initData authentication. Verified fields remain identity
//! hints. Session issuance, replay prevention and workspace membership are app-owned.

use std::{collections::BTreeMap, time::Duration};

use base64::{Engine, engine::general_purpose};
use ed25519_dalek::{Signature, VerifyingKey};
use hmac::{Hmac, KeyInit, Mac};
use serde_json::Value;
use sha2::Sha256;

use crate::Error;

type Params = BTreeMap<String, String>;
type HmacSha256 = Hmac<Sha256>;

/// Telegram publishes different Ed25519 keys for each Bot API environment.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Environment {
    Production,
    Test,
}

/// Verify Bot API initData with the workspace bot token. `now` is trusted Unix
/// time in seconds. Use the original query bytes, never webview initDataUnsafe.
pub fn verify_hmac(input: &str, token: &str, now: i64, max_age: Duration) -> Result<Value, Error> {
    if token.is_empty() {
        return Err(Error::Unauthorized);
    }
    let mut fields = parse(input)?;
    let hash = fields.remove("hash").ok_or(Error::Unauthorized)?;
    let supplied = hex::decode(hash).map_err(|_| Error::Unauthorized)?;
    let mut key = HmacSha256::new_from_slice(b"WebAppData").map_err(|_| Error::Unauthorized)?;
    key.update(token.as_bytes());
    let mut mac = HmacSha256::new_from_slice(&key.finalize().into_bytes())
        .map_err(|_| Error::Unauthorized)?;
    mac.update(check_string(&fields).as_bytes());
    mac.verify_slice(&supplied)
        .map_err(|_| Error::Unauthorized)?;
    finish(fields, now, max_age)
}

/// Verify Telegram's third-party signature without sharing the bot token.
/// Select the environment and bot ID from trusted connection configuration.
pub fn verify_ed25519(
    input: &str,
    bot_id: u64,
    env: Environment,
    now: i64,
    max_age: Duration,
) -> Result<Value, Error> {
    let hex_key = match env {
        Environment::Production => {
            "e7bf03a2fa4602af4580703d88dda5bb59f32ed8b02a56c187fe7d34caed242d"
        }
        Environment::Test => "40055058a4ee38156a06562e52eece92a771bcd8346a8c4615cb7376eddf72ec",
    };
    let mut key = [0; 32];
    hex::decode_to_slice(hex_key, &mut key).map_err(|_| Error::Unauthorized)?;
    let key = VerifyingKey::from_bytes(&key).map_err(|_| Error::Unauthorized)?;
    verify_signature(input, bot_id, &key, now, max_age)
}

/// Check the bot-ID-bound Telegram payload with the selected environment key.
fn verify_signature(
    input: &str,
    bot_id: u64,
    key: &VerifyingKey,
    now: i64,
    max_age: Duration,
) -> Result<Value, Error> {
    let mut fields = parse(input)?;
    fields.remove("hash");
    let signature = fields.remove("signature").ok_or(Error::Unauthorized)?;
    let signature = general_purpose::URL_SAFE_NO_PAD
        .decode(signature.trim_end_matches('='))
        .map_err(|_| Error::Unauthorized)?;
    let signature = Signature::from_slice(&signature).map_err(|_| Error::Unauthorized)?;
    let signed = format!("{bot_id}:WebAppData\n{}", check_string(&fields));
    key.verify_strict(signed.as_bytes(), &signature)
        .map_err(|_| Error::Unauthorized)?;
    finish(fields, now, max_age)
}

/// Reject ambiguous fields before computing the signing string.
fn parse(input: &str) -> Result<Params, Error> {
    let mut fields = BTreeMap::new();
    for (name, value) in form_urlencoded::parse(input.as_bytes()) {
        if name.is_empty()
            || !name.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_')
            || value.contains(['\n', '\r'])
            || value.contains('\u{fffd}')
            || fields
                .insert(name.into_owned(), value.into_owned())
                .is_some()
        {
            return Err(Error::Invalid("ambiguous Mini App fields"));
        }
    }
    Ok(fields)
}

fn check_string(fields: &Params) -> String {
    fields
        .iter()
        .map(|(key, value)| format!("{key}={value}"))
        .collect::<Vec<_>>()
        .join("\n")
}

/// Check freshness only on verified data. Allow 30 seconds for clock skew.
fn finish(fields: Params, now: i64, max_age: Duration) -> Result<Value, Error> {
    let auth_date = fields
        .get("auth_date")
        .and_then(|value| value.parse::<i64>().ok())
        .filter(|date| *date > 0)
        .ok_or(Error::Unauthorized)?;
    let oldest = now.saturating_sub(i64::try_from(max_age.as_secs()).unwrap_or(i64::MAX));
    if auth_date < oldest || auth_date > now.saturating_add(30) {
        return Err(Error::Unauthorized);
    }
    Ok(Value::Object(
        fields
            .into_iter()
            .map(|(name, value)| {
                let value = if matches!(name.as_str(), "user" | "chat" | "receiver") {
                    serde_json::from_str::<Value>(&value)
                        .ok()
                        .filter(|v| v.is_object() || v.is_array())
                        .unwrap_or(Value::Null)
                } else {
                    Value::String(value)
                };
                (name, value)
            })
            .collect(),
    ))
}

#[cfg(test)]
mod tests {
    use ed25519_dalek::{Signer, SigningKey};

    use super::*;

    #[test]
    fn third_party_signature_binds_bot_id_and_freshness() {
        // A synthetic signer exercises the canonical message without a real bot or Telegram key.
        let key = SigningKey::from_bytes(&[3; 32]);
        let signature = key.sign(b"123:WebAppData\nauth_date=100\nquery_id=abc");
        let input = format!(
            "query_id=abc&auth_date=100&hash=untrusted&signature={}",
            general_purpose::URL_SAFE_NO_PAD.encode(signature.to_bytes())
        );
        let age = Duration::from_secs(10);
        assert!(verify_signature(&input, 123, &key.verifying_key(), 110, age).is_ok());
        assert_eq!(
            verify_signature(&input, 321, &key.verifying_key(), 110, age),
            Err(Error::Unauthorized)
        );
        assert_eq!(
            verify_signature(&input, 123, &key.verifying_key(), 111, age),
            Err(Error::Unauthorized)
        );
    }
}
