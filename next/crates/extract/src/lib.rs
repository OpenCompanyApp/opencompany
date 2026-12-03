//! # opencompany-extract
//!
//! Text projections for the binary files that make up most company data, so that an
//! agent without a computer can `cat` them and search inside them.
//!
//! | Kind | Projection |
//! |---|---|
//! | PDF | Reading-order text; `needs_ocr` when the file has no text layer |
//! | DOCX, PPTX | Markdown: headings, lists, tables, notes |
//! | XLSX, XLS, XLSB, ODS | One CSV document per sheet (RFC 4180 quoting) |
//! | CSV | Passed through as text |
//! | PNG, JPEG, GIF, WebP, BMP, TIFF | Format, dimensions, colour type; no EXIF |
//!
//! The server dispatches parsing to an `opencompany-sandbox` child. On Linux, the
//! child applies address-space, CPU and wall-clock limits and a seccomp allowlist.
//! The extraction API reports failures as typed errors.
//!
//! ```no_run
//! use opencompany_extract::{DocumentKind, Extractor, extract_in_sandbox};
//! use opencompany_sandbox::{Limits, Worker};
//!
//! # fn main() -> Result<(), opencompany_extract::ExtractError> {
//! # let bytes_of_a_pdf: Vec<u8> = Vec::new();
//! # let bytes_of_a_workbook: Vec<u8> = Vec::new();
//! let limits = Limits::default();
//! let report = extract_in_sandbox(&bytes_of_a_pdf, DocumentKind::Pdf, &limits)?;
//! println!("{}", report.searchable_text());
//!
//! // With the standalone worker instead of re-executing the server binary:
//! let extractor = Extractor::new(Worker::Binary("/usr/lib/oc/oc-extract-worker".into()));
//! let workbook = extractor.extract(&bytes_of_a_workbook, DocumentKind::Auto, &limits)?;
//! if let opencompany_extract::Output::Sheets { sheets } = workbook.output {
//!     for sheet in sheets {
//!         println!("{}\n{}", sheet.name, sheet.csv);
//!     }
//! }
//! # Ok(())
//! # }
//! ```
//!
//! The host binary routes the sandbox's hidden subcommand to [`run_sandbox_child`]
//! first thing in its `main` (see [`is_sandbox_invocation`]); a deployment that prefers
//! a separate worker ships the `oc-extract-worker` binary instead.
//!
//! ## Caching
//!
//! Every [`Extraction`] carries `content_hash` (SHA-256 of the input),
//! `extractor_version` and a `cache_key` binding the two with the kind. The same bytes
//! always produce the same projection for one version; store projections by
//! `cache_key` and bump [`EXTRACTOR_VERSION`] when the rendering changes. Resource
//! limits are not part of the key: a run either fits its limits or fails, it never
//! returns a different projection.
//!
//! ## What is left out on purpose
//!
//! OCR (the app routes scans to a vision model), thumbnails, EXIF, SmartArt and chart
//! text, legacy `.doc` and `.ppt`, the number display formats of spreadsheets. An
//! [`Extraction`] is a derived, read-only view: it never replaces the original and is
//! served under the original file's permissions.

mod archive;
mod child;
mod csv;
mod detect;
mod docx;
mod error;
mod hash;
mod images;
mod kind;
mod model;
mod pdf;
mod pptx;
mod sandbox;
mod spreadsheet;
#[cfg(test)]
mod tests_support;
mod text;

pub use archive::ArchiveCaps;
pub use child::{PAYLOAD, extract_in_process};
pub use error::{DocumentError, ExtractError};
pub use hash::{EXTRACTOR_VERSION, cache_key, content_hash};
pub use kind::{DocumentKind, Magic, sniff};
pub use model::{Extraction, ExtractionBody, Output, Sheet, Warning};
pub use sandbox::{
    Extractor, extract_in_sandbox, is_sandbox_invocation, register_payload, run_sandbox_child,
};
