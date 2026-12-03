//! Resource limits.
//!
//! Rendering is driven by agent-supplied input, so every renderer takes a
//! [`Limits`] value and refuses work beyond it with a [`LimitError`] instead of
//! running out of memory or time. Limits are a parameter, not configuration
//! owned by this crate: the application chooses them per call, and the sandbox
//! around the render child is a second, independent line of defence.

use serde::{Deserialize, Serialize};

/// Upper bounds for one render.
///
/// Every field is required to be explicit in Rust but optional on the wire,
/// where a missing field takes the [`Limits::DEFAULT`] value. A zero limit
/// allows nothing of that kind.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Limits {
    /// Pages a PDF may have.
    pub max_pages: u32,
    /// Data rows in a spreadsheet or table, points in a chart, items in a list.
    pub max_rows: usize,
    /// Columns a spreadsheet sheet may have.
    pub max_columns: usize,
    /// Total bytes of text and files a render reads (Typst sources and files,
    /// SVG markup) before any output exists.
    pub max_source_bytes: usize,
    /// Bytes of the finished file.
    pub max_output_bytes: usize,
    /// Width in pixels of the largest image that may be embedded or rendered.
    pub max_image_width: u32,
    /// Height in pixels of the largest image that may be embedded or rendered.
    pub max_image_height: u32,
}

impl Limits {
    /// The limits used when a request does not say.
    pub const DEFAULT: Limits = Limits {
        max_pages: 200,
        max_rows: 100_000,
        max_columns: 256,
        max_source_bytes: 4 * 1024 * 1024,
        max_output_bytes: 25 * 1024 * 1024,
        max_image_width: 4096,
        max_image_height: 4096,
    };

    /// Refuse an input larger than [`Limits::max_source_bytes`].
    pub(crate) fn check_input_bytes(&self, actual: usize) -> Result<(), LimitError> {
        if actual > self.max_source_bytes {
            return Err(LimitError::InputBytes {
                limit: self.max_source_bytes,
                actual,
            });
        }
        Ok(())
    }

    /// Refuse an output larger than [`Limits::max_output_bytes`].
    pub(crate) fn check_output_bytes(&self, actual: usize) -> Result<(), LimitError> {
        if actual > self.max_output_bytes {
            return Err(LimitError::OutputBytes {
                limit: self.max_output_bytes,
                actual: Some(actual),
            });
        }
        Ok(())
    }

    /// Refuse more rows than [`Limits::max_rows`].
    pub(crate) fn check_rows(&self, actual: usize) -> Result<(), LimitError> {
        if actual > self.max_rows {
            return Err(LimitError::Rows {
                limit: self.max_rows,
                actual,
            });
        }
        Ok(())
    }

    /// Refuse more columns than [`Limits::max_columns`].
    pub(crate) fn check_columns(&self, actual: usize) -> Result<(), LimitError> {
        if actual > self.max_columns {
            return Err(LimitError::Columns {
                limit: self.max_columns,
                actual,
            });
        }
        Ok(())
    }

    /// Refuse more pages than [`Limits::max_pages`].
    pub(crate) fn check_pages(&self, actual: usize) -> Result<(), LimitError> {
        if actual > self.max_pages as usize {
            return Err(LimitError::Pages {
                limit: self.max_pages,
                actual: u32::try_from(actual).unwrap_or(u32::MAX),
            });
        }
        Ok(())
    }

    /// Refuse an image wider than [`Limits::max_image_width`] or taller than
    /// [`Limits::max_image_height`].
    pub(crate) fn check_image(&self, width: u32, height: u32) -> Result<(), LimitError> {
        if width > self.max_image_width {
            return Err(LimitError::ImageWidth {
                limit: self.max_image_width,
                actual: width,
            });
        }
        if height > self.max_image_height {
            return Err(LimitError::ImageHeight {
                limit: self.max_image_height,
                actual: height,
            });
        }
        Ok(())
    }
}

impl Default for Limits {
    fn default() -> Self {
        Self::DEFAULT
    }
}

/// A limit was exceeded.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, thiserror::Error)]
#[serde(tag = "exceeded", rename_all = "snake_case")]
pub enum LimitError {
    /// More pages than allowed.
    #[error("the document has {actual} pages, more than the limit of {limit}")]
    Pages {
        /// The limit.
        limit: u32,
        /// What the document has.
        actual: u32,
    },
    /// More rows than allowed.
    #[error("{actual} rows, more than the limit of {limit}")]
    Rows {
        /// The limit.
        limit: usize,
        /// What the input has.
        actual: usize,
    },
    /// More columns than allowed.
    #[error("{actual} columns, more than the limit of {limit}")]
    Columns {
        /// The limit.
        limit: usize,
        /// What the input has.
        actual: usize,
    },
    /// More input bytes than allowed.
    #[error("the input is {actual} bytes, more than the limit of {limit}")]
    InputBytes {
        /// The limit.
        limit: usize,
        /// The size of the input.
        actual: usize,
    },
    /// More output bytes than allowed.
    ///
    /// `actual` is `None` when a streaming writer stopped at the limit, so
    /// only "at least that much" is known.
    #[error("the output is larger than the limit of {limit} bytes{}", actual.map(|actual| format!(" ({actual} bytes)")).unwrap_or_default())]
    OutputBytes {
        /// The limit.
        limit: usize,
        /// The size of the output, when it was produced in full.
        actual: Option<usize>,
    },
    /// An image wider than allowed.
    #[error("the image is {actual} pixels wide, more than the limit of {limit}")]
    ImageWidth {
        /// The limit.
        limit: u32,
        /// The image width.
        actual: u32,
    },
    /// An image taller than allowed.
    #[error("the image is {actual} pixels high, more than the limit of {limit}")]
    ImageHeight {
        /// The limit.
        limit: u32,
        /// The image height.
        actual: u32,
    },
}

#[cfg(test)]
mod tests {
    use super::*;

    // The limit is inclusive, and a zero limit is a real limit rather than
    // "unset": a caller that closes a resource must get nothing through.
    #[test]
    fn limits_are_inclusive_and_zero_is_closed() {
        let limits = Limits {
            max_rows: 2,
            max_image_width: 10,
            max_image_height: 10,
            ..Limits::DEFAULT
        };
        assert!(limits.check_rows(2).is_ok());
        assert_eq!(
            limits.check_rows(3).unwrap_err(),
            LimitError::Rows {
                limit: 2,
                actual: 3
            }
        );
        assert!(limits.check_image(10, 10).is_ok());
        assert_eq!(
            limits.check_image(11, 10).unwrap_err(),
            LimitError::ImageWidth {
                limit: 10,
                actual: 11
            }
        );
        assert_eq!(
            limits.check_image(10, 11).unwrap_err(),
            LimitError::ImageHeight {
                limit: 10,
                actual: 11
            }
        );

        let closed = Limits {
            max_rows: 0,
            ..Limits::DEFAULT
        };
        assert!(closed.check_rows(0).is_ok());
        assert!(closed.check_rows(1).is_err());
    }

    #[test]
    fn missing_fields_take_the_defaults() {
        let limits: Limits = serde_json::from_str("{\"max_pages\": 3}").unwrap();
        assert_eq!(
            limits,
            Limits {
                max_pages: 3,
                ..Limits::DEFAULT
            }
        );
        assert!(serde_json::from_str::<Limits>("{\"max_page\": 3}").is_err());
    }
}
