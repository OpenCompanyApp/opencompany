//! PPTX: slides in presentation order, rendered as Markdown.
//!
//! A deck is a zip of XML parts. `ppt/presentation.xml` lists the slides by relationship
//! id; `ppt/_rels/presentation.xml.rels` maps those ids to part names, and the order of
//! the list is the order of the deck, which is not always the order of the file names.
//! Each slide part holds a tree of shapes; text sits in `a:t` runs inside `a:p`
//! paragraphs, and tables in `a:tbl`. Speaker notes live in separate parts reached
//! through each slide's own relationships.
//!
//! Each slide becomes one section: a heading with the slide number and title, bullet
//! and numbered paragraphs with their nesting level, plain paragraphs, tables as pipe
//! tables and the notes under a label. Left out on purpose: SmartArt and charts (their
//! text lives in parts of their own; a warning names them), pictures, animations, the
//! `mc:Fallback` copy of shapes and the thumbnail of the slide that the notes page
//! carries.

use crate::archive::Archive;
use crate::error::{DocumentError, malformed};
use crate::model::{Output, Warning};
use crate::text::{OutputBudget, Xml, collapse, markdown_table, reference};
use quick_xml::events::{BytesEnd, BytesStart, Event};
use std::borrow::Cow;
use std::collections::HashMap;

const DRAWING: &str = "http://schemas.openxmlformats.org/drawingml/2006/main";
const PRESENTATION: &str = "http://schemas.openxmlformats.org/presentationml/2006/main";
const RELATIONSHIPS: &str = "http://schemas.openxmlformats.org/package/2006/relationships";
const OFFICE_RELATIONSHIPS: &str =
    "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
const MARKUP: &str = "http://schemas.openxmlformats.org/markup-compatibility/2006";
const NOTES_TYPE: &str =
    "http://schemas.openxmlformats.org/officeDocument/2006/relationships/notesSlide";

/// Namespaces whose attributes are read; an attribute is looked up in each of them.
const ATTRIBUTE_NAMESPACES: &[&str] = &[
    "",
    RELATIONSHIPS,
    PRESENTATION,
    DRAWING,
    OFFICE_RELATIONSHIPS,
];

/// Cap for the small control parts (the presentation list and the relationship files).
const CONTROL_PART_CAP: u64 = 1024 * 1024;

/// Deepest list level that is rendered with indentation.
const MAX_LEVEL: u8 = 8;

pub(crate) fn extract(
    archive: &mut Archive<'_>,
    budget: OutputBudget,
) -> Result<(Output, Vec<Warning>), DocumentError> {
    let presentation = archive
        .read_capped("ppt/presentation.xml", CONTROL_PART_CAP)?
        .ok_or_else(|| DocumentError::Malformed {
            detail: "ppt/presentation.xml is missing".into(),
        })?;
    let rels = archive.read_capped("ppt/_rels/presentation.xml.rels", CONTROL_PART_CAP)?;
    let targets = Relationships::parse(rels.as_deref())?;
    let slides = slide_ids(&presentation)?
        .into_iter()
        .map(|id| {
            targets
                .get(&id)
                .filter(|target| !target.external)
                .map(|target| resolve("ppt", &target.path))
                .ok_or_else(|| DocumentError::Malformed {
                    detail: format!("slide relationship `{id}` has no part"),
                })
        })
        .collect::<Result<Vec<_>, _>>()?;
    let count = u32::try_from(slides.len()).unwrap_or(u32::MAX);
    let mut deck = Deck::new(budget);
    for (index, part) in slides.iter().enumerate() {
        let xml = archive
            .read(part)?
            .ok_or_else(|| DocumentError::Malformed {
                detail: format!("{part} is listed but missing"),
            })?;
        let slide = PartReader::new(&xml, false)?.read()?;
        let rels = archive.read_capped(&slide_rels(part), CONTROL_PART_CAP)?;
        let notes = Relationships::parse(rels.as_deref())?
            .notes
            .as_ref()
            .filter(|target| !target.external)
            .map(|target| resolve(&parent(part), &target.path))
            .map(|part| archive.read(&part))
            .transpose()?
            .flatten();
        let notes = match notes.as_deref() {
            Some(bytes) => PartReader::new(bytes, true)?.read()?.notes,
            None => None,
        };
        deck.slide(index + 1, slide, notes.as_deref())?;
    }
    let warnings = deck.skipped();
    Ok((
        Output::Text {
            text: deck.finish(),
            needs_ocr: false,
            pages: Some(count),
        },
        warnings,
    ))
}

/// A relationship target as written in a `.rels` part.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Target {
    path: String,
    external: bool,
}

/// The relationships of one part.
#[derive(Debug, Default)]
struct Relationships {
    by_id: HashMap<String, Target>,
    notes: Option<Target>,
}

impl Relationships {
    fn parse(rels: Option<&[u8]>) -> Result<Self, DocumentError> {
        let mut map = Self::default();
        let Some(rels) = rels else {
            return Ok(map);
        };
        let mut xml = Xml::new(rels)?;
        loop {
            match xml.read()? {
                Event::Start(start) | Event::Empty(start)
                    if xml
                        .namespaces()
                        .is(start.name(), RELATIONSHIPS, "Relationship") =>
                {
                    let target = Target {
                        path: attribute(&xml, &start, "Target")?
                            .map_or_else(String::new, |v| v.into_owned()),
                        external: matches!(
                            attribute(&xml, &start, "TargetMode")?.as_deref(),
                            Some("External")
                        ),
                    };
                    if matches!(
                        attribute(&xml, &start, "Type")?.as_deref(),
                        Some(NOTES_TYPE)
                    ) {
                        map.notes = Some(target);
                    } else if let Some(id) = attribute(&xml, &start, "Id")? {
                        map.by_id.insert(id.into_owned(), target);
                    }
                }
                Event::Eof => break,
                _ => (),
            }
        }
        Ok(map)
    }

    fn get(&self, id: &str) -> Option<&Target> {
        self.by_id.get(id)
    }
}

/// Slide relationship ids in the order the deck presents them.
fn slide_ids(presentation: &[u8]) -> Result<Vec<String>, DocumentError> {
    let mut xml = Xml::new(presentation)?;
    let mut ids = Vec::new();
    loop {
        match xml.read()? {
            Event::Start(tag) | Event::Empty(tag)
                if xml.namespaces().is(tag.name(), PRESENTATION, "sldId") =>
            {
                if let Some(id) = xml.attribute(&tag, OFFICE_RELATIONSHIPS, "id")? {
                    ids.push(id.into_owned());
                }
            }
            Event::Eof => break,
            _ => (),
        }
    }
    Ok(ids)
}

fn parent(part: &str) -> String {
    part.rsplit_once('/')
        .map_or(String::new(), |(directory, _)| directory.to_string())
}

/// Where the relationships of `part` live.
fn slide_rels(part: &str) -> String {
    let name = part.rsplit_once('/').map_or(part, |(_, name)| name);
    format!("{}/_rels/{name}.rels", parent(part))
}

/// Joins a relationship target onto the directory of the part that references it and
/// folds away `.` and `..` segments. Targets are part names inside the container, never
/// paths on disk, so a lexical join is right; a target that escapes the root lands at
/// the root and then fails to be found.
fn resolve(base: &str, target: &str) -> String {
    let joined = if target.starts_with('/') {
        target.to_string()
    } else {
        format!("{base}/{target}")
    };
    let mut segments: Vec<&str> = Vec::new();
    for segment in joined.split('/') {
        match segment {
            "" | "." => (),
            ".." => {
                segments.pop();
            }
            other => segments.push(other),
        }
    }
    segments.join("/")
}

#[derive(Debug, Default)]
struct Paragraph {
    level: u8,
    bullet: Option<bool>,
    numbered: bool,
    text: String,
}

#[derive(Debug, Default)]
struct Table {
    rows: Vec<Vec<String>>,
    row: Option<Vec<String>>,
    cell: Option<String>,
}

impl Table {
    fn close_cell(&mut self) {
        if let Some(cell) = self.cell.take()
            && let Some(row) = self.row.as_mut()
        {
            row.push(cell.trim().to_string());
        }
    }

    fn close_row(&mut self) {
        self.close_cell();
        if let Some(row) = self.row.take() {
            self.rows.push(row);
        }
    }
}

/// One slide as read from its part.
#[derive(Debug, Default)]
struct Slide {
    title: Option<String>,
    blocks: Vec<String>,
    skipped: Vec<String>,
    /// Set only when the part was read for its notes.
    notes: Option<String>,
}

/// Reads one slide or notes part. Shape by shape, paragraph by paragraph, in document
/// order; group shapes are transparent because only shapes carry text.
struct PartReader<'a> {
    xml: Xml<'a>,
    /// When set, only the body placeholder is kept: that is the speaker notes.
    notes_only: bool,
    slide: Slide,
    shapes: Vec<Shape>,
    tables: Vec<Table>,
    paragraphs: Vec<Paragraph>,
    skipped: usize,
}

/// A shape while it is being read.
#[derive(Debug, Default)]
struct Shape {
    title: bool,
    placeholder: Option<String>,
    paragraphs: Vec<Paragraph>,
}

impl<'a> PartReader<'a> {
    fn new(bytes: &'a [u8], notes_only: bool) -> Result<Self, DocumentError> {
        Ok(Self {
            xml: Xml::new(bytes)?,
            notes_only,
            slide: Slide::default(),
            shapes: Vec::new(),
            tables: Vec::new(),
            paragraphs: Vec::new(),
            skipped: 0,
        })
    }

    fn read(mut self) -> Result<Slide, DocumentError> {
        let mut reading_text = false;
        loop {
            let event = self.xml.read()?;
            if self.skipped > 0 {
                match &event {
                    Event::Start(_) => self.skipped += 1,
                    Event::End(_) => self.skipped -= 1,
                    _ => (),
                }
                continue;
            }
            match event {
                Event::Start(start) => {
                    if self.xml.namespaces().is(start.name(), DRAWING, "t") {
                        reading_text = true;
                    }
                    self.start(&start)?;
                }
                Event::Empty(empty) => self.read_properties(&empty)?,
                Event::End(end) => {
                    if self.xml.namespaces().is(end.name(), DRAWING, "t") {
                        reading_text = false;
                    }
                    self.end(&end)?;
                }
                Event::Text(raw) if reading_text => {
                    if let Some(target) = self.text_target() {
                        target.push_str(&raw.xml10_content());
                    }
                }
                Event::GeneralRef(raw) if reading_text => {
                    if let Some(target) = self.text_target() {
                        target.push(reference(&raw)?);
                    }
                }
                Event::CData(raw) if reading_text => {
                    if let Some(target) = self.text_target() {
                        target.push_str(&raw.xml10_content());
                    }
                }
                Event::Eof => break,
                _ => (),
            }
        }
        Ok(self.slide)
    }

    fn start(&mut self, start: &BytesStart<'_>) -> Result<(), DocumentError> {
        let ns = self.xml.namespaces();
        let name = start.name();
        if ns.is(name, MARKUP, "Fallback") {
            self.skipped = 1;
        } else if ns.is(name, PRESENTATION, "sp") {
            self.shapes.push(Shape::default());
        } else if ns.is(name, DRAWING, "tbl") {
            self.tables.push(Table::default());
        } else if ns.is(name, DRAWING, "tr") {
            if let Some(table) = self.tables.last_mut() {
                table.close_row();
                table.row = Some(Vec::new());
            }
        } else if ns.is(name, DRAWING, "tc") {
            if let Some(table) = self.tables.last_mut() {
                table.close_cell();
                table.cell = Some(String::new());
            }
        } else if ns.is(name, DRAWING, "p") {
            self.paragraphs.push(Paragraph::default());
        } else {
            self.read_properties(start)?;
        }
        Ok(())
    }

    /// Office producers write properties as either start tags or empty tags.
    fn read_properties(&mut self, empty: &BytesStart<'_>) -> Result<(), DocumentError> {
        let ns = self.xml.namespaces();
        let name = empty.name();
        if ns.is(name, PRESENTATION, "ph") {
            let kind = attribute(&self.xml, empty, "type")?.map(|v| v.into_owned());
            if let Some(shape) = self.shapes.last_mut() {
                shape.title = matches!(kind.as_deref(), Some("title" | "ctrTitle"));
                shape.placeholder = kind;
            }
        } else if ns.is(name, DRAWING, "graphicData") {
            // SmartArt and charts keep their text in parts of their own.
            let uri =
                attribute(&self.xml, empty, "uri")?.map_or_else(String::new, |v| v.into_owned());
            for (marker, what) in [("/diagram", "diagram"), ("/chart", "chart")] {
                if uri.contains(marker) && !self.slide.skipped.iter().any(|known| known == what) {
                    self.slide.skipped.push(what.to_string());
                }
            }
        } else if let Some(paragraph) = self.paragraphs.last_mut() {
            // Paragraph properties arrive as empty elements right after `a:p`.
            if ns.is(name, DRAWING, "pPr") {
                paragraph.level = attribute(&self.xml, empty, "lvl")?
                    .and_then(|v| v.parse().ok())
                    .unwrap_or(0);
            } else if ns.is(name, DRAWING, "buChar") {
                paragraph.bullet = Some(true);
            } else if ns.is(name, DRAWING, "buAutoNum") {
                paragraph.numbered = true;
            } else if ns.is(name, DRAWING, "buNone") {
                paragraph.bullet = Some(false);
                paragraph.numbered = false;
            } else if ns.is(name, DRAWING, "br") {
                paragraph.text.push(' ');
            }
        }
        Ok(())
    }

    fn end(&mut self, end: &BytesEnd<'_>) -> Result<(), DocumentError> {
        let ns = self.xml.namespaces();
        let name = end.name();
        if ns.is(name, DRAWING, "p") {
            self.close_paragraph();
        } else if ns.is(name, DRAWING, "tc") {
            if let Some(table) = self.tables.last_mut() {
                table.close_cell();
            }
        } else if ns.is(name, DRAWING, "tr") {
            if let Some(table) = self.tables.last_mut() {
                table.close_row();
            }
        } else if ns.is(name, DRAWING, "tbl") {
            if let Some(table) = self.tables.pop() {
                self.slide.blocks.push(markdown_table(&table.rows));
            }
        } else if ns.is(name, PRESENTATION, "sp")
            && let Some(shape) = self.shapes.pop()
        {
            self.close_shape(shape);
        }
        Ok(())
    }

    /// Where running text goes: the innermost open table cell, else the paragraph.
    fn text_target(&mut self) -> Option<&mut String> {
        if let Some(cell) = self.tables.last_mut().and_then(|table| table.cell.as_mut()) {
            return Some(cell);
        }
        self.paragraphs
            .last_mut()
            .map(|paragraph| &mut paragraph.text)
    }

    fn close_paragraph(&mut self) {
        let Some(paragraph) = self.paragraphs.pop() else {
            return;
        };
        let text = collapse(&paragraph.text);
        if text.is_empty() {
            return;
        }
        if let Some(cell) = self.tables.last_mut().and_then(|table| table.cell.as_mut()) {
            if !cell.is_empty() {
                cell.push('\n');
            }
            cell.push_str(&text);
        } else if let Some(shape) = self.shapes.last_mut() {
            shape.paragraphs.push(Paragraph { text, ..paragraph });
        }
    }

    /// Turns a finished shape into the slide title, a block, or the notes.
    fn close_shape(&mut self, shape: Shape) {
        if self.notes_only {
            if shape.placeholder.as_deref() == Some("body") {
                self.slide.notes = Some(
                    shape
                        .paragraphs
                        .iter()
                        .map(|p| p.text.clone())
                        .collect::<Vec<_>>()
                        .join("\n"),
                );
            }
            return;
        }
        // Body placeholders are bulleted by default in PowerPoint's own masters.
        let default_bullets = matches!(shape.placeholder.as_deref(), Some("body" | "obj"));
        let mut lines = Vec::new();
        let mut counters: Vec<u32> = Vec::new();
        for paragraph in &shape.paragraphs {
            let level = usize::from(paragraph.level.min(MAX_LEVEL));
            let indent = "  ".repeat(level);
            let line = if shape.title {
                paragraph.text.clone()
            } else if paragraph.numbered {
                counters.resize(counters.len().max(level + 1), 0);
                counters[level] += 1;
                counters.truncate(level + 1);
                format!("{indent}{}. {}", counters[level], paragraph.text)
            } else if paragraph.bullet.unwrap_or(default_bullets) {
                format!("{indent}- {}", paragraph.text)
            } else {
                paragraph.text.clone()
            };
            lines.push(line);
        }
        let text = lines.join("\n");
        if text.is_empty() {
            return;
        }
        if shape.title {
            self.slide.title = Some(text);
        } else {
            self.slide.blocks.push(text);
        }
    }
}

/// Renders slides into the final text.
struct Deck {
    budget: OutputBudget,
    blocks: Vec<String>,
    skipped: Vec<String>,
    size: usize,
}

impl Deck {
    fn new(budget: OutputBudget) -> Self {
        Self {
            budget,
            blocks: Vec::new(),
            skipped: Vec::new(),
            size: 0,
        }
    }

    fn slide(
        &mut self,
        number: usize,
        slide: Slide,
        notes: Option<&str>,
    ) -> Result<(), DocumentError> {
        self.push(match &slide.title {
            Some(title) => format!("## Slide {number}: {title}"),
            None => format!("## Slide {number}"),
        });
        for block in slide.blocks {
            self.push(block);
        }
        for what in slide.skipped {
            if !self.skipped.contains(&what) {
                self.skipped.push(what);
            }
        }
        if let Some(notes) = notes {
            self.push(format!("**Notes**\n{notes}"));
        }
        self.budget.check(self.size)
    }

    fn push(&mut self, mut block: String) {
        block.truncate(block.trim_end_matches('\n').len());
        if !block.trim().is_empty() {
            // The first block has a terminal newline. Later blocks add a blank line.
            self.size += block.len() + if self.blocks.is_empty() { 1 } else { 2 };
            self.blocks.push(block);
        }
    }

    fn finish(self) -> String {
        let mut text = self.blocks.join("\n\n");
        text.push('\n');
        text
    }

    fn skipped(&self) -> Vec<Warning> {
        self.skipped
            .iter()
            .map(|what| Warning::skipped(what))
            .collect()
    }
}

fn attribute<'e, 'a>(
    xml: &Xml<'a>,
    start: &'e BytesStart<'a>,
    local: &str,
) -> Result<Option<Cow<'e, str>>, DocumentError> {
    xml.attribute_in(start, ATTRIBUTE_NAMESPACES, local)
        .map_err(|error| malformed("a slide attribute could not be read", &error))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::archive::ArchiveCaps;

    fn deck(parts: &[(&'static str, Vec<u8>)]) -> Result<(Output, Vec<Warning>), DocumentError> {
        let borrowed: Vec<(&str, &[u8])> = parts
            .iter()
            .map(|(name, body)| (*name, body.as_slice()))
            .collect();
        let bytes = crate::tests_support::deflated(&borrowed);
        let mut archive = Archive::open(&bytes, ArchiveCaps::default())?;
        extract(&mut archive, OutputBudget::new(u64::MAX))
    }

    fn shape(placeholder: &str, paragraphs: &[(&str, u8)]) -> String {
        let body = paragraphs
            .iter()
            .map(|(text, level)| {
                format!("<a:p><a:pPr lvl=\"{level}\"/><a:r><a:t>{text}</a:t></a:r></a:p>")
            })
            .collect::<String>();
        format!(
            "<p:sp><p:nvSpPr><p:cNvPr id=\"2\" name=\"Shape\"/><p:cNvSpPr/><p:nvPr><p:ph type=\"{placeholder}\"/></p:nvPr></p:nvSpPr><p:spPr/><p:txBody><a:bodyPr/><a:lstStyle/>{body}</p:txBody></p:sp>"
        )
    }

    fn slide(shapes: &str) -> String {
        format!(
            "<p:sld xmlns:a=\"{DRAWING}\" xmlns:p=\"{PRESENTATION}\" xmlns:r=\"{OFFICE_RELATIONSHIPS}\"><p:cSld><p:spTree><p:nvGrpSpPr><p:cNvPr id=\"1\" name=\"\"/><p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr><p:grpSpPr/>{shapes}</p:spTree></p:cSld></p:sld>"
        )
    }

    const PRESENTATION_LIST: &str = "<p:presentation xmlns:p=\"http://schemas.openxmlformats.org/presentationml/2006/main\" xmlns:r=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships\"><p:sldIdLst><p:sldId id=\"256\" r:id=\"rId3\"/><p:sldId id=\"257\" r:id=\"rId2\"/></p:sldIdLst></p:presentation>";

    // rId3 points at slide2 and rId2 at slide1: the deck's order, not the file names.
    fn parts() -> Vec<(&'static str, Vec<u8>)> {
        vec![
            ("ppt/presentation.xml", PRESENTATION_LIST.as_bytes().to_vec()),
            (
                "ppt/_rels/presentation.xml.rels",
                format!(
                    "<Relationships xmlns=\"{RELATIONSHIPS}\"><Relationship Id=\"rId2\" Type=\"x/slide\" Target=\"slides/slide1.xml\"/><Relationship Id=\"rId3\" Type=\"x/slide\" Target=\"/ppt/slides/slide2.xml\"/></Relationships>"
                )
                .into_bytes(),
            ),
            (
                "ppt/slides/slide1.xml",
                slide(&format!(
                    "{}{}",
                    shape("title", &[("First", 0)]),
                    shape("body", &[("Alpha", 0), ("Beta", 1), ("Gamma", 0)])
                ))
                .into_bytes(),
            ),
            (
                "ppt/slides/slide2.xml",
                slide(&format!(
                    "{}{}",
                    shape("ctrTitle", &[("Second", 0)]),
                    "<p:graphicFrame><a:graphic><a:graphicData uri=\"http://schemas.openxmlformats.org/drawingml/2006/chart\"/></a:graphic></p:graphicFrame>"
                ))
                .into_bytes(),
            ),
            (
                "ppt/slides/_rels/slide2.xml.rels",
                format!(
                    "<Relationships xmlns=\"{RELATIONSHIPS}\"><Relationship Id=\"rId9\" Type=\"{NOTES_TYPE}\" Target=\"../notesSlides/notesSlide2.xml\"/></Relationships>"
                )
                .into_bytes(),
            ),
            (
                "ppt/notesSlides/notesSlide2.xml",
                slide(&format!(
                    "{}{}",
                    shape("sldImg", &[("Second", 0)]),
                    shape("body", &[("Speaker note.", 0)])
                ))
                .into_bytes(),
            ),
        ]
    }

    // Relationship targets are relative to the part that names them and may climb out
    // of their folder or be rooted at the container root.
    #[test]
    fn targets_resolve_relative_to_their_part() {
        assert_eq!(resolve("ppt", "slides/slide1.xml"), "ppt/slides/slide1.xml");
        assert_eq!(
            resolve("ppt", "/ppt/slides/slide1.xml"),
            "ppt/slides/slide1.xml"
        );
        assert_eq!(
            resolve("ppt/slides", "../notesSlides/notesSlide1.xml"),
            "ppt/notesSlides/notesSlide1.xml"
        );
        assert_eq!(resolve("ppt/slides", "../../etc"), "etc");
        assert_eq!(
            slide_rels("ppt/slides/slide1.xml"),
            "ppt/slides/_rels/slide1.xml.rels"
        );
    }

    #[test]
    fn relationship_parts_map_ids_and_find_the_notes() {
        let rels = Relationships::parse(Some(
            format!(
                "<Relationships xmlns=\"{RELATIONSHIPS}\"><Relationship Id=\"rId2\" Type=\"x/slide\" Target=\"slides/slide2.xml\"/><Relationship Id=\"rId9\" Type=\"{NOTES_TYPE}\" Target=\"../notesSlides/notesSlide1.xml\"/><Relationship Id=\"rId5\" Type=\"x\" Target=\"https://example.com\" TargetMode=\"External\"/></Relationships>"
            )
            .as_bytes(),
        ))
        .unwrap();
        assert_eq!(
            rels.get("rId2").map(|t| t.path.as_str()),
            Some("slides/slide2.xml")
        );
        assert!(rels.get("rId5").is_some_and(|t| t.external));
        assert!(
            rels.get("rId9").is_none(),
            "the notes relationship is not looked up by id"
        );
        assert_eq!(
            rels.notes.map(|t| t.path),
            Some("../notesSlides/notesSlide1.xml".into())
        );
        assert_eq!(
            slide_ids(PRESENTATION_LIST.as_bytes()).unwrap(),
            vec!["rId3".to_string(), "rId2".to_string()]
        );
        assert!(Relationships::parse(None).unwrap().notes.is_none());
    }

    // A deck renders in presentation order with titles, indented bullets, the notes of
    // each slide and a warning for what it could not read; the thumbnail copy of the
    // slide inside the notes part is not the notes.
    #[test]
    fn slides_render_in_presentation_order_with_bullets_and_notes() {
        let owned = parts();
        let (output, warnings) = deck(&owned).unwrap();
        assert_eq!(output.pages(), Some(2));
        assert_eq!(
            output.text(),
            "## Slide 1: Second\n\n**Notes**\nSpeaker note.\n\n## Slide 2: First\n\n- Alpha\n  - Beta\n- Gamma\n"
        );
        assert_eq!(warnings, vec![Warning::skipped("chart")]);
    }

    #[test]
    fn a_deck_without_its_presentation_part_is_malformed() {
        let owned = parts();
        let without: Vec<(&'static str, Vec<u8>)> = owned
            .into_iter()
            .filter(|(name, _)| *name != "ppt/presentation.xml")
            .collect();
        assert!(matches!(
            deck(&without),
            Err(DocumentError::Malformed { .. })
        ));
    }

    /// Test-only access to the two text fields of a text output.
    trait TextOutput {
        fn text(&self) -> &str;
        fn pages(&self) -> Option<u32>;
    }

    impl TextOutput for Output {
        fn text(&self) -> &str {
            match self {
                Output::Text { text, .. } => text,
                _ => panic!("expected text"),
            }
        }

        fn pages(&self) -> Option<u32> {
            match self {
                Output::Text { pages, .. } => *pages,
                _ => panic!("expected text"),
            }
        }
    }
}
