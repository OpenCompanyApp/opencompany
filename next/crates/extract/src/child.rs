//! The sandbox payload, and the in-process extraction it runs.
//!
//! [`extract_in_process`] is the whole extractor in one call: detect the kind, open the
//! container under the archive caps, project the document. It is `pub` because the
//! sandbox child in the host binary must reach it, and for nothing else. **It parses
//! hostile bytes with no memory, CPU or filesystem limit of its own.** The zip and
//! output caps bound what it produces, never what a parser does internally; only the
//! child process provides that. The server process goes through
//! [`crate::Extractor::extract`] or [`crate::extract_in_sandbox`], never here.
//!
//! Panics from third-party parsers are caught and returned as
//! [`DocumentError::ParserPanicked`], so even a caller that ignores the warning above
//! gets an error rather than an unwind through the server.

use crate::archive::{Archive, ArchiveCaps};
use crate::detect;
use crate::error::{DocumentError, ExtractError};
use crate::kind::DocumentKind;
use crate::model::{ExtractionBody, Output, Warning};
use crate::pdf;
use crate::text::OutputBudget;
use opencompany_sandbox::{ChildContext, Limits, PayloadError};
use serde::Deserialize;
use serde_json::Value;
use std::panic::{self, AssertUnwindSafe};

/// Name under which the extractor registers itself with the sandbox.
pub const PAYLOAD: &str = "extract";

/// What the server sends: which kind to assume.
#[derive(Debug, Deserialize)]
struct Request {
    kind: DocumentKind,
}

/// The sandbox entry point. Arguments are the request, input is the document.
pub(crate) fn payload(
    args: &Value,
    input: &[u8],
    context: &ChildContext,
) -> Result<Value, PayloadError> {
    let request: Request = serde_json::from_value(args.clone()).map_err(|error| {
        PayloadError::new(
            "bad_request",
            format!("expected an object with a `kind`: {error}"),
        )
    })?;
    let body = extract_in_process(input, request.kind, &context.limits).map_err(failure)?;
    serde_json::to_value(&body).map_err(|error| PayloadError::new("encode", error.to_string()))
}

/// Carries a document error across the pipe: its text for logs, its data for the
/// server to rebuild the typed error.
fn failure(error: ExtractError) -> PayloadError {
    match error {
        ExtractError::Document(error) => PayloadError::new("document", error.to_string())
            .with_data(serde_json::to_value(&error).unwrap_or(Value::Null)),
        other => PayloadError::new("internal", other.to_string()),
    }
}

/// Extracts `bytes` in the calling process. See the [module](self) documentation: this
/// is the sandbox child's entry point, not an API for the server.
pub fn extract_in_process(
    bytes: &[u8],
    kind: DocumentKind,
    limits: &Limits,
) -> Result<ExtractionBody, ExtractError> {
    let caps = ArchiveCaps::default();
    let kind = match kind {
        DocumentKind::Auto => detect::detect(bytes, caps)?,
        kind => kind,
    };
    let budget = OutputBudget::new(limits.max_output_bytes);
    // The default panic hook has already written the panic and its location to stderr,
    // which the supervisor keeps; the error only needs to say that it happened.
    let parsed = panic::catch_unwind(AssertUnwindSafe(|| project(bytes, kind, budget, caps)));
    parsed.unwrap_or_else(|_| {
        Err(DocumentError::ParserPanicked {
            message: "a parser unwound; the panic is in the worker's stderr".into(),
        }
        .into())
    })
}

fn project(
    bytes: &[u8],
    kind: DocumentKind,
    budget: OutputBudget,
    caps: ArchiveCaps,
) -> Result<ExtractionBody, ExtractError> {
    let (output, warnings): (Output, Vec<Warning>) = match kind {
        DocumentKind::Pdf => (pdf::extract(bytes, budget)?, Vec::new()),
        DocumentKind::Docx => (
            crate::docx::extract(&mut Archive::open(bytes, caps)?, budget)?,
            Vec::new(),
        ),
        DocumentKind::Pptx => crate::pptx::extract(&mut Archive::open(bytes, caps)?, budget)?,
        // Spreadsheets report the format the reader recognised, which may differ from
        // the requested kind (an `.xls` that is really an `.xlsx`, say).
        DocumentKind::Xlsx | DocumentKind::Xls | DocumentKind::Xlsb | DocumentKind::Ods => {
            return crate::spreadsheet::extract(bytes, budget, caps);
        }
        DocumentKind::Csv => crate::csv::extract(bytes)?,
        DocumentKind::Image => (crate::images::extract(bytes)?, Vec::new()),
        DocumentKind::Auto => {
            return Err(DocumentError::Unsupported {
                reason: "the kind was not resolved".into(),
            }
            .into());
        }
    };
    Ok(ExtractionBody {
        kind,
        output,
        warnings,
    })
}
