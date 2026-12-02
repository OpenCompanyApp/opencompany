//! CSV and other delimited text: passed through as text.
//!
//! Nothing is parsed. The bytes are decoded (byte-order mark first, then UTF-8, then
//! Windows-1252 for legacy exports) and returned unchanged, so `cat` on a CSV shows the
//! agent the same text a spreadsheet import would see. When the bytes were not UTF-8 a
//! warning names the encoding, because the decoding is a guess for legacy files.
//!
//! NUL characters in the decoded text are refused. UTF-16 input can contain zero bytes.

use crate::error::DocumentError;
use crate::model::{Output, Warning};
use crate::text::decode_text;

pub(crate) fn extract(bytes: &[u8]) -> Result<(Output, Vec<Warning>), DocumentError> {
    let (text, transcoded) = decode_text(bytes);
    if text.contains('\0') {
        return Err(DocumentError::Unsupported {
            reason: "the file is not text: it contains NUL bytes".into(),
        });
    }
    let warnings = transcoded
        .map(|encoding| Warning::transcoded(&encoding))
        .into_iter()
        .collect();
    Ok((
        Output::Text {
            text,
            needs_ocr: false,
            pages: None,
        },
        warnings,
    ))
}
