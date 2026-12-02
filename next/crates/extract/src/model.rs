//! The result of an extraction.
//!
//! An [`Extraction`] is a derived read-only projection of one file version. It never
//! replaces the original and carries no permissions of its own: the VFS serves it under
//! the original file's path rules. The three identity fields (`content_hash`,
//! `extractor_version`, `cache_key`) let the app store projections by content.

use crate::kind::DocumentKind;
use serde::{Deserialize, Serialize};

/// One projected document.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Extraction {
    /// The kind the bytes turned out to be; never [`DocumentKind::Auto`].
    pub kind: DocumentKind,
    /// Lower-case hex SHA-256 of the input bytes.
    pub content_hash: String,
    /// Version of the extraction logic that produced this projection.
    pub extractor_version: u32,
    /// Cache key binding content, kind and version; see [`crate::cache_key`].
    pub cache_key: String,
    /// The projection itself.
    pub output: Output,
    /// Non-fatal notes: transcoding, skipped constructs.
    pub warnings: Vec<Warning>,
}

impl Extraction {
    /// Everything the extraction can offer to a lexical search, in one string.
    /// Spreadsheets contribute every sheet's name and CSV; images contribute nothing.
    pub fn searchable_text(&self) -> String {
        match &self.output {
            Output::Text { text, .. } => text.clone(),
            Output::Sheets { sheets } => sheets
                .iter()
                .map(|sheet| format!("## {}\n{}", sheet.name, sheet.csv))
                .collect::<Vec<_>>()
                .join("\n"),
            Output::Image { .. } => String::new(),
        }
    }

    /// Whether the file has no text layer and needs a vision model (or another OCR
    /// route) to become searchable.
    pub fn needs_ocr(&self) -> bool {
        matches!(
            self.output,
            Output::Text {
                needs_ocr: true,
                ..
            } | Output::Image { .. }
        )
    }
}

/// An extraction as the sandbox child computes it: the projection without the identity
/// fields. The server adds those (see [`crate::hash`]), because a content hash must be
/// computed over the bytes the caller holds, not over what an untrusted child reports.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ExtractionBody {
    /// The kind the bytes turned out to be; never [`DocumentKind::Auto`].
    pub kind: DocumentKind,
    /// The projection itself.
    pub output: Output,
    /// Non-fatal notes: transcoding, skipped constructs.
    pub warnings: Vec<Warning>,
}

/// The projection of one document.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Output {
    /// Reading-order text. `needs_ocr` is set for a PDF without a text layer (a scan).
    /// `pages` is the page count for PDFs and `None` for formats without pages.
    Text {
        /// The text.
        text: String,
        /// The file is a scan or image-only PDF with no extractable characters.
        needs_ocr: bool,
        /// Number of pages, when the format paginates.
        pages: Option<u32>,
    },
    /// One CSV document per sheet, in workbook order.
    Sheets {
        /// The sheets.
        sheets: Vec<Sheet>,
    },
    /// Header-only image facts: dimensions, format and colour type. No EXIF is read.
    Image {
        /// Format name, such as `png` or `jpeg`.
        format: String,
        /// Width in pixels.
        width: u32,
        /// Height in pixels.
        height: u32,
        /// Colour type, such as `rgb8` or `l8`.
        color: String,
    },
}

/// One sheet rendered as CSV. Fields follow RFC 4180 quoting; records end with a
/// line feed.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Sheet {
    /// Sheet name as stored in the workbook.
    pub name: String,
    /// Rows emitted, not counting trailing all-empty rows.
    pub rows: usize,
    /// Columns emitted, not counting trailing all-empty columns.
    pub columns: usize,
    /// The CSV text.
    pub csv: String,
}

/// A non-fatal note about how the projection was produced.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "code", rename_all = "snake_case")]
pub enum Warning {
    /// The bytes were not UTF-8 and were decoded with the named encoding.
    Transcoded {
        /// Encoding used, such as `windows-1252`.
        encoding: String,
    },
    /// A construct was present and left out of the projection, such as a chart.
    Skipped {
        /// What was skipped.
        what: String,
    },
}

impl Warning {
    pub(crate) fn skipped(what: &str) -> Self {
        Self::Skipped {
            what: what.to_string(),
        }
    }

    pub(crate) fn transcoded(encoding: &str) -> Self {
        Self::Transcoded {
            encoding: encoding.to_string(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hash::EXTRACTOR_VERSION;

    // The app stores projections as JSON: the tagged shapes must round trip and keep
    // their human-readable form.
    #[test]
    fn outputs_round_trip_with_tagged_json_shapes() {
        let outputs = vec![
            Output::Text {
                text: "hi".into(),
                needs_ocr: false,
                pages: Some(2),
            },
            Output::Sheets {
                sheets: vec![Sheet {
                    name: "Sheet1".into(),
                    rows: 1,
                    columns: 1,
                    csv: "a\n".into(),
                }],
            },
            Output::Image {
                format: "png".into(),
                width: 3,
                height: 4,
                color: "l8".into(),
            },
        ];
        for output in outputs {
            let json = serde_json::to_value(&output).unwrap();
            assert!(json["type"].is_string(), "{json}");
            assert_eq!(serde_json::from_value::<Output>(json).unwrap(), output);
        }
    }

    #[test]
    fn searchable_text_joins_sheets_under_their_names() {
        let extraction = Extraction {
            kind: DocumentKind::Xlsx,
            content_hash: "h".into(),
            extractor_version: EXTRACTOR_VERSION,
            cache_key: "k".into(),
            output: Output::Sheets {
                sheets: vec![
                    Sheet {
                        name: "First".into(),
                        rows: 1,
                        columns: 1,
                        csv: "a\n".into(),
                    },
                    Sheet {
                        name: "Second".into(),
                        rows: 1,
                        columns: 1,
                        csv: "b\n".into(),
                    },
                ],
            },
            warnings: vec![],
        };
        assert_eq!(
            extraction.searchable_text(),
            "## First\na\n\n## Second\nb\n"
        );
        assert!(!extraction.needs_ocr());
    }

    #[test]
    fn warnings_carry_their_tag_and_payload() {
        let warning = Warning::skipped("chart");
        assert_eq!(
            serde_json::to_value(&warning).unwrap(),
            serde_json::json!({"code": "skipped", "what": "chart"})
        );
        assert_eq!(
            serde_json::to_value(Warning::transcoded("windows-1252")).unwrap(),
            serde_json::json!({"code": "transcoded", "encoding": "windows-1252"})
        );
    }
}
