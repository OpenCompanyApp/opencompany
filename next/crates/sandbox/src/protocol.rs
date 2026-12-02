//! Length-prefixed frames between the supervisor and the child.
//!
//! Every frame is a four-byte big-endian length followed by that many bytes. Two frames
//! travel to the child on stdin: a small JSON header carrying the payload arguments, then
//! the raw input bytes. One JSON frame travels back on stdout: a [`Response`]. The input
//! and the result stay raw bytes on the wire instead of being wrapped in JSON: base64
//! would inflate a fifty-megabyte document by a third and cost both processes an extra
//! copy under the child's address-space limit.
//!
//! The decoder never allocates past `cap + 4` bytes, whatever the peer sends, and reads a
//! declared length before trusting it, so an oversized frame is refused before its body
//! is buffered. Bytes after the first complete frame are counted, not parsed: a payload
//! that prints to stdout corrupts the stream and the supervisor reports it.

use crate::isolation::IsolationReport;
use crate::payload::PayloadError;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use thiserror::Error;

/// Size of the length prefix.
pub const FRAME_HEADER_BYTES: usize = 4;

/// Largest header the child will accept. Arguments are trusted, small and written by the
/// supervisor; anything bigger is a protocol failure, not a document.
pub const MAX_HEADER_BYTES: u64 = 256 * 1024;

/// Payload error codes that the supervisor itself interprets.
pub mod codes {
    /// The payload's serialized result exceeded `Limits::max_output_bytes`.
    pub const OUTPUT_TOO_LARGE: &str = "output_too_large";
    /// The payload unwound with a Rust panic. `message` holds the panic text.
    pub const PANIC: &str = "panic";
    /// No payload is registered under the requested name.
    pub const UNKNOWN_PAYLOAD: &str = "unknown_payload";
}

/// A frame that violates the wire contract.
#[derive(Clone, Copy, Debug, Error, PartialEq, Eq)]
pub enum FrameError {
    /// The declared frame length exceeds the configured cap.
    #[error("frame of {len} bytes exceeds the {cap}-byte cap")]
    TooLarge { len: usize, cap: usize },
    /// The stream closed before the declared number of bytes arrived.
    #[error("stream ended inside a frame: {have} of {want} bytes arrived")]
    Incomplete { have: usize, want: usize },
}

/// A response frame whose JSON does not follow the envelope shape.
#[derive(Clone, Copy, Debug, Error, PartialEq, Eq)]
#[error("malformed sandbox response: {0}")]
pub struct ProtocolError(pub &'static str);

/// The length prefix for a frame of `payload_len` bytes.
pub fn frame_header(payload_len: usize) -> [u8; FRAME_HEADER_BYTES] {
    // Frames are capped far below u32::MAX on both sides; saturate instead of truncating
    // so a caller bug can never wrap into a plausible small length.
    (payload_len.min(u32::MAX as usize) as u32).to_be_bytes()
}

/// A complete frame: length prefix followed by the payload.
pub fn encode_frame(payload: &[u8]) -> Vec<u8> {
    let mut frame = Vec::with_capacity(FRAME_HEADER_BYTES + payload.len());
    frame.extend_from_slice(&frame_header(payload.len()));
    frame.extend_from_slice(payload);
    frame
}

/// A frame whose payload is `value` serialized as JSON.
pub fn encode_json_frame<T: Serialize>(value: &T) -> Result<Vec<u8>, serde_json::Error> {
    serde_json::to_vec(value).map(|body| encode_frame(&body))
}

fn declared_len(header: &[u8]) -> usize {
    u32::from_be_bytes([header[0], header[1], header[2], header[3]]) as usize
}

/// Incremental reader for one length-prefixed frame with a hard size cap.
#[derive(Debug)]
pub struct FrameDecoder {
    cap: usize,
    header: [u8; FRAME_HEADER_BYTES],
    header_len: usize,
    buffer: Vec<u8>,
    complete: bool,
    trailing: u64,
}

impl FrameDecoder {
    /// A decoder that accepts frames of at most `cap` payload bytes.
    pub fn new(cap: u64) -> Self {
        Self {
            cap: cap.min(u32::MAX as u64) as usize,
            header: [0; FRAME_HEADER_BYTES],
            header_len: 0,
            buffer: Vec::new(),
            complete: false,
            trailing: 0,
        }
    }

    /// Feeds bytes as they arrive and returns the frame once it is complete. Later
    /// chunks only grow [`Self::trailing_bytes`].
    pub fn push(&mut self, mut chunk: &[u8]) -> Result<Option<&[u8]>, FrameError> {
        if self.complete {
            self.trailing += chunk.len() as u64;
            return Ok(None);
        }
        let take = (FRAME_HEADER_BYTES - self.header_len).min(chunk.len());
        self.header[self.header_len..self.header_len + take].copy_from_slice(&chunk[..take]);
        self.header_len += take;
        chunk = &chunk[take..];
        if self.header_len < FRAME_HEADER_BYTES {
            return Ok(None);
        }
        let wanted = declared_len(&self.header);
        if wanted > self.cap {
            return Err(FrameError::TooLarge {
                len: wanted,
                cap: self.cap,
            });
        }

        // Grow only as bytes arrive. A header can never force a large reservation,
        // and geometric growth must stop at the validated frame size.
        let take = (wanted - self.buffer.len()).min(chunk.len());
        let next_len = self.buffer.len() + take;
        if next_len > self.buffer.capacity() {
            let capacity = next_len
                .max(self.buffer.capacity().saturating_mul(2))
                .min(wanted);
            self.buffer.reserve_exact(capacity - self.buffer.len());
        }
        self.buffer.extend_from_slice(&chunk[..take]);
        self.trailing += (chunk.len() - take) as u64;
        self.complete = self.buffer.len() == wanted;
        Ok(self.complete.then_some(self.buffer.as_slice()))
    }

    /// Whether a complete frame has arrived, even after it has been taken.
    pub fn is_complete(&self) -> bool {
        self.complete
    }

    /// Bytes received after the frame.
    pub fn trailing_bytes(&self) -> u64 {
        self.trailing
    }

    /// Takes the completed frame once, leaving the decoder in the completed state.
    pub fn take_frame(&mut self) -> Option<Vec<u8>> {
        if self.complete && self.header_len == FRAME_HEADER_BYTES {
            self.header_len = 0;
            return Some(std::mem::take(&mut self.buffer));
        }
        None
    }

    /// Called at end of stream: a partial frame is a protocol failure.
    pub fn end_of_stream(&self) -> Result<(), FrameError> {
        if !self.complete && self.header_len > 0 {
            let want = if self.header_len < FRAME_HEADER_BYTES {
                FRAME_HEADER_BYTES
            } else {
                FRAME_HEADER_BYTES + declared_len(&self.header)
            };
            return Err(FrameError::Incomplete {
                have: self.header_len + self.buffer.len(),
                want,
            });
        }
        Ok(())
    }
}

/// Outcome of the payload as reported by the child.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    /// `result` holds the payload's value.
    Ok,
    /// `error` describes why the payload failed.
    Error,
}

/// The one JSON frame a child writes before it exits.
#[derive(Debug, Serialize, Deserialize)]
pub struct Response {
    /// Whether the payload succeeded.
    pub status: Status,
    /// The payload's result, present only for [`Status::Ok`].
    #[serde(
        default,
        deserialize_with = "present_value",
        skip_serializing_if = "Option::is_none"
    )]
    pub result: Option<Value>,
    /// The payload failure, present only for [`Status::Error`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<PayloadError>,
    /// Which isolation layers the child managed to apply to itself.
    pub isolation: IsolationReport,
}

/// A present JSON null is a successful value distinct from an absent result.
fn present_value<'de, D: serde::Deserializer<'de>>(input: D) -> Result<Option<Value>, D::Error> {
    Value::deserialize(input).map(Some)
}

impl Response {
    /// A successful response carrying `result`.
    pub fn ok(result: Value, isolation: IsolationReport) -> Self {
        Self {
            status: Status::Ok,
            result: Some(result),
            error: None,
            isolation,
        }
    }

    /// A failed response carrying `error`.
    pub fn failed(error: PayloadError, isolation: IsolationReport) -> Self {
        Self {
            status: Status::Error,
            result: None,
            error: Some(error),
            isolation,
        }
    }

    /// Splits the envelope into the payload outcome and the isolation report, refusing
    /// an envelope whose status and fields disagree.
    pub fn into_outcome(
        self,
    ) -> (
        Result<Result<Value, PayloadError>, ProtocolError>,
        IsolationReport,
    ) {
        let report = self.isolation;
        let outcome = match (self.status, self.result, self.error) {
            (Status::Ok, Some(result), None) => Ok(Ok(result)),
            (Status::Error, None, Some(error)) => Ok(Err(error)),
            (Status::Ok, _, _) => Err(ProtocolError("ok status without a result")),
            (Status::Error, _, _) => Err(ProtocolError("error status without an error")),
        };
        (outcome, report)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn chunked(decoder: &mut FrameDecoder, bytes: &[u8], size: usize) -> Option<Vec<u8>> {
        bytes
            .chunks(size)
            .filter_map(|chunk| decoder.push(chunk).unwrap().map(<[u8]>::to_vec))
            .next()
    }

    #[test]
    fn frame_reassembles_from_arbitrary_chunk_boundaries() {
        let frame = encode_frame(b"hello frame");
        for size in 1..=frame.len() {
            let mut decoder = FrameDecoder::new(1024);
            assert_eq!(
                chunked(&mut decoder, &frame, size).as_deref(),
                Some(b"hello frame".as_slice())
            );
            assert!(decoder.is_complete());
            assert_eq!(decoder.trailing_bytes(), 0);
            decoder.end_of_stream().unwrap();
        }
    }

    #[test]
    fn empty_frame_is_a_complete_frame() {
        let mut decoder = FrameDecoder::new(1024);
        assert_eq!(decoder.push(&encode_frame(b"")).unwrap(), Some(&[][..]));
        assert!(decoder.is_complete());
    }

    #[test]
    fn oversized_frame_is_refused_before_its_body_is_buffered() {
        let mut decoder = FrameDecoder::new(16);
        let error = decoder.push(&encode_frame(&[7; 17])).unwrap_err();
        assert_eq!(error, FrameError::TooLarge { len: 17, cap: 16 });
        // The header alone is enough to refuse: the body never gets buffered.
        let mut decoder = FrameDecoder::new(16);
        let error = decoder.push(&frame_header(1_000_000)).unwrap_err();
        assert_eq!(
            error,
            FrameError::TooLarge {
                len: 1_000_000,
                cap: 16
            }
        );
    }

    #[test]
    fn one_huge_chunk_never_allocates_past_the_cap_and_counts_the_rest() {
        let mut decoder = FrameDecoder::new(8);
        let mut bytes = encode_frame(&[9; 5]);
        bytes.extend_from_slice(&[0; 10_000]);
        assert_eq!(decoder.push(&bytes).unwrap(), Some([9; 5].as_slice()));
        assert_eq!(decoder.trailing_bytes(), 10_000);
        assert!(decoder.buffer.capacity() <= 16, "buffer stayed bounded");
    }

    #[test]
    fn stream_ending_inside_a_frame_is_reported() {
        let mut decoder = FrameDecoder::new(1024);
        assert_eq!(decoder.push(&[0, 0]).unwrap(), None);
        assert_eq!(
            decoder.end_of_stream(),
            Err(FrameError::Incomplete { have: 2, want: 4 })
        );
        let mut decoder = FrameDecoder::new(1024);
        decoder.push(&encode_frame(b"abc")[..5]).unwrap();
        assert_eq!(
            decoder.end_of_stream(),
            Err(FrameError::Incomplete { have: 5, want: 7 })
        );
    }

    #[test]
    fn envelope_round_trips_and_rejects_inconsistent_shapes() {
        let report = IsolationReport::default();
        let ok: Response = serde_json::from_slice(
            &encode_frame(&serde_json::to_vec(&Response::ok(json!({"n": 7}), report)).unwrap())
                [4..],
        )
        .unwrap();
        let (outcome, report_back) = ok.into_outcome();
        assert_eq!(outcome.unwrap().unwrap(), json!({"n": 7}));
        assert_eq!(report_back, report);

        let broken: Response =
            serde_json::from_value(json!({"status": "ok", "isolation": report})).unwrap();
        assert!(broken.into_outcome().0.is_err());
        let broken: Response =
            serde_json::from_value(json!({"status": "error", "isolation": report})).unwrap();
        assert!(broken.into_outcome().0.is_err());
        let failed = Response::failed(PayloadError::new(codes::PANIC, "boom"), report);
        match failed.into_outcome().0.unwrap() {
            Err(error) => assert_eq!(error.code, codes::PANIC),
            Ok(_) => panic!("error status must carry the error"),
        }
    }

    #[test]
    fn null_result_is_distinguished_from_a_missing_result() {
        let response = Response::ok(Value::Null, IsolationReport::default());
        let decoded: Response =
            serde_json::from_slice(&serde_json::to_vec(&response).unwrap()).unwrap();
        assert_eq!(decoded.into_outcome().0.unwrap().unwrap(), Value::Null);
    }

    #[test]
    fn taking_a_frame_does_not_allow_a_second_frame() {
        let mut decoder = FrameDecoder::new(1024);
        let frame = encode_frame(b"");
        decoder.push(&frame).unwrap();
        assert_eq!(decoder.take_frame(), Some(vec![]));
        assert_eq!(decoder.push(&frame).unwrap(), None);
        assert_eq!(decoder.trailing_bytes(), 4);
        assert_eq!(decoder.take_frame(), None);
    }

    #[test]
    fn length_prefix_saturates_instead_of_wrapping() {
        assert_eq!(frame_header(258), [0, 0, 1, 2]);
        assert_eq!(frame_header(usize::MAX), [0xff, 0xff, 0xff, 0xff]);
    }
}
