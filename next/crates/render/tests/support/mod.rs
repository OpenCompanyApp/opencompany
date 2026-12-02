//! Helpers shared by the integration tests of `opencompany-render`.
//!
//! Every helper reads a finished file back the way a consumer would: the
//! spreadsheet with `calamine`, the document and the sheet XML with a zip
//! reader and an XML parser, the PDF with `lopdf`.

#![allow(dead_code)]

use std::collections::BTreeMap;
use std::io::{Cursor, Read};

use base64::Engine as _;
use calamine::{Data, Reader};
use opencompany_render::Limits;
use roxmltree::Document;

/// The namespace of the body text in a `.docx` file.
pub const WORD_NS: &str = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";
/// The namespace of a drawing's extent in a `.docx` file.
pub const DRAWING_NS: &str =
    "http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing";
/// English metric units per pixel at 96 dots per inch.
pub const EMU_PER_PX: u64 = 9525;

/// The limits the fixtures were recorded with.
pub fn limits() -> Limits {
    Limits::DEFAULT
}

/// A test image: a colour gradient, so a renderer that keeps it can be told
/// apart from one that draws a flat fill.
pub fn image(format: image::ImageFormat, width: u32, height: u32) -> Vec<u8> {
    let mut pixels = image::RgbImage::new(width, height);
    for (x, y, pixel) in pixels.enumerate_pixels_mut() {
        *pixel = image::Rgb([(x % 256) as u8, (y % 256) as u8, 0x80]);
    }
    let mut encoded = Cursor::new(Vec::new());
    image::DynamicImage::ImageRgb8(pixels)
        .write_to(&mut encoded, format)
        .expect("the test image encodes");
    encoded.into_inner()
}

/// A PNG whose header claims `width` by `height` pixels although it holds a
/// four by four image: a small file that asks to be expanded hugely.
pub fn png_claiming(width: u32, height: u32) -> Vec<u8> {
    let mut png = image(image::ImageFormat::Png, 4, 4);
    // The first chunk is IHDR: signature, length, type, then width and height.
    png[16..20].copy_from_slice(&width.to_be_bytes());
    png[20..24].copy_from_slice(&height.to_be_bytes());
    let crc = crc32(&png[12..29]);
    png[29..33].copy_from_slice(&crc.to_be_bytes());
    png
}

fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = u32::MAX;
    for byte in bytes {
        crc ^= u32::from(*byte);
        for _ in 0..8 {
            crc = if crc & 1 == 1 {
                0xEDB8_8320 ^ (crc >> 1)
            } else {
                crc >> 1
            };
        }
    }
    !crc
}

/// `data` as the base64 the wire form carries.
pub fn base64(data: &[u8]) -> String {
    base64::engine::general_purpose::STANDARD.encode(data)
}

/// Every part of a zip container, by name.
pub fn zip_parts(bytes: &[u8]) -> BTreeMap<String, Vec<u8>> {
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes)).expect("a zip container");
    let mut parts = BTreeMap::new();
    for index in 0..archive.len() {
        let mut part = archive.by_index(index).expect("a zip entry");
        let name = part.name().expect("a zip entry name").to_string();
        let mut data = Vec::new();
        part.read_to_end(&mut data).expect("a zip entry's bytes");
        parts.insert(name, data);
    }
    parts
}

/// Text with runs of whitespace collapsed to one space.
pub fn squash(text: &str) -> String {
    text.split_whitespace().collect::<Vec<&str>>().join(" ")
}

/// A part of a zip container as text.
pub fn part_text(parts: &BTreeMap<String, Vec<u8>>, name: &str) -> String {
    String::from_utf8_lossy(&parts[name]).into_owned()
}

/// The text of each PDF page with all whitespace removed.
///
/// The typesetter writes each word as its own text run and positions it with
/// a transform, so a reader that concatenates runs, as `lopdf` does, loses
/// some spaces. The characters themselves are exact, which is what the tests
/// compare; use [`has`] to look for a fragment.
pub fn pdf_text(bytes: &[u8]) -> Vec<String> {
    let document = lopdf::Document::load_mem(bytes).expect("a PDF");
    document
        .get_pages()
        .keys()
        .map(|page| compact(&document.extract_text(&[*page]).expect("page text")))
        .collect()
}

/// Text with all whitespace removed.
pub fn compact(text: &str) -> String {
    text.chars().filter(|ch| !ch.is_whitespace()).collect()
}

/// Whether page text, as [`pdf_text`] returns it, contains a fragment.
pub fn has(page_text: &str, fragment: &str) -> bool {
    page_text.contains(&compact(fragment))
}

/// The PDF's document information dictionary, such as `CreationDate`.
pub fn pdf_info(bytes: &[u8]) -> BTreeMap<String, String> {
    let document = lopdf::Document::load_mem(bytes).expect("a PDF");
    let mut info = BTreeMap::new();
    let Ok(info_id) = document.trailer.get(b"Info") else {
        return info;
    };
    let Ok((_, Object::Dictionary(dictionary))) = document.dereference(info_id) else {
        return info;
    };
    for (key, value) in dictionary.iter() {
        if let Object::String(text, _) = value {
            info.insert(
                String::from_utf8_lossy(key).into_owned(),
                String::from_utf8_lossy(text).into_owned(),
            );
        }
    }
    info
}

use lopdf::Object;

/// The names of the fonts embedded in a PDF, subset tags removed.
pub fn pdf_fonts(bytes: &[u8]) -> Vec<String> {
    let document = lopdf::Document::load_mem(bytes).expect("a PDF");
    let mut fonts = Vec::new();
    for object in document.objects.values() {
        let Object::Dictionary(dictionary) = object else {
            continue;
        };
        let is_font = dictionary.get(b"Type").ok() == Some(&Object::Name(b"Font".to_vec()));
        let Some(Object::Name(name)) = dictionary.get(b"BaseFont").ok().cloned() else {
            continue;
        };
        if is_font {
            let name = String::from_utf8_lossy(&name).into_owned();
            // Subset fonts are prefixed with six letters and a plus sign.
            fonts.push(
                name.split_once('+')
                    .map_or(name.clone(), |(_, rest)| rest.to_owned()),
            );
        }
    }
    fonts.sort();
    fonts.dedup();
    fonts
}

/// One styled run of text, read back from a document.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Run {
    pub text: String,
    pub bold: bool,
    pub italic: bool,
}

/// One top-level element of a document body, read back from the XML.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Block {
    /// A paragraph.
    Paragraph {
        /// The style id, such as `Heading2`.
        style: Option<String>,
        /// Its runs.
        runs: Vec<Run>,
        /// The numbering id and level, when it is a list item.
        list: Option<(String, usize)>,
        /// The size in pixels of the picture it holds.
        picture: Option<(u32, u32)>,
        /// Whether it starts a new page.
        page_break: bool,
    },
    /// A table, row by row.
    Table(Vec<Vec<String>>),
}

/// The body of a `.docx` file as blocks.
pub fn docx_blocks(bytes: &[u8]) -> Vec<Block> {
    let parts = zip_parts(bytes);
    let text = part_text(&parts, "word/document.xml");
    let document = Document::parse(&text).expect("well-formed XML");
    let body = document
        .descendants()
        .find(|node| node.has_tag_name((WORD_NS, "body")))
        .expect("a document body");
    body.children()
        // The body ends with the section properties, which is not a block.
        .filter(|node| node.is_element() && !node.has_tag_name((WORD_NS, "sectPr")))
        .map(|node| match node.tag_name() {
            name if name == (WORD_NS, "p").into() => paragraph(node),
            name if name == (WORD_NS, "tbl").into() => Block::Table(
                node.children()
                    .filter(|row| row.has_tag_name((WORD_NS, "tr")))
                    .map(|row| {
                        row.children()
                            .filter(|cell| cell.has_tag_name((WORD_NS, "tc")))
                            .map(|cell| cell_text(cell))
                            .collect()
                    })
                    .collect(),
            ),
            _ => Block::Paragraph {
                style: None,
                runs: Vec::new(),
                list: None,
                picture: None,
                page_break: false,
            },
        })
        .collect()
}

fn paragraph(node: roxmltree::Node<'_, '_>) -> Block {
    let property = node
        .children()
        .find(|child| child.has_tag_name((WORD_NS, "pPr")));
    let style = property
        .and_then(|property| {
            property
                .children()
                .find(|child| child.has_tag_name((WORD_NS, "pStyle")))
        })
        .and_then(|style| style.attribute((WORD_NS, "val")))
        .map(str::to_owned);
    let numbering = property.and_then(|property| {
        property
            .children()
            .find(|child| child.has_tag_name((WORD_NS, "numPr")))
    });
    let attribute = |parent: Option<roxmltree::Node<'_, '_>>, name: &str| {
        parent?
            .children()
            .find(|child| child.has_tag_name((WORD_NS, name)))
            .and_then(|child| child.attribute((WORD_NS, "val")))
            .map(str::to_owned)
    };
    let list = numbering.map(|numbering| {
        (
            attribute(Some(numbering), "numId").unwrap_or_default(),
            attribute(Some(numbering), "ilvl")
                .and_then(|level| level.parse().ok())
                .unwrap_or(0),
        )
    });
    let page_break = node.descendants().any(|descendant| {
        descendant.has_tag_name((WORD_NS, "br"))
            && descendant.attribute((WORD_NS, "type")) == Some("page")
    });
    let picture = node
        .descendants()
        .find(|descendant| descendant.has_tag_name((DRAWING_NS, "extent")))
        .map(|extent| {
            let length = |name: &str| {
                extent
                    .attribute(name)
                    .and_then(|value| value.parse::<u64>().ok())
                    .unwrap_or(0)
                    / EMU_PER_PX
            };
            (
                u32::try_from(length("cx")).unwrap_or(0),
                u32::try_from(length("cy")).unwrap_or(0),
            )
        });
    let runs = node
        .children()
        .filter(|child| child.has_tag_name((WORD_NS, "r")))
        .map(|run| {
            let flagged = |flag: &str| {
                run.children()
                    .find(|child| child.has_tag_name((WORD_NS, "rPr")))
                    .is_some_and(|property| {
                        property.children().any(|child| {
                            child.has_tag_name((WORD_NS, flag))
                                && !matches!(child.attribute((WORD_NS, "val")), Some("0" | "false"))
                        })
                    })
            };
            let text = run
                .children()
                .map(|child| match child.tag_name() {
                    name if name == (WORD_NS, "t").into() => child.text().unwrap_or_default(),
                    name if name == (WORD_NS, "br").into() => "\n",
                    _ => "",
                })
                .collect();
            Run {
                text,
                bold: flagged("b"),
                italic: flagged("i"),
            }
        })
        .collect();
    Block::Paragraph {
        style,
        runs,
        list,
        picture,
        page_break,
    }
}

/// The text of a table cell, one line per paragraph.
fn cell_text(cell: roxmltree::Node<'_, '_>) -> String {
    cell.children()
        .filter(|paragraph| paragraph.has_tag_name((WORD_NS, "p")))
        .map(|paragraph| {
            paragraph
                .descendants()
                .filter(|node| node.has_tag_name((WORD_NS, "t")))
                .map(|text| text.text().unwrap_or_default())
                .collect()
        })
        .collect::<Vec<String>>()
        .join("\n")
}

/// The `docProps/core.xml` part as `title`, `creator`, `created` and `subject`.
pub fn docx_core(bytes: &[u8]) -> BTreeMap<String, String> {
    let parts = zip_parts(bytes);
    let text = part_text(&parts, "docProps/core.xml");
    let core = Document::parse(&text).expect("well-formed XML");
    core.root_element()
        .children()
        .filter(|node| node.is_element())
        .map(|node| {
            let key = match node.tag_name().name() {
                "title" => "title",
                "creator" => "creator",
                "subject" => "subject",
                "created" => "created",
                "modified" => "modified",
                _ => node.tag_name().name(),
            };
            (key.to_owned(), node.text().unwrap_or_default().to_owned())
        })
        .collect()
}

/// The sheets of an `.xlsx` file as plain values, read back with `calamine`:
/// `[{"name": ..., "rows": [[...], ...]}, ...]`.
///
/// Dates and times come back as ISO 8601 text, formulas as their stored
/// result, empty cells as `null`.
pub fn xlsx_sheets(bytes: &[u8]) -> serde_json::Value {
    let mut workbook =
        calamine::open_workbook_auto_from_rs(Cursor::new(bytes)).expect("an xlsx file");
    let mut sheets = Vec::new();
    for index in 0..workbook.sheet_names().len() {
        let range = workbook
            .worksheet_range_at(index)
            .expect("a sheet")
            .expect("the sheet's cells");
        let rows: Vec<Vec<serde_json::Value>> = range
            .rows()
            .map(|row| row.iter().map(cell_value).collect())
            .collect();
        sheets.push(serde_json::json!({ "name": workbook.sheet_names()[index], "rows": rows }));
    }
    serde_json::Value::Array(sheets)
}

fn cell_value(data: &Data) -> serde_json::Value {
    match data {
        Data::Empty => serde_json::Value::Null,
        Data::Int(value) => (*value).into(),
        Data::Float(value) => (*value).into(),
        Data::String(value) => value.clone().into(),
        Data::Bool(value) => (*value).into(),
        Data::DateTime(value) => {
            let (year, month, day, hour, minute, second, _) = value.to_ymd_hms_milli();
            if value.is_duration() {
                format!("{hour:02}:{minute:02}:{second:02}").into()
            } else if (hour, minute, second) == (0, 0, 0) {
                format!("{year:04}-{month:02}-{day:02}").into()
            } else {
                format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}").into()
            }
        }
        Data::DateTimeIso(value) | Data::DurationIso(value) => value.clone().into(),
        Data::Error(error) => format!("{error:?}").into(),
    }
}

/// A PNG decoded to its pixels.
pub fn rgba(png: &[u8]) -> image::RgbaImage {
    image::load_from_memory(png).expect("a PNG").to_rgba8()
}

/// How many pixels of an image differ from the colour at its top-left corner.
pub fn ink(image: &image::RgbaImage) -> u32 {
    let corner = image.get_pixel(0, 0).0;
    image.pixels().filter(|pixel| pixel.0 != corner).count() as u32
}
