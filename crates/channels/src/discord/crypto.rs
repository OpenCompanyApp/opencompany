//! Ed25519 verification of Discord's interaction signatures.
//!
//! Discord signs `X-Signature-Timestamp` followed by the raw request body with
//! the application's Ed25519 key. The signature proves the request came from
//! Discord and was not modified; the timestamp check bounds how long a captured
//! request stays usable. Neither check says anything about the user who
//! triggered the interaction.

use std::time::Duration;

use ed25519_dalek::{Signature, VerifyingKey};
use subtle::ConstantTimeEq;

use crate::Error;

/// Header carrying the hex-encoded 64-byte Ed25519 signature.
pub const SIGNATURE_HEADER: &str = "x-signature-ed25519";

/// Header carrying the Unix seconds the signature was created at.
pub const TIMESTAMP_HEADER: &str = "x-signature-timestamp";

/// How far a signature's timestamp may differ from the receiving clock. A
/// verified request outside this window is rejected as a replay.
pub const REPLAY_WINDOW: Duration = Duration::from_secs(300);

/// Decode the application's 32-byte Ed25519 public key from 64 hex characters.
///
/// Fails with [`Error::Invalid`] for any other shape, including a `0x` prefix or
/// whitespace, so a malformed key can never disable verification by being
/// treated as "no key configured".
pub(super) fn key(hex_key: &str) -> Result<VerifyingKey, Error> {
    let bytes = hex::decode(hex_key).map_err(|_| Error::Invalid("Discord public key"))?;
    let bytes: [u8; 32] = bytes
        .try_into()
        .map_err(|_| Error::Invalid("Discord public key"))?;
    VerifyingKey::from_bytes(&bytes).map_err(|_| Error::Invalid("Discord public key"))
}

/// Verify a detached Ed25519 signature over `timestamp || body` with the
/// application's 32-byte Ed25519 public key.
///
/// `signature` is the `X-Signature-Ed25519` header, `timestamp` the
/// `X-Signature-Timestamp` header and `body` the unmodified request bytes. A
/// malformed key or any non-matching signature is [`Error::Unauthorized`], so
/// the caller never distinguishes a bad signature from a bad header.
pub fn verify_signature(
    public_key: &[u8; 32],
    signature: &str,
    timestamp: &str,
    body: &[u8],
) -> Result<(), Error> {
    VerifyingKey::from_bytes(public_key)
        .map_err(|_| Error::Unauthorized)
        .and_then(|key| verify(&key, signature, timestamp, body))
}

/// The adapter's verification path: the key was validated at construction, so
/// only the public header format is checked with early returns. The signature
/// check itself runs in constant time inside `ed25519-dalek`.
pub(super) fn verify(
    public_key: &VerifyingKey,
    signature: &str,
    timestamp: &str,
    body: &[u8],
) -> Result<(), Error> {
    if timestamp.is_empty() || signature.len() != 128 {
        return Err(Error::Unauthorized);
    }
    let bytes = hex::decode(signature).map_err(|_| Error::Unauthorized)?;
    let bytes: [u8; 64] = bytes.try_into().map_err(|_| Error::Unauthorized)?;
    let signature = Signature::from_bytes(&bytes);
    let mut message = Vec::with_capacity(timestamp.len() + body.len());
    message.extend_from_slice(timestamp.as_bytes());
    message.extend_from_slice(body);
    // Strict verification also rejects malleable signatures, so one valid
    // signature per (timestamp, body) pair is accepted.
    public_key
        .verify_strict(&message, &signature)
        .map_err(|_| Error::Unauthorized)
}

/// Accept a signature timestamp only inside [`REPLAY_WINDOW`] of `received_at`.
/// The caller supplies trusted Unix seconds; a non-numeric header never passes.
pub(super) fn fresh(timestamp: &str, received_at: i64) -> bool {
    timestamp
        .parse::<i64>()
        .is_ok_and(|sent| sent.abs_diff(received_at) <= REPLAY_WINDOW.as_secs())
}

/// Compare the bytes of equal-length gateway secrets in constant time.
/// An empty configured secret never matches,
/// so forwarding cannot be enabled by leaving the setting blank.
pub(super) fn secret_matches(configured: &str, presented: &[u8]) -> bool {
    !configured.is_empty() && bool::from(presented.ct_eq(configured.as_bytes()))
}

#[cfg(test)]
mod tests {
    use ed25519_dalek::{Signer, SigningKey};

    use super::*;

    // A synthetic signer exercises verification without a real application key.
    const SEED: [u8; 32] = [0x0c; 32];
    const TIMESTAMP: &str = "1796223600";
    const BODY: &[u8] = br#"{"type":1}"#;

    fn signed(key: &SigningKey, timestamp: &str, body: &[u8]) -> String {
        hex::encode(
            key.sign(format!("{timestamp}{}", String::from_utf8_lossy(body)).as_bytes())
                .to_bytes(),
        )
    }

    #[test]
    fn accepts_the_signers_signature_and_rejects_every_change() {
        let signer = SigningKey::from_bytes(&SEED);
        let public_key = signer.verifying_key();
        let public = public_key.to_bytes();
        let signature = signed(&signer, TIMESTAMP, BODY);
        assert!(verify_signature(&public, &signature, TIMESTAMP, BODY).is_ok());
        assert!(verify_signature(&public, &signature.to_uppercase(), TIMESTAMP, BODY).is_ok());
        assert!(verify(&public_key, &signature, TIMESTAMP, BODY).is_ok());
        for (signature, timestamp, body) in [
            (
                signed(&signer, "1796223601", BODY),
                TIMESTAMP,
                BODY.to_vec(),
            ),
            (signature.clone(), TIMESTAMP, br#"{"type":2}"#.to_vec()),
            (
                signed(&SigningKey::from_bytes(&[7; 32]), TIMESTAMP, BODY),
                TIMESTAMP,
                BODY.to_vec(),
            ),
            (signature[..127].to_owned(), TIMESTAMP, BODY.to_vec()),
            ("zz".repeat(64), TIMESTAMP, BODY.to_vec()),
            (String::new(), TIMESTAMP, BODY.to_vec()),
            (signature, "", BODY.to_vec()),
        ] {
            assert_eq!(
                verify_signature(&public, &signature, timestamp, &body),
                Err(Error::Unauthorized)
            );
        }
    }

    #[test]
    fn replay_window_is_symmetric_and_rejects_non_numeric_timestamps() {
        assert!(fresh("1796223600", 1_796_223_600));
        assert!(fresh("1796223900", 1_796_223_600));
        assert!(fresh("1796223300", 1_796_223_600));
        assert!(!fresh("1796223901", 1_796_223_600));
        assert!(!fresh("1796223299", 1_796_223_600));
        assert!(!fresh("", 1_796_223_600));
        assert!(!fresh("1796223600.0", 1_796_223_600));
    }

    #[test]
    fn configured_secret_must_match_exactly_and_cannot_be_blank() {
        assert!(secret_matches(
            "fixture-gateway-secret",
            b"fixture-gateway-secret"
        ));
        assert!(!secret_matches(
            "fixture-gateway-secret",
            b"Fixture-gateway-secret"
        ));
        assert!(!secret_matches(
            "fixture-gateway-secret",
            b"fixture-gateway-secre"
        ));
        assert!(!secret_matches("fixture-gateway-secret", b""));
        assert!(!secret_matches("", b""));
    }

    #[test]
    fn signs_the_vector_php_verifies_with_libsodium() {
        // The same bytes are checked into tests/conformance/discord/crypto.json.
        // Ed25519 signatures are deterministic, so this pins the vector's origin.
        let signer = SigningKey::from_bytes(&SEED);
        assert_eq!(
            hex::encode(signer.verifying_key().to_bytes()),
            "0b513ad9b4924015ca0902ed079044d3ac5dbec2306f06948c10da8eb6e39f2d"
        );
        assert_eq!(
            signed(&signer, TIMESTAMP, BODY),
            "d8b7501f0f357d6c75715e77b766d9eb4c5732664adbd4bc43dbb04cad21c086ff14a83a5838ad292238f720b90e2e9ce96c764acd4ff1704643967056c5190d"
        );
    }
}
