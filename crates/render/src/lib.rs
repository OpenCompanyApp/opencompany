//! # `opencompany-render`
//!
//! Finished files for computerless agents: Typst to PDF, spreadsheets, charts
//! and Word documents, rendered in-process with no network, no file system
//! access or dependency on wall-clock time in the result (Linear GIN-2803).
//!
//! The application runs this crate inside the sandboxed render child. The
//! boundary is one serialisable value each way: a [`RenderJob`] goes in, and a
//! [`RenderOutput`] or a [`RenderError`] comes out. The per-format modules
//! ([`pdf`], [`xlsx`], [`chart`], [`docx`], [`svg`]) expose the same work for
//! direct callers.
//!
//! ```
//! use opencompany_render::{Limits, RenderInput, RenderJob, render};
//!
//! let sheet = opencompany_render::xlsx::Sheet {
//!     name: "Revenue".into(),
//!     columns: vec![
//!         opencompany_render::xlsx::Column::named("Quarter"),
//!         opencompany_render::xlsx::Column::typed("EUR", opencompany_render::xlsx::ColumnKind::Integer),
//!     ],
//!     rows: vec![vec!["Q1".into(), 1200.into()], vec!["Q2".into(), 1500.into()]],
//!     ..Default::default()
//! };
//! let job = RenderJob {
//!     limits: Limits::default(),
//!     input: RenderInput::Xlsx(opencompany_render::xlsx::Workbook {
//!         title: Some("Revenue".into()),
//!         sheets: vec![sheet],
//!         ..Default::default()
//!     }),
//! };
//! let output = render(&job)?;
//! assert_eq!(output.extension, "xlsx");
//! assert!(output.bytes.as_slice().starts_with(&[0x50, 0x4b])); // a zip container
//! assert!(output.warnings.is_empty());
//! # Ok::<(), opencompany_render::RenderError>(())
//! ```
//!
//! # Contract
//!
//! - **No I/O.** The fonts are compiled into the binary. A Typst document sees
//!   only the files of its request; an SVG can embed images only as data URLs.
//! - **No clock.** Timestamps in outputs come from the request. Without one a
//!   PDF carries no creation date, and XLSX and DOCX files carry the
//!   placeholder `1980-01-01T00:00:00Z`. The same request produces the same
//!   bytes in the same binary.
//! - **Limits are parameters.** [`Limits`] bounds pages, rows, columns, input
//!   and output size and image dimensions. Exceeding one is a typed
//!   [`LimitError`], never a panic or a truncated file.
//! - **Formula evaluation belongs to the spreadsheet reader.** The renderer
//!   stores the expression and its optional cached result.

pub mod bytes;
pub mod chart;
pub mod colour;
pub mod date;
pub mod diag;
pub mod docx;
pub mod fonts;
pub mod limits;
pub mod pdf;
pub mod svg;
pub mod xlsx;

mod limited;
mod xml;

use serde::{Deserialize, Serialize, Serializer};

pub use bytes::Bytes;
pub use colour::Colour;
pub use date::{Date, DateTime};
pub use diag::{Diagnostic, Location, Severity, TracePoint};
pub use limits::{LimitError, Limits};

/// Media type of an `.xlsx` file.
pub const XLSX_MEDIA_TYPE: &str =
    "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet";
/// Media type of a `.docx` file.
pub const DOCX_MEDIA_TYPE: &str =
    "application/vnd.openxmlformats-officedocument.wordprocessingml.document";
/// Media type of an SVG image.
pub const SVG_MEDIA_TYPE: &str = "image/svg+xml";
/// Media type of a PNG image.
pub const PNG_MEDIA_TYPE: &str = "image/png";
/// Media type of a PDF file.
pub const PDF_MEDIA_TYPE: &str = "application/pdf";

/// One render: the limits to keep, and what to render.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RenderJob {
    /// The limits. Missing fields on the wire take [`Limits::DEFAULT`].
    #[serde(default)]
    pub limits: Limits,
    /// What to render.
    pub input: RenderInput,
}

/// What to render. `"format"` on the wire names the variant.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "format", rename_all = "snake_case")]
pub enum RenderInput {
    /// Typst source to a PDF file.
    Pdf(pdf::PdfInput),
    /// A workbook to an `.xlsx` file.
    Xlsx(xlsx::Workbook),
    /// A chart, as SVG and optionally as a PNG image.
    Chart(chart::ChartInput),
    /// A document to a `.docx` file.
    Docx(docx::Document),
    /// SVG markup to a PNG image.
    Svg(svg::SvgInput),
}

impl<'de> Deserialize<'de> for RenderInput {
    /// Preserve JSON numbers before dispatch. Serde's internally tagged enum
    /// buffers fields in a format-neutral representation that cannot replay
    /// arbitrary-precision JSON decimals into floating point fields.
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        use serde::de::Error;
        use serde_json::Value;

        let mut fields = serde_json::Map::<String, Value>::deserialize(deserializer)?;
        let format = fields
            .remove("format")
            .ok_or_else(|| D::Error::missing_field("format"))?;
        let fields = Value::Object(fields);
        match format.as_str() {
            Some("pdf") => serde_json::from_value(fields).map(Self::Pdf),
            Some("xlsx") => serde_json::from_value(fields).map(Self::Xlsx),
            Some("chart") => serde_json::from_value(fields).map(Self::Chart),
            Some("docx") => serde_json::from_value(fields).map(Self::Docx),
            Some("svg") => serde_json::from_value(fields).map(Self::Svg),
            Some(other) => {
                return Err(D::Error::unknown_variant(
                    other,
                    &["pdf", "xlsx", "chart", "docx", "svg"],
                ));
            }
            None => return Err(D::Error::custom("format must be a string")),
        }
        .map_err(D::Error::custom)
    }
}

/// The size of an image output, in pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImageSize {
    /// Width in pixels.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
}

/// A finished file.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RenderOutput {
    /// Media type to store and serve the file with.
    pub media_type: String,
    /// File name extension without the dot, such as `pdf`.
    pub extension: String,
    /// The file.
    pub bytes: Bytes,
    /// For a chart rendered as PNG, the SVG it was made from.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub svg: Option<String>,
    /// For a PDF, its page count.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pages: Option<u32>,
    /// For an image, its size in pixels.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<ImageSize>,
    /// Problems the renderer found without refusing the work, for the caller
    /// to pass on.
    #[serde(default)]
    pub warnings: Vec<Diagnostic>,
}

/// Why nothing could be rendered.
#[derive(Debug, thiserror::Error)]
pub enum RenderError {
    /// The Typst document could not become a PDF.
    #[error(transparent)]
    Pdf(#[from] pdf::PdfError),
    /// The workbook could not become a spreadsheet.
    #[error(transparent)]
    Xlsx(#[from] xlsx::XlsxError),
    /// The chart could not be drawn.
    #[error(transparent)]
    Chart(#[from] chart::ChartError),
    /// The document could not become a `.docx` file.
    #[error(transparent)]
    Docx(#[from] docx::DocxError),
    /// The SVG could not become a PNG image.
    #[error(transparent)]
    Svg(#[from] svg::SvgError),
}

impl RenderError {
    /// The format that failed: `pdf`, `xlsx`, `chart`, `docx` or `svg`.
    pub fn kind(&self) -> &'static str {
        match self {
            Self::Pdf(_) => "pdf",
            Self::Xlsx(_) => "xlsx",
            Self::Chart(_) => "chart",
            Self::Docx(_) => "docx",
            Self::Svg(_) => "svg",
        }
    }

    /// The located errors behind the failure, when it is a Typst document
    /// that does not compile or export.
    pub fn diagnostics(&self) -> &[Diagnostic] {
        match self {
            Self::Pdf(error) => error.diagnostics(),
            _ => &[],
        }
    }

    /// The limit that was exceeded, when one was.
    pub fn limit(&self) -> Option<&LimitError> {
        match self {
            Self::Pdf(pdf::PdfError::Limit(limit)) => Some(limit),
            Self::Xlsx(xlsx::XlsxError::Limit(limit)) => Some(limit),
            Self::Chart(chart::ChartError::Limit(limit)) => Some(limit),
            Self::Chart(chart::ChartError::Svg(svg::SvgError::Limit(limit))) => Some(limit),
            Self::Docx(docx::DocxError::Limit(limit)) => Some(limit),
            Self::Svg(svg::SvgError::Limit(limit)) => Some(limit),
            _ => None,
        }
    }

    /// The failure as a plain value, to send back across the sandbox boundary.
    pub fn failure(&self) -> Failure {
        Failure {
            kind: self.kind().to_string(),
            message: self.to_string(),
            diagnostics: self.diagnostics().to_vec(),
        }
    }
}

/// A failure as the render child reports it: which format, what went wrong in
/// one sentence, and the located errors when there are any.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Failure {
    /// The format that failed.
    pub kind: String,
    /// The error message.
    pub message: String,
    /// Located errors, in the renderer's order.
    pub diagnostics: Vec<Diagnostic>,
}

impl Serialize for RenderError {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.failure().serialize(serializer)
    }
}

/// Render one job.
///
/// This is the sandbox boundary: everything the child needs is in `job`, and
/// everything it produces is in the result.
pub fn render(job: &RenderJob) -> Result<RenderOutput, RenderError> {
    let limits = job.limits;
    Ok(match &job.input {
        RenderInput::Pdf(input) => {
            let pdf = pdf::compile(input, &limits)?;
            RenderOutput {
                media_type: PDF_MEDIA_TYPE.to_owned(),
                extension: String::from("pdf"),
                bytes: Bytes::new(pdf.bytes),
                svg: None,
                pages: Some(pdf.pages),
                size: None,
                warnings: pdf.warnings,
            }
        }
        RenderInput::Xlsx(workbook) => {
            let spreadsheet = xlsx::build(workbook, &limits)?;
            RenderOutput {
                media_type: XLSX_MEDIA_TYPE.to_owned(),
                extension: String::from("xlsx"),
                bytes: Bytes::new(spreadsheet.bytes),
                svg: None,
                pages: None,
                size: None,
                warnings: Vec::new(),
            }
        }
        RenderInput::Chart(input) => {
            let chart = chart::render(input, &limits)?;
            match &chart.png {
                Some(png) => RenderOutput {
                    media_type: PNG_MEDIA_TYPE.to_owned(),
                    extension: String::from("png"),
                    bytes: Bytes::new(png.bytes.clone()),
                    svg: Some(chart.svg.clone()),
                    pages: None,
                    size: Some(ImageSize {
                        width: png.width,
                        height: png.height,
                    }),
                    warnings: Vec::new(),
                },
                None => RenderOutput {
                    media_type: SVG_MEDIA_TYPE.to_owned(),
                    extension: String::from("svg"),
                    bytes: Bytes::new(chart.svg.clone().into_bytes()),
                    svg: None,
                    pages: None,
                    size: Some(ImageSize {
                        width: chart.width,
                        height: chart.height,
                    }),
                    warnings: Vec::new(),
                },
            }
        }
        RenderInput::Docx(document) => {
            let docx = docx::build(document, &limits)?;
            RenderOutput {
                media_type: DOCX_MEDIA_TYPE.to_owned(),
                extension: String::from("docx"),
                bytes: Bytes::new(docx.bytes),
                svg: None,
                pages: None,
                size: None,
                warnings: Vec::new(),
            }
        }
        RenderInput::Svg(input) => {
            let png = svg::to_png(&input.svg, &input.png, &limits, &load_fonts()?)?;
            RenderOutput {
                media_type: PNG_MEDIA_TYPE.to_owned(),
                extension: String::from("png"),
                bytes: Bytes::new(png.bytes),
                svg: None,
                pages: None,
                size: Some(ImageSize {
                    width: png.width,
                    height: png.height,
                }),
                warnings: Vec::new(),
            }
        }
    })
}

/// The bundled fonts, for the renderers that rasterise.
fn load_fonts() -> Result<fonts::Fonts, svg::SvgError> {
    fonts::Fonts::load().map_err(svg::SvgError::Fonts)
}

/// Serialise an error by its message.
///
/// Errors are output only; their structured form is the variant and its
/// fields, and this is how a nested error becomes text.
pub mod error_as_string {
    use std::fmt::Display;

    use serde::{Serialize, Serializer};

    /// Write the error's message.
    pub fn serialize<S: Serializer>(
        value: &impl Display,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        value.to_string().serialize(serializer)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // The job is what crosses the sandbox boundary. Its shape is a contract
    // with the application: the format tag, a missing `limits` meaning the
    // defaults, and no unknown fields slipping through.
    #[test]
    fn a_job_round_trips_through_json() {
        let job = RenderJob {
            limits: Limits {
                max_pages: 3,
                ..Limits::DEFAULT
            },
            input: RenderInput::Pdf(pdf::PdfInput {
                source: "Hello".into(),
                ..pdf::PdfInput::default()
            }),
        };
        let json = serde_json::to_value(&job).unwrap();
        assert_eq!(
            json,
            serde_json::json!({
                "limits": { "max_pages": 3, "max_rows": 100_000, "max_columns": 256,
                            "max_source_bytes": 4_194_304, "max_output_bytes": 26_214_400,
                            "max_image_width": 4096, "max_image_height": 4096 },
                "input": { "format": "pdf", "source": "Hello", "files": [], "inputs": {} }
            })
        );
        let back: RenderJob = serde_json::from_value(json).unwrap();
        assert_eq!(back, job);

        let bare: RenderJob =
            serde_json::from_str(r#"{"input": {"format": "pdf", "source": "x"}}"#).unwrap();
        assert_eq!(bare.limits, Limits::DEFAULT);
        assert!(
            serde_json::from_str::<RenderJob>(
                r#"{"limits": {}, "input": {"format": "pdf", "source": "x", "typo": 1}}"#
            )
            .is_err()
        );
        assert!(
            serde_json::from_str::<RenderJob>(r#"{"limits": {}, "input": {"format": "epub"}}"#)
                .is_err()
        );
    }

    // The sandbox consumes JSON text. Decimal fields must survive its format
    // tag and nested cell/axis types with either serde_json number mode.
    #[test]
    fn decimal_values_survive_the_job_wire_format() {
        for input in [
            r#"{"format":"chart","chart":{"type":"scatter","series":[{"data":[[1.25,2.5]]}]}}"#,
            r#"{"format":"xlsx","sheets":[{"name":"Data","rows":[[1.25,{"formula":"=1+1.5","cached":2.5}]]}]}"#,
            r##"{"format":"pdf","source":"#json(\"data.json\").sum()","data":[1.25,2.5]}"##,
        ] {
            let job: RenderJob = serde_json::from_str(&format!(r#"{{"input":{input}}}"#)).unwrap();
            assert_eq!(
                job,
                serde_json::from_str(&serde_json::to_string(&job).unwrap()).unwrap()
            );
            assert!(!render(&job).unwrap().bytes.as_slice().is_empty());
        }
    }

    // An error has to reach the application as data: which format failed,
    // the message, and for a PDF the located diagnostics.
    #[test]
    fn a_failure_is_plain_data() {
        let error = render(&RenderJob {
            limits: Limits::DEFAULT,
            input: RenderInput::Pdf(pdf::PdfInput {
                source: "#unknown_function()".into(),
                ..pdf::PdfInput::default()
            }),
        })
        .unwrap_err();
        assert_eq!(error.kind(), "pdf");
        assert_eq!(error.limit(), None);
        let failure = error.failure();
        assert_eq!(failure.kind, "pdf");
        assert!(!failure.diagnostics.is_empty());
        let location = failure.diagnostics[0].location.as_ref().unwrap();
        assert_eq!(
            (location.file.as_str(), location.line, location.column),
            ("/main.typ", 1, 2)
        );
        assert_eq!(
            serde_json::to_value(&error).unwrap(),
            serde_json::to_value(&failure).unwrap()
        );

        let error = render(&RenderJob {
            limits: Limits {
                max_output_bytes: 10,
                ..Limits::DEFAULT
            },
            input: RenderInput::Xlsx(xlsx::Workbook {
                sheets: vec![xlsx::Sheet {
                    name: "S".into(),
                    rows: vec![vec!["a fairly long text".into()]],
                    ..xlsx::Sheet::default()
                }],
                ..xlsx::Workbook::default()
            }),
        })
        .unwrap_err();
        assert_eq!(
            error.limit(),
            Some(&LimitError::OutputBytes {
                limit: 10,
                actual: None
            })
        );
    }
}
