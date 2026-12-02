//! Incremental SSE and NDJSON framing. HTTP chunks may split UTF-8, line endings, and JSON
//! anywhere. Accumulate bytes before decoding text and bound unbroken records.

use crate::AiError;

const MAX_RECORD: usize = 16 * 1024 * 1024;

#[derive(Default)]
pub(crate) struct Framing {
    ndjson: bool,
    line: Vec<u8>,
    data: Vec<u8>,
    skip_lf: bool,
    first_line: bool,
}

impl Framing {
    pub(crate) fn new(ndjson: bool) -> Self {
        Self {
            ndjson,
            first_line: true,
            ..Self::default()
        }
    }

    /// Consume one HTTP chunk and return complete payloads. SSE metadata and comments
    /// are ignored because the upstream JSON envelope carries the event type.
    pub(crate) fn push(&mut self, bytes: &[u8]) -> Result<Vec<Vec<u8>>, AiError> {
        let mut frames = Vec::new();
        let mut bytes = bytes;
        while !bytes.is_empty() {
            if std::mem::take(&mut self.skip_lf) && bytes.first() == Some(&b'\n') {
                bytes = &bytes[1..];
                continue;
            }
            let end = bytes
                .iter()
                .position(|byte| matches!(byte, b'\r' | b'\n'))
                .unwrap_or(bytes.len());
            extend(&mut self.line, &bytes[..end])?;
            if end == bytes.len() {
                break;
            }
            if let Some(frame) = self.end_line()? {
                frames.push(frame);
            }
            self.skip_lf = bytes[end] == b'\r';
            bytes = &bytes[end + 1..];
        }
        Ok(frames)
    }

    /// NDJSON permits a final row without a newline. SSE only dispatches at a blank line.
    pub(crate) fn finish(&mut self) -> Result<Option<Vec<u8>>, AiError> {
        if self.ndjson {
            self.end_line()
        } else if !self.line.is_empty() || !self.data.is_empty() {
            Err(AiError::Interrupted)
        } else {
            Ok(None)
        }
    }

    fn end_line(&mut self) -> Result<Option<Vec<u8>>, AiError> {
        let line = if std::mem::take(&mut self.first_line) {
            self.line
                .strip_prefix(b"\xef\xbb\xbf")
                .unwrap_or(&self.line)
        } else {
            &self.line
        };
        let frame = if self.ndjson {
            (!line.iter().all(u8::is_ascii_whitespace)).then(|| line.to_vec())
        } else if line.is_empty() && !self.data.is_empty() {
            self.data.pop();
            Some(std::mem::take(&mut self.data))
        } else {
            if line == b"data" {
                extend(&mut self.data, b"\n")?;
            } else if let Some(data) = line.strip_prefix(b"data:") {
                extend(&mut self.data, data.strip_prefix(b" ").unwrap_or(data))?;
                extend(&mut self.data, b"\n")?;
            }
            None
        };
        self.line.clear();
        Ok(frame)
    }
}

fn extend(buffer: &mut Vec<u8>, bytes: &[u8]) -> Result<(), AiError> {
    if buffer.len().saturating_add(bytes.len()) > MAX_RECORD {
        return Err(AiError::Protocol("stream record exceeds size limit"));
    }
    buffer.extend_from_slice(bytes);
    Ok(())
}
