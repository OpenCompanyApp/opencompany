//! Zip containers under caps: the zip-bomb protection.
//!
//! Every Office and OpenDocument format is a zip, and a zip can claim anything in its
//! headers. The protections here are therefore measured on the bytes that actually
//! come out of the decompressor, never on what the archive says about itself:
//!
//! - **entry count** — checked against the central directory before anything is read;
//! - **decompressed size** — every entry is streamed through a reader that stops one
//!   byte past its budget, so a header that under-reports cannot smuggle more through;
//!   the budget is shared by the whole archive, so many medium entries cannot sum past it;
//! - **compression ratio** — measured after decompression; an entry that expanded more
//!   than [`ArchiveCaps::max_compression_ratio`] is refused even when it stayed under
//!   the size budget.
//!
//! Formats this crate parses itself (docx, pptx) read their parts through [`Archive`],
//! so the caps apply directly. Spreadsheets are read by a library that opens the
//! container on its own, so [`Archive::preflight`] first streams every entry through
//! the same caps and refuses the file before the library sees it. Beyond all of this
//! the sandbox's address-space and CPU limits remain as the last line.
//!
//! Nested archives are not expanded by anything here, so a zip inside a zip is just an
//! entry of some size and ratio like any other.

use crate::error::{DocumentError, malformed};
use std::io::{Cursor, Read};
use zip::ZipArchive;

/// Caps on one zip container.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ArchiveCaps {
    /// Most entries a container may hold, directories included.
    pub max_entries: usize,
    /// Most decompressed bytes the container may yield in total.
    pub max_decompressed_bytes: u64,
    /// Most an entry may expand relative to its compressed size (`1000` means 1000:1).
    pub max_compression_ratio: u64,
}

impl Default for ArchiveCaps {
    /// Caps that every legitimate Office document of the sandbox's input size stays
    /// well inside.
    fn default() -> Self {
        Self {
            // Word, PowerPoint and Excel files hold a few hundred entries at most.
            max_entries: 10_000,
            // A 64 MiB input (the default input cap) does not legitimately expand past
            // this before the parser's own memory would be the problem.
            max_decompressed_bytes: 128 * 1024 * 1024,
            // DEFLATE cannot expand beyond roughly 1032:1 in one layer, and a workbook
            // with a million padded empty rows legitimately reaches several hundred to
            // one. The cap sits just under the physical maximum; the size budget above
            // is what actually bounds the work.
            max_compression_ratio: 1000,
        }
    }
}

/// An open zip container that enforces [`ArchiveCaps`] on every read.
pub(crate) struct Archive<'a> {
    zip: ZipArchive<Cursor<&'a [u8]>>,
    caps: ArchiveCaps,
    /// What is left of `max_decompressed_bytes` for this container.
    remaining: u64,
}

impl<'a> Archive<'a> {
    /// Opens the container and refuses it when it holds too many entries.
    pub(crate) fn open(bytes: &'a [u8], caps: ArchiveCaps) -> Result<Self, DocumentError> {
        let zip = ZipArchive::new(Cursor::new(bytes))
            .map_err(|error| malformed("the zip container could not be read", &error))?;
        // The ZIP reader indexes members by name. Reject duplicates so the count and
        // preflight cover every central directory entry.
        if zip.has_duplicate_names() {
            return Err(DocumentError::Malformed {
                detail: "the zip container has duplicate entry names".into(),
            });
        }
        let count = zip.len();
        if count > caps.max_entries {
            return Err(DocumentError::TooManyEntries {
                count,
                limit: caps.max_entries,
            });
        }
        Ok(Self {
            zip,
            caps,
            remaining: caps.max_decompressed_bytes,
        })
    }

    /// Whether an entry with exactly this name exists.
    pub(crate) fn contains(&self, name: &str) -> bool {
        self.index_of(name).is_some()
    }

    /// Reads one entry in full under every cap. `None` when the entry is absent.
    pub(crate) fn read(&mut self, name: &str) -> Result<Option<Vec<u8>>, DocumentError> {
        self.read_capped(name, self.caps.max_decompressed_bytes)
    }

    /// Reads one entry with a tighter per-entry cap, for small control parts.
    pub(crate) fn read_capped(
        &mut self,
        name: &str,
        cap: u64,
    ) -> Result<Option<Vec<u8>>, DocumentError> {
        let Some(index) = self.index_of(name) else {
            return Ok(None);
        };
        let mut out = Vec::new();
        self.drain(index, cap, |chunk| out.extend_from_slice(chunk))?;
        Ok(Some(out))
    }

    /// Streams every entry through the caps and keeps nothing. Call it before handing
    /// the bytes to a library that opens the container on its own.
    pub(crate) fn preflight(&mut self) -> Result<(), DocumentError> {
        let count = self.zip.len();
        for index in 0..count {
            self.drain(index, self.caps.max_decompressed_bytes, |_| {})?;
        }
        Ok(())
    }

    fn index_of(&self, name: &str) -> Option<usize> {
        self.zip.index_for_name_raw(name.as_bytes())
    }

    /// Decompresses entry `index`, passing every chunk to `push`, and enforces the caps
    /// on what actually comes out. Returns the decompressed length.
    fn drain(
        &mut self,
        index: usize,
        per_entry_cap: u64,
        mut push: impl FnMut(&[u8]),
    ) -> Result<u64, DocumentError> {
        let entry = self
            .zip
            .by_index_data(index)
            .map_err(|error| malformed("a zip entry could not be opened", &error))?;
        // Entry names come from the file and end up in errors; keep them lossy and
        // bounded so a hostile name cannot bloat a message.
        let raw = entry.name_raw();
        let name: String = String::from_utf8_lossy(&raw[..raw.len().min(256)]).into_owned();
        if entry.encrypted() {
            return Err(DocumentError::Encrypted);
        }
        let declared = entry.size();
        let compressed = entry.compressed_size();
        let limit = per_entry_cap.min(self.remaining);
        let too_large = || {
            if limit == per_entry_cap {
                DocumentError::EntryTooLarge {
                    entry: name.clone(),
                    limit: per_entry_cap,
                }
            } else {
                DocumentError::ArchiveTooLarge {
                    limit: self.caps.max_decompressed_bytes,
                }
            }
        };
        // The header is a claim, not a measurement: refuse an absurd one up front, but
        // still count the real output below.
        if declared > limit {
            return Err(too_large());
        }
        let file = self
            .zip
            .by_index(index)
            .map_err(|error| malformed("a zip entry could not be opened", &error))?;
        // Read one byte past the budget so an overflow is observed, then stop.
        let mut reader = file.take(limit.saturating_add(1));
        let mut buffer = [0u8; 16 * 1024];
        let mut total: u64 = 0;
        loop {
            let read = reader.read(&mut buffer).map_err(|error| {
                malformed(&format!("entry `{name}` could not be decompressed"), &error)
            })?;
            if read == 0 {
                break;
            }
            total += read as u64;
            if total > limit {
                return Err(too_large());
            }
            if total > compressed.saturating_mul(self.caps.max_compression_ratio) {
                return Err(DocumentError::CompressionRatio {
                    entry: name,
                    ratio: total.checked_div(compressed).unwrap_or(u64::MAX),
                    limit: self.caps.max_compression_ratio,
                });
            }
            push(&buffer[..read]);
        }
        self.remaining -= total;
        Ok(total)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests_support::{deflated, stored};

    const KIB: u64 = 1024;
    const MIB: u64 = 1024 * KIB;

    fn caps(entries: usize, bytes: u64, ratio: u64) -> ArchiveCaps {
        ArchiveCaps {
            max_entries: entries,
            max_decompressed_bytes: bytes,
            max_compression_ratio: ratio,
        }
    }

    fn open(bytes: &[u8], caps: ArchiveCaps) -> Archive<'_> {
        Archive::open(bytes, caps).unwrap()
    }

    /// Rewrites every size field (local and central) of a single-entry container, the
    /// way a bomb's header lies about how much it holds.
    fn under_report(bytes: &mut [u8], size: u32) {
        for signature in [b"PK\x03\x04".as_slice(), b"PK\x01\x02"] {
            let at = bytes
                .windows(4)
                .position(|window| window == signature)
                .unwrap_or_else(|| panic!("missing {signature:?}"));
            let (compressed, uncompressed) = match signature {
                b"PK\x03\x04" => (at + 18, at + 22),
                _ => (at + 20, at + 24),
            };
            bytes[compressed..compressed + 4].copy_from_slice(&size.to_le_bytes());
            bytes[uncompressed..uncompressed + 4].copy_from_slice(&size.to_le_bytes());
        }
    }

    // Each cap is enforced on what the archive really holds, whatever its headers say.
    #[test]
    fn entry_count_is_checked_before_anything_is_read() {
        let bytes = stored(&[("a", b""), ("b", b""), ("c", b"")]);
        assert_eq!(
            Archive::open(&bytes, caps(2, MIB, 1000)).err(),
            Some(DocumentError::TooManyEntries { count: 3, limit: 2 })
        );
        assert!(open(&bytes, caps(3, MIB, 1000)).read("b").is_ok());
    }

    #[test]
    fn a_lying_header_cannot_smuggle_bytes_past_the_size_budget() {
        let mut bytes = deflated(&[("bomb", &vec![0u8; 256 * KIB as usize])]);
        under_report(&mut bytes, 100);
        // The ZIP reader rejects the mismatch even when the declared size fits.
        let mut archive = open(&bytes, caps(10, 64 * KIB, u64::MAX));
        assert!(matches!(
            archive.read("bomb"),
            Err(DocumentError::Malformed { .. })
        ));
    }

    #[test]
    fn the_size_budget_is_shared_by_the_whole_archive() {
        let bytes = deflated(&[
            ("one", &vec![1u8; 40 * KIB as usize]),
            ("two", &vec![2u8; 40 * KIB as usize]),
        ]);
        let mut archive = open(&bytes, caps(10, 64 * KIB, u64::MAX));
        assert_eq!(archive.read("one").unwrap().unwrap().len(), 40 * 1024);
        assert_eq!(
            archive.read("two"),
            Err(DocumentError::ArchiveTooLarge { limit: 64 * KIB })
        );
        // A tighter per-entry cap names the entry and the cap that was exceeded.
        let mut archive = open(&bytes, caps(10, MIB, u64::MAX));
        assert_eq!(
            archive.read_capped("one", 16 * KIB),
            Err(DocumentError::EntryTooLarge {
                entry: "one".into(),
                limit: 16 * KIB
            })
        );
    }

    #[test]
    fn a_high_compression_ratio_is_refused_even_under_the_size_cap() {
        let zeros = vec![0u8; 64 * KIB as usize];
        let bytes = deflated(&[("pad", &zeros)]);
        let mut archive = open(&bytes, caps(10, MIB, 100));
        assert!(matches!(
            archive.read("pad"),
            Err(DocumentError::CompressionRatio { ref entry, ratio, limit: 100 }) if entry == "pad" && ratio > 100
        ));
        assert_eq!(
            open(&bytes, caps(10, MIB, 2000))
                .read("pad")
                .unwrap()
                .unwrap(),
            zeros
        );
    }

    // Spreadsheets are read by a library that opens the container itself; the preflight
    // is the only thing standing between it and a bomb.
    #[test]
    fn preflight_streams_every_entry_under_the_caps() {
        let bytes = deflated(&[("small", b"ok"), ("bomb", &vec![7u8; 128 * KIB as usize])]);
        assert_eq!(
            open(&bytes, caps(10, 64 * KIB, u64::MAX)).preflight(),
            Err(DocumentError::ArchiveTooLarge { limit: 64 * KIB })
        );
        assert!(matches!(
            open(&bytes, caps(10, MIB, 100)).preflight(),
            Err(DocumentError::CompressionRatio { .. })
        ));
        open(&bytes, caps(10, MIB, 2000)).preflight().unwrap();
        // The budget is shared: two small bytes first, then an entry that no longer fits.
        assert_eq!(
            open(&bytes, caps(10, 64 * KIB + 2, 2000)).preflight(),
            Err(DocumentError::ArchiveTooLarge {
                limit: 64 * KIB + 2
            })
        );
        assert_eq!(
            open(&bytes, caps(10, 128 * KIB, 2000)).read("small"),
            Ok(Some(b"ok".to_vec()))
        );
    }

    #[test]
    fn missing_encrypted_and_corrupt_entries_are_told_apart() {
        let plain = stored(&[("a", b"hello")]);
        let mut archive = open(&plain, caps(10, MIB, 1000));
        assert_eq!(archive.read("nope"), Ok(None));
        assert_eq!(
            archive.read_capped("a", 4),
            Err(DocumentError::EntryTooLarge {
                entry: "a".into(),
                limit: 4
            })
        );

        // General-purpose bit 0 of the central directory marks the entry encrypted.
        let mut encrypted = stored(&[("secret", b"hello")]);
        let central = encrypted
            .windows(4)
            .position(|w| w == b"PK\x01\x02")
            .unwrap();
        encrypted[central + 8] |= 0x01;
        let error = open(&encrypted, caps(10, MIB, 1000))
            .read("secret")
            .unwrap_err();
        assert_eq!(error, DocumentError::Encrypted);

        // A stored entry whose data no longer matches its checksum.
        let mut corrupt = stored(&[("a", b"hello")]);
        let data = corrupt.windows(5).position(|w| w == b"hello").unwrap();
        corrupt[data] = b'x';
        let error = open(&corrupt, caps(10, MIB, 1000)).read("a").unwrap_err();
        assert!(matches!(error, DocumentError::Malformed { .. }), "{error}");
    }

    #[test]
    fn a_container_that_is_not_a_zip_is_malformed() {
        assert!(matches!(
            Archive::open(b"not a zip", caps(10, MIB, 1000)),
            Err(DocumentError::Malformed { .. })
        ));
        let simple = stored(&[("a", b"x")]);
        let archive = open(&simple, caps(10, MIB, 1000));
        assert!(archive.contains("a") && !archive.contains("b"));
    }
}
