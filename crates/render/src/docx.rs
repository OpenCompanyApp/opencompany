//! Word documents through `docx-rs`.
//!
//! A [`Document`] is a list of [`Block`]s: headings, paragraphs with bold,
//! italic and code runs, bulleted and numbered lists, tables and images. On
//! the wire a block is tagged by `type`, and inline text is either a string or
//! an array of styled runs:
//!
//! ```json
//! {
//!   "title": "Weekly report",
//!   "blocks": [
//!     { "type": "heading", "level": 1, "text": "Week 49" },
//!     { "type": "paragraph", "text": ["Revenue was ", { "text": "up 12%", "bold": true }, "."] },
//!     { "type": "list", "ordered": true, "items": ["Ship the invoice template", { "level": 1, "text": "Add VAT" }] },
//!     { "type": "table", "header": ["Account", "EUR"], "rows": [["ACME", "12,500"], ["Globex", "300"]] },
//!     { "type": "image", "data": "<base64 PNG>", "caption": "Revenue by quarter" }
//!   ]
//! }
//! ```
//!
//! # Determinism
//!
//! The file carries no timestamp other than the one the request names as
//! [`Document::created`], and nothing else that could differ between two
//! runs: picture and list identifiers follow document order. Images are
//! stored as PNG whatever format they arrive in.

use std::io::Cursor;

use docx_rs as docx;
use image::{ImageFormat, ImageReader};
use serde::{Deserialize, Serialize};

use crate::bytes::Bytes;
use crate::date::{DateTime, InvalidDate};
use crate::limited::LimitedWriter;
use crate::limits::{LimitError, Limits};
use crate::xml::{escape, one_line};

/// English metric units per pixel at 96 dots per inch.
const EMU_PER_PX: u32 = 9525;
/// Widest an image is shown, in pixels: six inches, which fits A4 and Letter
/// with an inch of margin.
const MAX_DISPLAY_PX: u32 = 576;
/// Text width of the page, in twips: six and a quarter inches.
const CONTENT_WIDTH_TWIPS: usize = 9000;
/// Deepest list level.
const MAX_LIST_LEVEL: u8 = 2;
/// Abstract numbering ids: bullets, then numbers. Every list gets its own
/// numbering that points at one of these, so numbering restarts with each list.
const BULLETS: usize = 1;
const NUMBERS: usize = 2;
const FIRST_LIST: usize = 3;
/// Formats an image block accepts.
const IMAGE_FORMATS: [ImageFormat; 5] = [
    ImageFormat::Png,
    ImageFormat::Jpeg,
    ImageFormat::Gif,
    ImageFormat::WebP,
    ImageFormat::Bmp,
];

/// A document: its properties and its content.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Document {
    /// Document title.
    pub title: Option<String>,
    /// Document author.
    pub creator: Option<String>,
    /// Document subject.
    pub subject: Option<String>,
    /// Creation and modification time written into the file.
    pub created: Option<DateTime>,
    /// The content, in order.
    pub blocks: Vec<Block>,
}

/// One element of a document's content.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum Block {
    /// A heading. Level 1 is the largest.
    Heading {
        /// From 1 to 6.
        level: u8,
        /// The text.
        text: String,
    },
    /// A paragraph of styled text.
    Paragraph {
        /// The text.
        text: Inline,
    },
    /// A bulleted or numbered list.
    List {
        /// `true` numbers the items; `false` uses bullets.
        #[serde(default)]
        ordered: bool,
        /// The items. An item is its text, or an object with a `level`.
        items: Vec<ListItem>,
    },
    /// A table with a styled header row.
    Table {
        /// Header cells.
        #[serde(default)]
        header: Vec<String>,
        /// The rows.
        rows: Vec<Vec<String>>,
    },
    /// A picture, centred, with an optional caption.
    Image {
        /// The image as PNG, JPEG, GIF, WebP or BMP.
        data: Bytes,
        /// Width to show it at, in pixels. `None` shows it at its own size,
        /// narrowed to fit the page.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        width: Option<u32>,
        /// A caption under the picture.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        caption: Option<String>,
    },
    /// Start a new page.
    PageBreak,
}

/// Styled text: a bare string, or an array of [`Run`]s.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Inline {
    /// Text without styling.
    Plain(String),
    /// Styled runs.
    Runs(Vec<Run>),
}

/// One piece of styled text: a bare string, or an object.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Run {
    /// Text without styling.
    Plain(String),
    /// Text with styling.
    Styled(StyledRun),
}

/// Text with styling.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct StyledRun {
    /// The text.
    pub text: String,
    /// Bold.
    pub bold: bool,
    /// Italic.
    pub italic: bool,
    /// Monospace, for code.
    pub code: bool,
}

/// One list item: its text, or an object with a `level` and the `text`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum ListItem {
    /// An item at the top level.
    Item(Inline),
    /// An item at a deeper level. Level 0 is the top level.
    Leveled {
        /// From 0 to 2.
        level: u8,
        /// The text.
        text: Inline,
    },
}

/// A finished `.docx` file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Docx {
    /// The file.
    pub bytes: Vec<u8>,
}

/// Something in a document that cannot be written.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, thiserror::Error)]
#[serde(tag = "problem", rename_all = "snake_case")]
pub enum DocumentProblem {
    /// A heading level outside 1 to 6.
    #[error("block {block}: heading level {level} does not exist; levels run from 1 to 6")]
    HeadingLevel {
        /// Position of the block, counting from 1.
        block: usize,
        /// The level.
        level: u8,
    },
    /// A row with more cells than the table has columns.
    #[error(
        "block {block}, row {row}: the row has {found} cells but the table has {expected} columns"
    )]
    RowTooWide {
        /// Position of the block, counting from 1.
        block: usize,
        /// The row, counting from 1.
        row: usize,
        /// Number of columns.
        expected: usize,
        /// Number of cells.
        found: usize,
    },
    /// A list level deeper than 2.
    #[error(
        "block {block}, item {item}: list level {level} does not exist; levels run from 0 to 2"
    )]
    ListLevel {
        /// Position of the block, counting from 1.
        block: usize,
        /// The item, counting from 1.
        item: usize,
        /// The level.
        level: u8,
    },
    /// An image that is not a PNG, JPEG, GIF, WebP or BMP file, or that is
    /// damaged.
    #[error(
        "block {block}: the image cannot be read; it must be a valid PNG, JPEG, GIF, WebP or BMP file"
    )]
    UnreadableImage {
        /// Position of the block, counting from 1.
        block: usize,
    },
    /// A creation date that is not a calendar day or a valid time.
    #[error("{error}")]
    InvalidDate {
        /// Why the date is invalid.
        #[serde(with = "crate::error_as_string")]
        error: InvalidDate,
    },
}

/// Why a document could not be produced.
#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub enum DocxError {
    /// The document describes something that cannot be written.
    #[error(transparent)]
    Invalid(#[from] DocumentProblem),
    /// A limit was exceeded.
    #[error(transparent)]
    Limit(#[from] LimitError),
    /// The writer failed for a reason no input is supposed to cause.
    #[error("the document could not be written: {0}")]
    Writer(String),
}

/// The error as the render child reports it: one key naming what went wrong
/// (`invalid`, `limit` or `writer`) and its detail.
impl Serialize for DocxError {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeMap;

        let mut map = serializer.serialize_map(Some(1))?;
        match self {
            Self::Invalid(problem) => map.serialize_entry("invalid", problem)?,
            Self::Limit(limit) => map.serialize_entry("limit", limit)?,
            Self::Writer(message) => map.serialize_entry("writer", message)?,
        }
        map.end()
    }
}

/// Build the `.docx` file.
pub fn build(document: &Document, limits: &Limits) -> Result<Docx, DocxError> {
    let plan = Plan::prepare(document, limits)?;

    let mut docx = docx::Docx::new();
    for style in heading_styles() {
        docx = docx.add_style(style);
    }
    docx = docx
        .add_abstract_numbering(bullet_numbering())
        .add_abstract_numbering(numbered_numbering());
    // Every list gets its own numbering, so that its numbers restart at 1.
    for (list, abstract_id) in plan.numbering.iter().enumerate() {
        docx = docx.add_numbering(docx::Numbering::new(FIRST_LIST + list, *abstract_id));
    }
    for block in &plan.blocks {
        docx = write_block(docx, block);
    }
    // Word merges two tables that touch, and expects a paragraph at the end.
    if plan.needs_closing_paragraph {
        docx = docx.add_paragraph(docx::Paragraph::new());
    }

    let mut package = docx.build();
    // The writer cannot set a title or an author, so the properties part is
    // written here.
    package.doc_props.core = core_properties(&plan);
    let mut writer = LimitedWriter::new(limits.max_output_bytes);
    package.pack(&mut writer).map_err(|error| {
        if writer.overflowed() {
            DocxError::Limit(LimitError::OutputBytes {
                limit: limits.max_output_bytes,
                actual: None,
            })
        } else {
            DocxError::Writer(error.to_string())
        }
    })?;
    Ok(Docx {
        bytes: writer.into_bytes(),
    })
}

/// A picture, decoded and measured.
struct Picture {
    /// Number of the picture in the document, from 1.
    index: usize,
    png: Vec<u8>,
    width: u32,
    height: u32,
    /// Size it is shown at, in pixels.
    shown: (u32, u32),
    caption: Option<String>,
}

/// A block with everything decided that the writer needs.
enum Prepared {
    Heading {
        level: u8,
        text: String,
    },
    Paragraph(Vec<StyledRun>),
    List {
        numbering: usize,
        items: Vec<(u8, Vec<StyledRun>)>,
    },
    Table {
        header: Vec<String>,
        rows: Vec<Vec<String>>,
    },
    Image(Box<Picture>),
    PageBreak,
}

/// The document checked against the limits, with images decoded.
struct Plan {
    blocks: Vec<Prepared>,
    /// The abstract numbering each list uses, in document order.
    numbering: Vec<usize>,
    needs_closing_paragraph: bool,
    title: Option<String>,
    creator: Option<String>,
    subject: Option<String>,
    created: DateTime,
}

impl Plan {
    /// Check every block before anything is written.
    fn prepare(document: &Document, limits: &Limits) -> Result<Self, DocxError> {
        let created = match document.created {
            Some(created) => created
                .validate()
                .map_err(|error| DocumentProblem::InvalidDate { error })?,
            None => DateTime::PLACEHOLDER,
        };
        let mut rows = 0usize;
        let mut pictures = 0usize;
        let (mut blocks, mut numbering) = (Vec::with_capacity(document.blocks.len()), Vec::new());
        for (index, block) in document.blocks.iter().enumerate() {
            let number = index + 1;
            let prepared = match block {
                Block::Heading { level, text } => {
                    if !(1..=6).contains(level) {
                        return Err(DocumentProblem::HeadingLevel {
                            block: number,
                            level: *level,
                        }
                        .into());
                    }
                    Prepared::Heading {
                        level: *level,
                        text: text.clone(),
                    }
                }
                Block::Paragraph { text } => Prepared::Paragraph(runs(text)),
                Block::List { ordered, items } => {
                    rows += items.len();
                    limits.check_rows(rows)?;
                    let mut prepared = Vec::with_capacity(items.len());
                    for (position, item) in items.iter().enumerate() {
                        let (level, text) = match item {
                            ListItem::Item(text) => (0, text),
                            ListItem::Leveled { level, text } => (*level, text),
                        };
                        if level > MAX_LIST_LEVEL {
                            return Err(DocumentProblem::ListLevel {
                                block: number,
                                item: position + 1,
                                level,
                            }
                            .into());
                        }
                        prepared.push((level, runs(text)));
                    }
                    numbering.push(if *ordered { NUMBERS } else { BULLETS });
                    Prepared::List {
                        numbering: FIRST_LIST + numbering.len() - 1,
                        items: prepared,
                    }
                }
                Block::Table {
                    header,
                    rows: table_rows,
                } => {
                    rows += table_rows.len() + usize::from(!header.is_empty());
                    limits.check_rows(rows)?;
                    // With no header the first row sets the width.
                    let width = table_width(header, table_rows);
                    limits.check_columns(width)?;
                    for (row_number, row) in table_rows.iter().enumerate() {
                        if row.len() > width {
                            return Err(DocumentProblem::RowTooWide {
                                block: number,
                                row: row_number + 1,
                                expected: width,
                                found: row.len(),
                            }
                            .into());
                        }
                    }
                    Prepared::Table {
                        header: header.clone(),
                        rows: table_rows.clone(),
                    }
                }
                Block::Image {
                    data,
                    width,
                    caption,
                } => {
                    pictures += 1;
                    Prepared::Image(Box::new(Picture::decode(
                        pictures,
                        data.as_slice(),
                        *width,
                        caption.as_deref(),
                        limits,
                        number,
                    )?))
                }
                Block::PageBreak => Prepared::PageBreak,
            };
            blocks.push(prepared);
        }
        let last = document.blocks.last();
        Ok(Self {
            blocks,
            numbering,
            // Word wants a paragraph after a table at the end of the body,
            // and at least one in an empty document.
            needs_closing_paragraph: match last {
                None => true,
                Some(Block::Table { header, rows }) => table_width(header, rows) > 0,
                Some(_) => false,
            },
            title: document.title.clone(),
            creator: document.creator.clone(),
            subject: document.subject.clone(),
            created,
        })
    }
}

/// Number of columns of a table: the header's, or else the first row's.
fn table_width(header: &[String], rows: &[Vec<String>]) -> usize {
    if header.is_empty() {
        rows.first().map_or(0, Vec::len)
    } else {
        header.len()
    }
}

/// Add one block to the document.
fn write_block(docx: docx::Docx, block: &Prepared) -> docx::Docx {
    match block {
        Prepared::Heading { level, text } => docx.add_paragraph(
            docx::Paragraph::new()
                .style(&format!("Heading{level}"))
                .add_run(docx::Run::new().add_text(text)),
        ),
        Prepared::Paragraph(runs) => docx.add_paragraph(paragraph_of(runs)),
        Prepared::List { numbering, items } => {
            let mut docx = docx;
            for (level, runs) in items {
                docx = docx.add_paragraph(paragraph_of(runs).numbering(
                    docx::NumberingId::new(*numbering),
                    docx::IndentLevel::new(usize::from(*level)),
                ));
            }
            docx
        }
        Prepared::Table { header, rows } => write_table(docx, header, rows),
        Prepared::Image(picture) => {
            let pic =
                docx::Pic::new_with_dimensions(picture.png.clone(), picture.width, picture.height)
                    .size(picture.shown.0 * EMU_PER_PX, picture.shown.1 * EMU_PER_PX)
                    // Set explicitly: the writer would otherwise draw the id
                    // from a process-wide counter, and two runs would differ.
                    .id(format!("rIdPicture{}", picture.index));
            let mut paragraph = docx::Paragraph::new()
                .align(docx::AlignmentType::Center)
                .add_run(docx::Run::new().add_image(pic));
            if let Some(caption) = &picture.caption {
                paragraph = paragraph.add_run(
                    docx::Run::new()
                        .add_break(docx::BreakType::TextWrapping)
                        .add_text(caption)
                        .italic()
                        .size(20)
                        .color("6B7280"),
                );
            }
            docx.add_paragraph(paragraph)
        }
        Prepared::PageBreak => docx.add_paragraph(
            docx::Paragraph::new().add_run(docx::Run::new().add_break(docx::BreakType::Page)),
        ),
    }
}

/// A paragraph holding styled runs.
fn paragraph_of(runs: &[StyledRun]) -> docx::Paragraph {
    let mut paragraph = docx::Paragraph::new();
    for run in runs {
        let mut written = docx::Run::new().add_text(&run.text);
        if run.bold {
            written = written.bold();
        }
        if run.italic {
            written = written.italic();
        }
        if run.code {
            written = written.fonts(docx::RunFonts::new().ascii("Consolas").hi_ansi("Consolas"));
        }
        paragraph = paragraph.add_run(written);
    }
    paragraph
}

/// A table with a shaded header row and light grid lines.
fn write_table(docx: docx::Docx, header: &[String], rows: &[Vec<String>]) -> docx::Docx {
    let width = table_width(header, rows);
    if width == 0 {
        return docx;
    }
    let column = CONTENT_WIDTH_TWIPS / width;
    let paragraph = |text: &str, bold: bool| {
        let mut run = docx::Run::new().add_text(text);
        if bold {
            run = run.bold();
        }
        docx::Paragraph::new().add_run(run)
    };
    let mut table_rows = Vec::with_capacity(rows.len() + 1);
    if !header.is_empty() {
        table_rows.push(docx::TableRow::new(
            header
                .iter()
                .map(|text| {
                    docx::TableCell::new()
                        .width(column, docx::WidthType::Dxa)
                        .shading(docx::Shading::new().fill("F3F4F6"))
                        .add_paragraph(paragraph(text, true))
                })
                .collect(),
        ));
    }
    for row in rows {
        // A row may be shorter than the table; the missing cells are empty.
        let cells = (0..width)
            .map(|position| row.get(position).map_or("", String::as_str))
            .map(|text| {
                docx::TableCell::new()
                    .width(column, docx::WidthType::Dxa)
                    .add_paragraph(paragraph(text, false))
            });
        table_rows.push(docx::TableRow::new(cells.collect()));
    }
    let line = docx::TableBorder::new;
    let borders = [
        docx::TableBorderPosition::Top,
        docx::TableBorderPosition::Left,
        docx::TableBorderPosition::Bottom,
        docx::TableBorderPosition::Right,
        docx::TableBorderPosition::InsideH,
        docx::TableBorderPosition::InsideV,
    ]
    .into_iter()
    .fold(docx::TableBorders::new(), |borders, position| {
        borders.set(line(position).color("BFBFBF").size(4))
    });
    docx.add_table(
        docx::Table::new(table_rows)
            .set_grid(vec![column; width])
            .width(CONTENT_WIDTH_TWIPS, docx::WidthType::Dxa)
            .set_borders(borders),
    )
}

impl Picture {
    /// Decode an image, check it against the limits and size it for the page.
    fn decode(
        index: usize,
        data: &[u8],
        requested_width: Option<u32>,
        caption: Option<&str>,
        limits: &Limits,
        block: usize,
    ) -> Result<Self, DocxError> {
        let unreadable = || DocumentProblem::UnreadableImage { block };
        // Only the formats above are offered to the decoder, so nothing
        // exotic is parsed. The header gives the size, which is checked
        // before anything is decoded: a small file that claims to be huge
        // must not be expanded into memory.
        let reader = || {
            ImageReader::new(Cursor::new(data))
                .with_guessed_format()
                .ok()
                .filter(|reader| {
                    IMAGE_FORMATS.contains(&reader.format().unwrap_or(ImageFormat::Png))
                })
                .ok_or(unreadable())
        };
        let (width, height) = reader()?.into_dimensions().map_err(|_| unreadable())?;
        if width == 0 || height == 0 {
            return Err(unreadable().into());
        }
        limits.check_image(width, height)?;
        let mut decoding = reader()?;
        // The decoder enforces the same bounds while reading the data, and
        // is allowed two gigabytes at most for the decoded pixels.
        let mut bounds = image::Limits::default();
        bounds.max_image_width = Some(limits.max_image_width);
        bounds.max_image_height = Some(limits.max_image_height);
        bounds.max_alloc = Some(1 << 31);
        decoding.limits(bounds);
        let is_png = decoding.format() == Some(ImageFormat::Png);
        let decoded = decoding.decode().map_err(|_| unreadable())?;
        let png = if is_png {
            data.to_vec()
        } else {
            let mut encoded = Cursor::new(Vec::new());
            decoded
                .write_to(&mut encoded, ImageFormat::Png)
                .map_err(|_| unreadable())?;
            encoded.into_inner()
        };
        // The picture keeps its proportions. An asked-for width is honoured
        // up to the page width; an unasked-for one is narrowed to fit.
        let shown_width = requested_width.unwrap_or(width).clamp(1, MAX_DISPLAY_PX);
        let shown_height = (f64::from(height) * f64::from(shown_width) / f64::from(width))
            .round()
            .max(1.0);
        Ok(Self {
            index,
            png,
            width,
            height,
            shown: (shown_width, shown_height as u32),
            caption: caption.map(one_line),
        })
    }
}

/// The styled runs of inline text.
fn runs(inline: &Inline) -> Vec<StyledRun> {
    let plain = |text: &String| StyledRun {
        text: text.clone(),
        ..StyledRun::default()
    };
    match inline {
        Inline::Plain(text) => vec![plain(text)],
        Inline::Runs(runs) => runs
            .iter()
            .map(|run| match run {
                Run::Plain(text) => plain(text),
                Run::Styled(run) => run.clone(),
            })
            .collect(),
    }
}

/// The six heading styles.
fn heading_styles() -> Vec<docx::Style> {
    // Font size in half-points, then space before and after in twips.
    const SIZES: [usize; 6] = [32, 26, 24, 22, 20, 20];
    const BEFORE: [u32; 6] = [480, 360, 240, 240, 240, 240];
    const AFTER: [u32; 6] = [240, 180, 120, 120, 120, 120];
    (0..6)
        .map(|level| {
            docx::Style::new(format!("Heading{}", level + 1), docx::StyleType::Paragraph)
                // The lower-case name is the built-in style Word and
                // LibreOffice know, which puts headings in the navigation pane.
                .name(format!("heading {}", level + 1))
                .based_on("Normal")
                .next("Normal")
                .q_format(true)
                .outline_lvl(level)
                .bold()
                .size(SIZES[level])
                .color("111827")
                .line_spacing(
                    docx::LineSpacing::new()
                        .before(BEFORE[level])
                        .after(AFTER[level]),
                )
        })
        .collect()
}

/// Bullets for three levels of list.
fn bullet_numbering() -> docx::AbstractNumbering {
    ["\u{2022}", "\u{25E6}", "\u{25AA}"]
        .into_iter()
        .enumerate()
        .fold(
            docx::AbstractNumbering::new(BULLETS),
            |numbering, (level, text)| numbering.add_level(list_level(level, "bullet", text)),
        )
}

/// `1.`, `a)` and `i.` for three levels of list.
fn numbered_numbering() -> docx::AbstractNumbering {
    ["%1.", "%2)", "%3)"].into_iter().enumerate().fold(
        docx::AbstractNumbering::new(NUMBERS),
        |numbering, (level, text)| numbering.add_level(list_level(level, "decimal", text)),
    )
}

/// One list level: its marker, and the indent each deeper level adds.
fn list_level(level: usize, format: &str, text: &str) -> docx::Level {
    docx::Level::new(
        level,
        docx::Start::new(1),
        docx::NumberFormat::new(format),
        docx::LevelText::new(text),
        docx::LevelJc::new("left"),
    )
    .indent(
        Some(720 * (level as i32 + 1)),
        Some(docx::SpecialIndentType::Hanging(360)),
        None,
        None,
    )
}

/// The document's properties as the `docProps/core.xml` part.
fn core_properties(plan: &Plan) -> Vec<u8> {
    let creator = plan.creator.as_deref().unwrap_or("OpenCompany");
    let mut xml = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\
         <cp:coreProperties xmlns:cp=\"http://schemas.openxmlformats.org/package/2006/metadata/core-properties\" \
         xmlns:dc=\"http://purl.org/dc/elements/1.1/\" xmlns:dcterms=\"http://purl.org/dc/terms/\" \
         xmlns:dcmitype=\"http://purl.org/dc/dcmitype/\" xmlns:xsi=\"http://www.w3.org/2001/XMLSchema-instance\">",
    );
    let mut element = |name: &str, value: &str| {
        xml.push_str(&format!("<{name}>{}</{name}>", escape(value)));
    };
    element("dc:title", plan.title.as_deref().unwrap_or(""));
    element("dc:subject", plan.subject.as_deref().unwrap_or(""));
    element("dc:creator", creator);
    element("cp:lastModifiedBy", creator);
    xml.push_str("<cp:revision>1</cp:revision>");
    xml.push_str(&format!(
        "<dcterms:created xsi:type=\"dcterms:W3CDTF\">{created}</dcterms:created>\
         <dcterms:modified xsi:type=\"dcterms:W3CDTF\">{created}</dcterms:modified>",
        created = plan.created
    ));
    xml.push_str("</cp:coreProperties>");
    xml.into_bytes()
}

#[cfg(test)]
mod tests {
    use super::*;

    // The wire form is what agents write. A block is told apart by `type`,
    // inline text is a string or an array, and unknown fields are refused.
    #[test]
    fn reads_the_documented_json_shapes() {
        let document: Document = serde_json::from_str(
            r#"{
              "title": "Weekly report",
              "blocks": [
                {"type": "heading", "level": 2, "text": "Week 49"},
                {"type": "paragraph", "text": "Plain"},
                {"type": "paragraph", "text": ["Revenue was ", {"text": "up 12%", "bold": true}, {"text": "ok", "code": true}]},
                {"type": "list", "items": ["First", {"level": 1, "text": ["Nested ", {"text": "run", "italic": true}]}]},
                {"type": "list", "ordered": true, "items": ["One"]},
                {"type": "table", "header": ["A", "B"], "rows": [["1", "2"]]},
                {"type": "page_break"}
              ]
            }"#,
        )
        .unwrap();
        assert_eq!(document.blocks.len(), 7);
        assert_eq!(
            document.blocks[2],
            Block::Paragraph {
                text: Inline::Runs(vec![
                    Run::Plain("Revenue was ".into()),
                    Run::Styled(StyledRun {
                        text: "up 12%".into(),
                        bold: true,
                        ..StyledRun::default()
                    }),
                    Run::Styled(StyledRun {
                        text: "ok".into(),
                        code: true,
                        ..StyledRun::default()
                    }),
                ])
            }
        );
        assert_eq!(
            document.blocks[3],
            Block::List {
                ordered: false,
                items: vec![
                    ListItem::Item(Inline::Plain("First".into())),
                    ListItem::Leveled {
                        level: 1,
                        text: Inline::Runs(vec![
                            Run::Plain("Nested ".into()),
                            Run::Styled(StyledRun {
                                text: "run".into(),
                                italic: true,
                                ..StyledRun::default()
                            })
                        ])
                    }
                ]
            }
        );
        assert!(
            serde_json::from_str::<Document>(
                r#"{"blocks": [{"type": "heading", "level": 1, "text": "x", "size": 3}]}"#
            )
            .is_err()
        );
        assert!(
            serde_json::from_str::<Document>(r#"{"blocks": [{"type": "footnote", "text": "x"}]}"#)
                .is_err()
        );
        assert!(
            serde_json::from_str::<Block>(r#"{"type": "image", "data": "not base64"}"#).is_err()
        );
    }

    // An empty document still has to be a document Word opens: one
    // paragraph, and the placeholder date when the request names none.
    #[test]
    fn an_empty_document_is_a_valid_file() {
        let docx = build(&Document::default(), &Limits::DEFAULT).unwrap();
        assert!(docx.bytes.starts_with(b"PK"));
        assert!(docx.bytes.len() > 1000);
    }
}
