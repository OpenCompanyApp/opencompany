//! Checks legacy ledger fingerprints against the PHP recorder and pins the
//! fingerprint of the current policy.

use opencompany_authz::{VERSION, ledger, policy_hash};
use serde::Deserialize;
use serde_json::Value;

#[derive(Deserialize)]
struct Fixture {
    entries: Vec<Entry>,
}

#[derive(Deserialize)]
struct Entry {
    entry: ledger::LedgerEntry,
    previous_hash: Option<String>,
    redacted_details: Value,
    hash: String,
}

/// Ledger rows name the version and fingerprint that decided them. Pinning both
/// makes a change to the policy tables come with a version bump.
#[test]
fn policy_version_names_one_fingerprint() -> Result<(), Box<dyn std::error::Error>> {
    assert_eq!(
        (VERSION, policy_hash()?.as_str()),
        (
            "2026-12-23.1",
            "1fb1a8fc26a0cbb3d154d47b3635ec2abd3719ef05d98125c63d2513f1d30ac0"
        )
    );
    Ok(())
}

#[test]
fn matches_php_hash_chain() -> Result<(), Box<dyn std::error::Error>> {
    let fixture: Fixture = serde_json::from_str(include_str!(
        "../../../tests/conformance/authorization/php-hashes.fixture"
    ))?;

    // Check genesis and the next entry's dependency on the prior hash.
    let mut previous = None;
    for sample in fixture.entries {
        assert_eq!(sample.previous_hash, previous);
        let mut entry = sample.entry;
        let redacted = ledger::redact_details(&entry.details);
        assert_eq!(redacted, sample.redacted_details);
        assert_eq!(
            ledger::entry_hash(&entry, previous.as_deref())?,
            sample.hash
        );

        // Verification must hash stored details as-is, so tampering with a
        // redacted field is detectable and long strings aren't truncated twice.
        entry.details = redacted;
        assert_eq!(
            ledger::stored_entry_hash(&entry, previous.as_deref())?,
            sample.hash
        );
        entry.details = Value::Null;
        assert_ne!(
            ledger::stored_entry_hash(&entry, previous.as_deref())?,
            sample.hash
        );
        previous = Some(sample.hash);
    }
    Ok(())
}
