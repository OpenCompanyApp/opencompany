//! PDF: the text layer, read with `pdf-extract` and `lopdf`.
//!
//! Both are pure Rust, which is why they were chosen over pdfium: no shared library to
//! ship, and nothing in the parse path that the sandbox cannot contain. They are also
//! strict and panic on malformed input, which is exactly why they never run in the server
//! process: a panic comes back as a typed error and a hang as a CPU or wall-clock limit.
//!
//! Reading order follows the layout analysis of `pdf-extract` (words and lines are
//! reconstructed from glyph positions). A file whose text layer is empty or blank is a
//! scan: it is reported with `needs_ocr` for the app to route to a vision model, not
//! failed. A file that only carries an owner password (most "protected" PDFs) opens with
//! the empty user password and is read normally; anything else is [`DocumentError::Encrypted`].
//!
//! Extraction stops as soon as the text passes the output cap, so a ten-thousand-page
//! file does not spend its whole CPU budget producing text nobody will receive.

use crate::error::{DocumentError, malformed};
use crate::model::Output;
use crate::text::OutputBudget;
use pdf_extract::{ConvertToFmt, MediaBox, OutputDev, OutputError, PlainTextOutput, Transform};
use std::cell::RefCell;
use std::fmt;
use std::io;
use std::rc::Rc;

/// Message of the synthetic I/O error that stops extraction at the output cap.
const CAP_MARKER: &str = "opencompany-extract: output cap reached";

pub(crate) fn extract(bytes: &[u8], budget: OutputBudget) -> Result<Output, DocumentError> {
    let mut document = lopdf::Document::load_mem(bytes)
        .map_err(|error| malformed("the PDF could not be parsed", &error))?;
    if document.is_encrypted() {
        // Most "protected" files carry an owner password only and open for the reader.
        document.decrypt("").map_err(|_| DocumentError::Encrypted)?;
    }
    let pages = u32::try_from(document.get_pages().len()).unwrap_or(u32::MAX);
    if pages == 0 {
        return Err(DocumentError::Malformed {
            detail: "the PDF has no readable pages".into(),
        });
    }
    let shared = SharedText::default();
    let mut output = CappedText::new(shared.clone(), budget);
    match pdf_extract::output_doc(&document, &mut output) {
        Ok(()) => {}
        Err(OutputError::IoError(error)) if error.to_string() == CAP_MARKER => {
            return Err(DocumentError::OutputTooLarge {
                limit: budget.limit(),
            });
        }
        Err(OutputError::PdfError(error)) => {
            return Err(malformed("the PDF could not be rendered", &error));
        }
        Err(error) => return Err(malformed("the PDF could not be rendered", &error)),
    }
    let text = tidy(&shared.take());
    Ok(Output::Text {
        needs_ocr: text.trim().is_empty(),
        text,
        pages: Some(pages),
    })
}

/// The text buffer shared between the writer `pdf-extract` formats into and the
/// cap check that watches its length.
#[derive(Clone, Default)]
struct SharedText(Rc<RefCell<String>>);

impl SharedText {
    fn take(&self) -> String {
        std::mem::take(&mut *self.0.borrow_mut())
    }
}

impl fmt::Write for SharedText {
    fn write_str(&mut self, text: &str) -> fmt::Result {
        self.0.borrow_mut().push_str(text);
        Ok(())
    }
}

impl ConvertToFmt for SharedText {
    type Writer = SharedText;

    fn convert(self) -> Self::Writer {
        self
    }
}

/// `pdf-extract`'s plain-text renderer, with a stop at the output cap.
struct CappedText {
    inner: PlainTextOutput<SharedText>,
    shared: SharedText,
    cap: usize,
}

impl CappedText {
    fn new(shared: SharedText, budget: OutputBudget) -> Self {
        let cap = usize::try_from(budget.limit()).unwrap_or(usize::MAX);
        Self {
            inner: PlainTextOutput::new(shared.clone()),
            shared,
            cap,
        }
    }
}

impl OutputDev for CappedText {
    fn begin_page(
        &mut self,
        page_num: u32,
        media_box: &MediaBox,
        art_box: Option<(f64, f64, f64, f64)>,
    ) -> Result<(), OutputError> {
        self.inner.begin_page(page_num, media_box, art_box)
    }

    fn end_page(&mut self) -> Result<(), OutputError> {
        self.inner.end_page()
    }

    fn output_character(
        &mut self,
        trm: &Transform,
        width: f64,
        spacing: f64,
        font_size: f64,
        character: &str,
    ) -> Result<(), OutputError> {
        self.inner
            .output_character(trm, width, spacing, font_size, character)?;
        // Checked on every character, so the longest possible overshoot is one glyph.
        if self.shared.0.borrow().len() > self.cap {
            return Err(OutputError::IoError(io::Error::other(CAP_MARKER)));
        }
        Ok(())
    }

    fn begin_word(&mut self) -> Result<(), OutputError> {
        self.inner.begin_word()
    }

    fn end_word(&mut self) -> Result<(), OutputError> {
        self.inner.end_word()
    }

    fn end_line(&mut self) -> Result<(), OutputError> {
        self.inner.end_line()
    }
}

/// Removes trailing spaces on each line and folds runs of blank lines into one, which
/// page breaks in the layout analysis otherwise multiply. Everything else is kept as
/// rendered: the text is a projection, not a re-flow.
fn tidy(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut blank = false;
    for line in text.lines() {
        let line = line.trim_end();
        if line.is_empty() {
            blank = true;
            continue;
        }
        if blank {
            if !out.is_empty() {
                out.push('\n');
            }
            blank = false;
        }
        if !out.is_empty() {
            out.push('\n');
        }
        out.push_str(line);
    }
    if !out.is_empty() {
        out.push('\n');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    // Page breaks and table layouts arrive as long runs of blank lines; a projection
    // keeps one paragraph break between blocks and no padding at the ends.
    #[test]
    fn tidy_folds_blank_runs_and_trims_line_ends() {
        assert_eq!(tidy(""), "");
        assert_eq!(tidy("\n\n\n"), "");
        assert_eq!(tidy("a  \n\n\n\nb\n\n"), "a\n\nb\n");
        assert_eq!(tidy("\n\nlead"), "lead\n");
        assert_eq!(tidy("x\n \t\ny"), "x\n\ny\n");
    }
}
