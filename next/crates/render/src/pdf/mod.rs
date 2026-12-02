//! Typst to PDF, compiled from memory with no network and no file system.
//!
//! [`compile`] typesets one Typst source into a PDF. The source is the main
//! file, `/main.typ`. Everything else the document may read comes from the same
//! [`PdfInput`]:
//!
//! - `data`, a JSON value, is written to `/data.json` for `json("data.json")`.
//! - `files` are extra virtual files: `#include "chapter.typ"`,
//!   `image("logo.png")`, CSV, YAML, TOML, XML and CBOR data, bibliographies.
//! - `inputs` are the strings `sys.inputs` exposes.
//!
//! The document sees nothing beyond that and the bundled fonts. Packages such
//! as `@preview/tablex` are refused, because fetching one needs the network;
//! a template that depends on one has to receive its files as inputs instead.
//! The bundled Open Sans, DejaVu Sans Mono and New Computer Modern Math cover
//! body text, code and equations respectively.
//!
//! # Reproducibility
//!
//! The crate has no clock. `datetime.today()` returns the request's `today`,
//! and is an error when the request has none. The
//! PDF creation date is `creation_date`, unless the document sets its own with
//! `set document(date: ..)`; without either the PDF carries no date. The same
//! request produces the same bytes.
//!
//! # Process lifetime
//!
//! Typst interns every virtual path a document mentions for the life of the
//! process, in a space of 65 535 names. A hostile source that invents more
//! paths than that makes the typesetter panic; [`compile`] turns that panic
//! into [`PdfError::Internal`] instead of letting it escape, but afterwards
//! Typst is unusable in that process. That is one reason the application runs
//! renders in a sandboxed child that exits after each job.

use std::collections::BTreeMap;
use std::panic::{AssertUnwindSafe, catch_unwind};

use base64::Engine as _;
use serde::{Deserialize, Serialize};
use typst::diag::SourceDiagnostic;
use typst::foundations::{Datetime, Dict, Str, Value};
use typst::layout::{Frame, FrameItem};
use typst_layout::PagedDocument;

use crate::date::{Date, DateTime};
use crate::diag::Diagnostic;
use crate::fonts::Fonts;
use crate::limits::{LimitError, Limits};

mod json;
mod world;

use world::SandboxWorld;

/// Virtual path of the main source file.
pub const MAIN_PATH: &str = "/main.typ";
/// Virtual path where the request's JSON data is written.
pub const DATA_PATH: &str = "/data.json";
/// Files one render accepts, including the two the renderer provides.
pub const MAX_INPUT_FILES: usize = 4096;

/// One Typst document to compile.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct PdfInput {
    /// Source text of the main file, compiled as [`MAIN_PATH`].
    pub source: String,
    /// JSON data for the template, written to [`DATA_PATH`]. A present
    /// `null` still creates the file.
    #[serde(
        default,
        deserialize_with = "present_json",
        skip_serializing_if = "Option::is_none"
    )]
    pub data: Option<serde_json::Value>,
    /// Extra files the document can read, by virtual path.
    pub files: Vec<InputFile>,
    /// Strings the document reads through `sys.inputs`.
    pub inputs: BTreeMap<String, String>,
    /// What `datetime.today()` returns inside the document.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub today: Option<Date>,
    /// Creation date written into the PDF, unless the document sets its own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub creation_date: Option<DateTime>,
}

/// Keep an explicit JSON null distinct from the absence of the data field.
fn present_json<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<serde_json::Value>, D::Error> {
    serde_json::Value::deserialize(deserializer).map(Some)
}

/// A file handed to a Typst document.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InputFile {
    /// Absolute virtual path without `..`, backslashes or a drive prefix, for
    /// example `/charts/q4.png`. A relative path is taken from the root.
    pub path: String,
    /// On the wire a text file is `{"text": "..."}` and a binary file is `{"base64": "..."}`.
    pub content: FileContent,
}

/// The contents of an [`InputFile`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FileContent {
    /// UTF-8 text, which also makes the file importable as Typst source.
    Text(String),
    /// Base64 (RFC 4648, with padding) for images and other binary data.
    Base64(String),
}

/// A finished PDF.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pdf {
    /// The PDF file.
    pub bytes: Vec<u8>,
    /// Number of pages.
    pub pages: u32,
    /// Problems Typst reported without refusing the document.
    pub warnings: Vec<Diagnostic>,
}

/// A problem with the request, before any typesetting starts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, thiserror::Error)]
#[serde(tag = "problem", rename_all = "snake_case")]
pub enum InputError {
    /// A file entry is unusable.
    #[error("file {index} ({path}): {reason}")]
    File {
        /// Position of the entry in [`PdfInput::files`].
        index: usize,
        /// The path as given.
        path: String,
        /// What is wrong with it.
        #[serde(with = "crate::error_as_string")]
        reason: FileReason,
    },
    /// More files than [`MAX_INPUT_FILES`].
    #[error("{count} files including the main source and data, more than the limit of {limit}")]
    TooManyFiles {
        /// How many files there are.
        count: usize,
        /// The limit.
        limit: usize,
    },
    /// A date in the request is not a calendar day or a valid time.
    #[error("{0}")]
    Date(String),
    /// A constant of this crate was rejected, which no request can cause.
    #[error("internal error: {0}")]
    Internal(String),
}

impl InputError {
    /// A problem with one file entry.
    fn file(index: usize, file: &InputFile, reason: FileReason) -> Self {
        Self::File {
            index,
            path: file.path.clone(),
            reason,
        }
    }

    /// An invariant of the crate itself broke.
    fn internal(message: impl Into<String>) -> Self {
        Self::Internal(message.into())
    }
}

/// Why a file entry cannot be used.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, thiserror::Error)]
#[serde(rename_all = "snake_case")]
pub enum FileReason {
    /// The path is empty, is the root, or escapes it with `..` or a backslash.
    #[error("not a valid virtual path: use an absolute path without `..` or backslashes")]
    InvalidPath,
    /// The renderer writes this path itself.
    #[error("reserved for the {what} the renderer provides")]
    Reserved {
        /// What the renderer stores there.
        what: &'static str,
    },
    /// Two entries have the same path after normalisation.
    #[error("the same path is given twice")]
    Duplicate,
    /// The `base64` content is not base64.
    #[error("the content is not valid base64")]
    InvalidBase64,
}

/// Why a PDF could not be produced.
#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub enum PdfError {
    /// The request is malformed.
    #[error(transparent)]
    Input(#[from] InputError),
    /// A limit was exceeded.
    #[error(transparent)]
    Limit(#[from] LimitError),
    /// The document does not compile. The diagnostics carry line and column.
    #[error("the document does not compile ({count} error(s)){}", diagnostics.iter().map(|diagnostic| format!("\n  {diagnostic}")).collect::<String>())]
    Compile {
        /// Number of errors.
        count: usize,
        /// The errors, in Typst's order.
        diagnostics: Vec<Diagnostic>,
    },
    /// The pages were laid out but the PDF writer refused them.
    #[error("the PDF could not be written ({count} error(s)){}", diagnostics.iter().map(|diagnostic| format!("\n  {diagnostic}")).collect::<String>())]
    Export {
        /// Number of errors.
        count: usize,
        /// The errors.
        diagnostics: Vec<Diagnostic>,
    },
    /// The typesetter failed in a way no input is supposed to cause.
    #[error("the typesetter failed unexpectedly: {0}")]
    Internal(String),
}

/// The error as the render child reports it: one key naming what went wrong
/// (`input`, `limit`, `compile`, `export` or `internal`) and its detail.
impl Serialize for PdfError {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeMap;

        let mut map = serializer.serialize_map(Some(1))?;
        match self {
            Self::Input(problem) => map.serialize_entry("input", problem)?,
            Self::Limit(limit) => map.serialize_entry("limit", limit)?,
            Self::Compile { count, diagnostics } => map.serialize_entry(
                "compile",
                &serde_json::json!({ "count": count, "diagnostics": diagnostics }),
            )?,
            Self::Export { count, diagnostics } => map.serialize_entry(
                "export",
                &serde_json::json!({ "count": count, "diagnostics": diagnostics }),
            )?,
            Self::Internal(message) => map.serialize_entry("internal", message)?,
        }
        map.end()
    }
}

impl PdfError {
    /// The errors of a [`PdfError::Compile`] or [`PdfError::Export`], and none
    /// for every other variant.
    pub fn diagnostics(&self) -> &[Diagnostic] {
        match self {
            Self::Compile { diagnostics, .. } | Self::Export { diagnostics, .. } => diagnostics,
            _ => &[],
        }
    }
}

/// Compile Typst source to PDF.
///
/// Fails with typed errors for a malformed request, a limit, or a document that
/// does not compile. Warnings do not fail the render; they come back on
/// [`Pdf::warnings`].
pub fn compile(input: &PdfInput, limits: &Limits) -> Result<Pdf, PdfError> {
    // Dates are values with public fields. Re-check them, so a struct built
    // by hand cannot carry an impossible day into the typesetter.
    if let Some(today) = input.today {
        today
            .validate()
            .map_err(|err| PdfError::Input(InputError::Date(err.to_string())))?;
    }
    let creation_date = match input.creation_date {
        Some(date) => Some(
            date.validate()
                .map_err(|err| PdfError::Input(InputError::Date(err.to_string())))?,
        ),
        None => None,
    };
    let mut files = world::Files::new(input.source.clone(), &input.files)?;
    if let Some(data) = &input.data {
        let json = serde_json::to_vec(data).map_err(|err| {
            InputError::internal(format!("the data input cannot be serialised: {err}"))
        })?;
        files.insert_data(json);
    }
    let input_bytes = files.total_bytes().saturating_add(
        input
            .inputs
            .iter()
            .map(|(key, value)| key.len() + value.len())
            .sum::<usize>(),
    );
    limits.check_input_bytes(input_bytes)?;

    let fonts = Fonts::load().map_err(PdfError::Internal)?;
    files.check_raster_dimensions(limits)?;

    // A panic here is the file-name interner running out (see the module docs).
    let compiled = catch_unwind(AssertUnwindSafe(|| {
        let world = SandboxWorld::new(files, fonts, sys_inputs(&input.inputs), input.today)?;
        let compiled = typst::compile::<PagedDocument>(&world);
        Ok::<_, InputError>((world, compiled))
    }));
    let (world, warned) =
        compiled.map_err(|payload| PdfError::Internal(panic_message(payload)))??;
    let document = warned.output.map_err(|errors| PdfError::Compile {
        count: errors.len(),
        diagnostics: diagnostics(&world, &errors),
    })?;
    let warnings = diagnostics(&world, &warned.warnings);

    limits.check_pages(document.pages().len())?;
    for page in document.pages() {
        check_frame_images(&page.frame, limits)?;
    }

    let options = typst_pdf::PdfOptions {
        timestamp: creation_date.and_then(typst_timestamp),
        ..typst_pdf::PdfOptions::default()
    };
    let exported = catch_unwind(AssertUnwindSafe(|| typst_pdf::pdf(&document, &options)));
    let bytes = match exported {
        Ok(Ok(bytes)) => bytes,
        Ok(Err(errors)) => {
            return Err(PdfError::Export {
                count: errors.len(),
                diagnostics: diagnostics(&world, &errors),
            });
        }
        Err(payload) => return Err(PdfError::Internal(panic_message(payload))),
    };
    limits.check_output_bytes(bytes.len())?;

    Ok(Pdf {
        bytes,
        pages: u32::try_from(document.pages().len()).unwrap_or(u32::MAX),
        warnings,
    })
}

/// Bound the intrinsic sizes of images that Typst laid out, including
/// those made from bytes inside the source. Check before PDF embedding.
fn check_frame_images(frame: &Frame, limits: &Limits) -> Result<(), LimitError> {
    for (_, item) in frame.items() {
        match item {
            FrameItem::Group(group) => check_frame_images(&group.frame, limits)?,
            FrameItem::Image(image, ..) => {
                limits.check_image(image.width().ceil() as u32, image.height().ceil() as u32)?;
            }
            _ => {}
        }
    }
    Ok(())
}

/// Decode the base64 content of an input file.
fn decode_base64(text: &str) -> Option<Vec<u8>> {
    base64::engine::general_purpose::STANDARD.decode(text).ok()
}

/// The request's string inputs as the dictionary behind `sys.inputs`.
fn sys_inputs(inputs: &BTreeMap<String, String>) -> Dict {
    let mut dict = Dict::new();
    for (key, value) in inputs {
        dict.insert(Str::from(key.clone()), Value::Str(Str::from(value.clone())));
    }
    dict
}

/// The request's creation date in the shape the PDF writer takes.
///
/// `None` for a date the calendar does not have; [`compile`] has already
/// rejected those, so it never happens there.
fn typst_timestamp(date: DateTime) -> Option<typst_pdf::Timestamp> {
    Datetime::from_ymd_hms(
        date.date.year,
        date.date.month,
        date.date.day,
        date.hour,
        date.minute,
        date.second,
    )
    .map(typst_pdf::Timestamp::new_utc)
}

/// The message of a caught panic, or a placeholder for a non-string payload.
fn panic_message(payload: Box<dyn std::any::Any + Send>) -> String {
    if let Some(message) = payload.downcast_ref::<&str>() {
        (*message).to_owned()
    } else if let Some(message) = payload.downcast_ref::<String>() {
        message.clone()
    } else {
        "the typesetter panicked without a message".to_owned()
    }
}

/// Convert Typst's diagnostics, resolving each span to a file, line and column.
fn diagnostics(world: &SandboxWorld, errors: &[SourceDiagnostic]) -> Vec<Diagnostic> {
    errors.iter().map(|error| world.diagnostic(error)).collect()
}
