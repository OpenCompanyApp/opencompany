//! A writer that stops at the output limit.

use std::io::{self, Seek, SeekFrom, Write};

/// An in-memory writer that fails as soon as a write would pass the limit.
///
/// The spreadsheet and document writers produce their zip containers through
/// any [`Write`] and [`Seek`], so this is where the output limit is enforced:
/// an oversized file is refused while it is being produced, not after it has
/// filled memory. A zip writer seeks back to patch the sizes it wrote earlier,
/// so seeking and overwriting inside what was written is allowed; only
/// growth past the limit is not.
pub(crate) struct LimitedWriter {
    buffer: Vec<u8>,
    position: u64,
    limit: u64,
    /// Set once a write was refused. The writer's error travels back wrapped
    /// in the library's own error type, so the reason is kept here as well.
    overflowed: bool,
}

impl LimitedWriter {
    /// A writer that accepts at most `limit` bytes.
    pub(crate) fn new(limit: usize) -> Self {
        Self {
            buffer: Vec::new(),
            position: 0,
            limit: u64::try_from(limit).unwrap_or(u64::MAX),
            overflowed: false,
        }
    }

    /// Whether the limit stopped a write.
    pub(crate) fn overflowed(&self) -> bool {
        self.overflowed
    }

    /// The bytes written before the limit was reached.
    pub(crate) fn into_bytes(self) -> Vec<u8> {
        self.buffer
    }

    /// Refuse a write, and remember why.
    fn refuse(&mut self) -> io::Error {
        self.overflowed = true;
        io::Error::new(
            io::ErrorKind::FileTooLarge,
            "the output exceeded its size limit",
        )
    }
}

impl Write for LimitedWriter {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let length = u64::try_from(buf.len()).map_err(|_| self.refuse())?;
        let end = self.position.saturating_add(length);
        if end > self.limit {
            return Err(self.refuse());
        }
        let end = end as usize;
        if end > self.buffer.len() {
            self.buffer.resize(end, 0);
        }
        let start = self.position as usize;
        self.buffer[start..end].copy_from_slice(buf);
        self.position = end as u64;
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Seek for LimitedWriter {
    fn seek(&mut self, from: SeekFrom) -> io::Result<u64> {
        let base = match from {
            SeekFrom::Start(position) => position as i128,
            SeekFrom::End(offset) => self.buffer.len() as i128 + i128::from(offset),
            SeekFrom::Current(offset) => self.position as i128 + i128::from(offset),
        };
        if base < 0 || base > self.limit as i128 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "a seek left the buffer",
            ));
        }
        // A zip writer never seeks past what it wrote. If one did, the gap
        // would read back as zeros, as it does on a file.
        self.position = base as u64;
        Ok(self.position)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // The limit is inclusive: exactly `limit` bytes pass and one more fails,
    // and a failure is recognisable however the caller wrapped the error.
    #[test]
    fn passes_exactly_the_limit_and_refuses_one_byte_more() {
        let mut writer = LimitedWriter::new(5);
        assert_eq!(writer.write(b"abc").unwrap(), 3);
        assert_eq!(writer.write(b"de").unwrap(), 2);
        assert!(!writer.overflowed());
        assert!(writer.write(b"f").is_err());
        assert!(writer.overflowed());
        assert_eq!(writer.into_bytes(), b"abcde");

        let mut writer = LimitedWriter::new(0);
        assert!(writer.write(b"x").is_err());
        assert!(writer.overflowed());
        assert_eq!(writer.write(b"").unwrap(), 0);
        assert_eq!(writer.into_bytes(), b"");
    }

    // A zip writer seeks back to patch headers. Overwriting must not count
    // towards the limit a second time and must not lose the bytes around it.
    #[test]
    fn overwrites_in_place_when_a_zip_writer_seeks_back() {
        let mut writer = LimitedWriter::new(8);
        writer.write_all(b"headbody").unwrap();
        writer.seek(SeekFrom::Start(1)).unwrap();
        writer.write_all(b"ELLO").unwrap();
        assert!(!writer.overflowed());
        assert_eq!(writer.stream_position().unwrap(), 5);
        writer.seek(SeekFrom::End(-2)).unwrap();
        assert_eq!(writer.stream_position().unwrap(), 6);
        writer.write_all(b"XY").unwrap();
        assert!(!writer.overflowed());
        assert!(writer.write_all(b"Z").is_err());
        assert!(writer.overflowed());
        assert_eq!(writer.into_bytes(), b"hELLOoXY");

        let mut writer = LimitedWriter::new(8);
        assert!(writer.seek(SeekFrom::Start(9)).is_err());
        assert!(writer.seek(SeekFrom::Current(-1)).is_err());
    }
}
