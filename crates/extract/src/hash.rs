//! Content hashes and cache keys.
//!
//! Extractions are deterministic in their input: the same bytes and the same extractor
//! version always produce the same projection. The app therefore caches by
//! [`cache_key`], which covers the input bytes (through [`content_hash`]), the resolved
//! kind and the extractor version. Bumping [`EXTRACTOR_VERSION`] is what invalidates
//! every cached projection after a change in how text is rendered; resource limits are
//! deliberately not part of the key, because a run either fits its limits or fails
//! outright, never returning a different projection.
//!
//! Hashing is the one place where the server process reads every input byte on purpose:
//! a SHA-256 pass is a linear scan with no parser in it.

use crate::kind::DocumentKind;
use sha2::{Digest, Sha256};

/// Version of the extraction logic. Bump when the same input would produce a different
/// [`crate::Extraction`], so cached projections are recomputed.
pub const EXTRACTOR_VERSION: u32 = 1;

/// Lower-case hex SHA-256 of the input bytes.
pub fn content_hash(bytes: &[u8]) -> String {
    hex(&Sha256::digest(bytes))
}

/// The cache key for an extraction of `content_hash` as `kind`.
pub fn cache_key(content_hash: &str, kind: DocumentKind) -> String {
    let mut hasher = Sha256::new();
    hasher.update(b"opencompany-extract/v");
    hasher.update(EXTRACTOR_VERSION.to_string());
    hasher.update(b"/");
    hasher.update(kind.as_str());
    hasher.update(b"/");
    hasher.update(content_hash.as_bytes());
    hex(&hasher.finalize())
}

/// Lower-case hex encoding of raw digest bytes.
fn hex(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        out.push(DIGITS[(byte >> 4) as usize] as char);
        out.push(DIGITS[(byte & 0x0f) as usize] as char);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    // Pinned against the published SHA-256 test vectors: the app stores these hashes.
    #[test]
    fn content_hash_matches_sha_256() {
        assert_eq!(
            content_hash(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            content_hash(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(hex(&[0x00, 0x0f, 0xf0, 0xff]), "000ff0ff");
    }

    // The same bytes extracted as different kinds are different projections (a zip of
    // XML is a docx or a pptx), so the kind is part of the key.
    #[test]
    fn cache_key_differs_by_kind_and_by_content() {
        let hash = content_hash(b"abc");
        let key = cache_key(&hash, DocumentKind::Pdf);
        assert_eq!(key.len(), 64);
        assert_eq!(key, cache_key(&hash, DocumentKind::Pdf), "deterministic");
        assert_ne!(key, cache_key(&hash, DocumentKind::Docx));
        assert_ne!(key, cache_key(&content_hash(b"abd"), DocumentKind::Pdf));
    }
}
