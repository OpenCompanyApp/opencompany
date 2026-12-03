//! DOCX: the main document part rendered as Markdown in reading order.
//!
//! Word stores a document as a tree of paragraphs, tables and content controls in
//! `word/document.xml`, with paragraph styles in `word/styles.xml` and list definitions
//! in `word/numbering.xml`. The renderer walks the body once and emits, in document
//! order: headings as `#` lines (resolved through the style's *name*, because the style
//! id is locale-dependent), list items as bullets or numbers with their nesting level,
//! and tables as pipe tables whose first row is the header. Plain paragraphs are
//! separated by a blank line; consecutive list items by a single line break.
//!
//! What is left out on purpose: deleted tracked changes, field codes (their results
//! stay), the `mc:Fallback` copy of text boxes (which would duplicate every text box),
//! images, headers, footers, comments and page layout. Footnotes and endnotes are
//! appended at the end under their own headings: they are text a reader needs, but they
//! have no line of their own in a Markdown projection. Manual line breaks inside a
//! paragraph are folded into spaces.

use crate::archive::Archive;
use crate::error::DocumentError;
use crate::model::Output;
use crate::text::{Namespaces, OutputBudget, Xml, collapse, markdown_table, reference};
use quick_xml::events::{BytesEnd, BytesStart, Event};
use std::borrow::Cow;
use std::collections::HashMap;

const MAIN: &str = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";
const MARKUP: &str = "http://schemas.openxmlformats.org/markup-compatibility/2006";

/// Projects the document body, then its footnotes and endnotes.
pub(crate) fn extract(
    archive: &mut Archive<'_>,
    budget: OutputBudget,
) -> Result<Output, DocumentError> {
    let document = archive
        .read("word/document.xml")?
        .ok_or_else(|| DocumentError::Malformed {
            detail: "word/document.xml is missing".into(),
        })?;
    let styles = Styles::parse(
        archive.read("word/styles.xml")?.as_deref(),
        archive.read("word/numbering.xml")?.as_deref(),
    )?;
    let mut renderer = Renderer::new(&styles, budget);
    renderer.run(&document)?;
    renderer.notes("Footnotes", archive.read("word/footnotes.xml")?.as_deref())?;
    renderer.notes("Endnotes", archive.read("word/endnotes.xml")?.as_deref())?;
    let text = renderer.finish();
    budget.check(text.len())?;
    Ok(Output::Text {
        text,
        needs_ocr: false,
        pages: None,
    })
}

/// How a list level numbers its items.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ListFormat {
    Bullet,
    Decimal,
    LowerLetter,
    UpperLetter,
    LowerRoman,
    UpperRoman,
    None,
}

impl ListFormat {
    fn parse(name: &str) -> Self {
        match name {
            "decimal" => Self::Decimal,
            "lowerLetter" => Self::LowerLetter,
            "upperLetter" => Self::UpperLetter,
            "lowerRoman" => Self::LowerRoman,
            "upperRoman" => Self::UpperRoman,
            "none" => Self::None,
            _ => Self::Bullet,
        }
    }

    /// The marker for the `n`-th item. Bullets mark themselves; letters and numerals
    /// cover their usual range and then fall back to decimals.
    fn marker(self, n: u32) -> String {
        match self {
            Self::Bullet | Self::None => "-".to_string(),
            Self::Decimal => format!("{n}."),
            Self::LowerLetter => letters(n).unwrap_or_else(|| format!("{n}.")),
            Self::UpperLetter => {
                letters(n).map_or_else(|| format!("{n}."), |text| text.to_uppercase())
            }
            Self::LowerRoman => numerals(n).unwrap_or_else(|| format!("{n}.")),
            Self::UpperRoman => {
                numerals(n).map_or_else(|| format!("{n}."), |text| text.to_uppercase())
            }
        }
    }
}

/// `n` as spreadsheet-style letters (`a`, `z`, `aa`); `None` past `zz`.
fn letters(mut n: u32) -> Option<String> {
    if n == 0 || n > 26 * 26 {
        return None;
    }
    let mut out = Vec::new();
    while n > 0 {
        n -= 1;
        out.push(b'a' + (n % 26) as u8);
        n /= 26;
    }
    out.reverse();
    String::from_utf8(out)
        .ok()
        .map(|letters| format!("{letters}."))
}

/// `n` as Roman numerals; `None` past 3999.
fn numerals(mut n: u32) -> Option<String> {
    const TABLE: [(u32, &str); 13] = [
        (1000, "M"),
        (900, "CM"),
        (500, "D"),
        (400, "CD"),
        (100, "C"),
        (90, "XC"),
        (50, "L"),
        (40, "XL"),
        (10, "X"),
        (9, "IX"),
        (5, "V"),
        (4, "IV"),
        (1, "I"),
    ];
    if n == 0 || n > 3999 {
        return None;
    }
    let mut out = String::new();
    for (value, digits) in TABLE {
        while n >= value {
            out.push_str(digits);
            n -= value;
        }
    }
    Some(format!("{out}."))
}

/// The list definition a paragraph points at: a numbering id and a nesting level.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct ListRef {
    num_id: String,
    level: u8,
}

/// Everything `styles.xml` and `numbering.xml` say that the body needs.
#[derive(Debug, Default)]
struct Styles {
    /// Style id to its lowercase name.
    names: HashMap<String, String>,
    /// Paragraph styles that carry their own list binding (such as "List Bullet").
    lists: HashMap<String, ListRef>,
    numbering: Numbering,
}

#[derive(Debug, Default)]
struct Numbering {
    /// `abstractNumId` to its levels, indexed by `ilvl`.
    abstracts: HashMap<String, Vec<ListFormat>>,
    /// `numId` to its `abstractNumId`.
    nums: HashMap<String, String>,
}

impl Numbering {
    /// The format of one level; bullets when the definition is missing, which is how
    /// Word shows an unknown list.
    fn format(&self, list: &ListRef) -> ListFormat {
        self.nums
            .get(&list.num_id)
            .and_then(|abstract_id| self.abstracts.get(abstract_id))
            .and_then(|levels| levels.get(usize::from(list.level)))
            .copied()
            .unwrap_or(ListFormat::Bullet)
    }
}

impl Styles {
    fn parse(styles: Option<&[u8]>, numbering: Option<&[u8]>) -> Result<Self, DocumentError> {
        Self {
            numbering: parse_numbering(numbering)?,
            ..Self::default()
        }
        .with_styles(styles)
    }

    fn with_styles(mut self, styles: Option<&[u8]>) -> Result<Self, DocumentError> {
        let Some(styles) = styles else {
            return Ok(self);
        };
        let mut xml = Xml::new(styles)?;
        let mut style: Option<(String, Option<String>, u8)> = None;
        loop {
            match xml.read()? {
                Event::Start(start) if is(xml.namespaces(), start.name(), "style") => {
                    style = Some((
                        attribute(&xml, &start, "styleId")?
                            .map_or_else(String::new, |v| v.into_owned()),
                        None,
                        0,
                    ));
                }
                Event::Empty(empty) => {
                    let ns = xml.namespaces();
                    let Some((id, num_id, level)) = style.as_mut() else {
                        continue;
                    };
                    if ns.is(empty.name(), MAIN, "name") && !id.is_empty() {
                        if let Some(name) = attribute(&xml, &empty, "val")? {
                            self.names.insert(id.clone(), name.to_lowercase());
                        }
                    } else if ns.is(empty.name(), MAIN, "numId") {
                        *num_id = attribute(&xml, &empty, "val")?.map(|v| v.into_owned());
                    } else if ns.is(empty.name(), MAIN, "ilvl") {
                        *level = attribute(&xml, &empty, "val")?
                            .and_then(|v| v.parse().ok())
                            .unwrap_or(0);
                    }
                }
                Event::End(end) if is(xml.namespaces(), end.name(), "style") => {
                    if let Some((id, Some(num_id), level)) = style.take() {
                        self.lists.insert(id, ListRef { num_id, level });
                    }
                }
                Event::Eof => break,
                _ => (),
            }
        }
        Ok(self)
    }

    /// The Markdown heading level (1 to 9) of a paragraph style, if it is a heading.
    fn heading_level(&self, style_id: &str) -> Option<u8> {
        let name = self.names.get(style_id).map_or(style_id, String::as_str);
        name.trim()
            .to_ascii_lowercase()
            .strip_prefix("heading")?
            .trim()
            .parse::<u8>()
            .ok()
            .filter(|level| (1..=9).contains(level))
    }

    fn list(&self, style_id: &str) -> Option<&ListRef> {
        self.lists.get(style_id)
    }
}

fn parse_numbering(numbering: Option<&[u8]>) -> Result<Numbering, DocumentError> {
    let mut result = Numbering::default();
    let Some(numbering) = numbering else {
        return Ok(result);
    };
    let mut xml = Xml::new(numbering)?;
    let mut abstract_id = String::new();
    let mut levels: Vec<ListFormat> = Vec::new();
    let mut level = 0usize;
    let mut num_id: Option<String> = None;
    loop {
        match xml.read()? {
            Event::Start(start) if is(xml.namespaces(), start.name(), "abstractNum") => {
                abstract_id = attribute(&xml, &start, "abstractNumId")?
                    .map_or_else(String::new, |v| v.into_owned());
                levels.clear();
            }
            Event::Start(start) if is(xml.namespaces(), start.name(), "num") => {
                num_id = attribute(&xml, &start, "numId")?.map(|v| v.into_owned());
            }
            Event::Start(start) if is(xml.namespaces(), start.name(), "lvl") => {
                level = attribute(&xml, &start, "ilvl")?
                    .and_then(|v| v.parse::<u8>().ok())
                    .map_or(0, usize::from);
            }
            Event::Empty(empty) => {
                let ns = xml.namespaces();
                if ns.is(empty.name(), MAIN, "numFmt") {
                    let format =
                        attribute(&xml, &empty, "val")?.map_or(String::new(), |v| v.into_owned());
                    levels.resize(levels.len().max(level + 1), ListFormat::Bullet);
                    levels[level] = ListFormat::parse(&format);
                } else if ns.is(empty.name(), MAIN, "abstractNumId")
                    && let (Some(num_id), Some(target)) =
                        (num_id.take(), attribute(&xml, &empty, "val")?)
                {
                    result.nums.insert(num_id, target.into_owned());
                }
            }
            Event::End(end) if is(xml.namespaces(), end.name(), "abstractNum") => {
                result
                    .abstracts
                    .insert(abstract_id.clone(), levels.split_off(0));
                abstract_id.clear();
            }
            Event::Eof => break,
            _ => (),
        }
    }
    Ok(result)
}

/// Whether a start or end tag is `local` in the WordprocessingML namespace.
fn is(ns: Namespaces<'_>, name: quick_xml::name::QName<'_>, local: &str) -> bool {
    ns.is(name, MAIN, local)
}

fn attribute<'e, 'a>(
    xml: &Xml<'a>,
    start: &'e BytesStart<'a>,
    local: &str,
) -> Result<Option<Cow<'e, str>>, DocumentError> {
    xml.attribute(start, MAIN, local)
}

/// A paragraph while it is being read.
#[derive(Debug, Default)]
struct Paragraph {
    style: String,
    /// Heading level from the paragraph's own `w:outlineLvl`.
    outline: Option<u8>,
    num_id: Option<String>,
    list_level: u8,
    text: String,
}

/// A table while it is being read. Cells collect the text of their paragraphs.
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

/// A finished block with whether it is a list item.
struct Block {
    text: String,
    list: bool,
}

struct Renderer<'a> {
    styles: &'a Styles,
    budget: OutputBudget,
    blocks: Vec<Block>,
    /// Item counters per list definition and level.
    counters: HashMap<ListRef, u32>,
    /// Open paragraphs, innermost last. A text box inside a paragraph nests.
    paragraphs: Vec<Paragraph>,
    /// Open tables, innermost last.
    tables: Vec<Table>,
    /// Depth inside a subtree that is not rendered: `mc:Fallback` and `w:instrText`.
    skipped: usize,
    reading_text: bool,
    size: usize,
}

impl<'a> Renderer<'a> {
    fn new(styles: &'a Styles, budget: OutputBudget) -> Self {
        Self {
            styles,
            budget,
            blocks: Vec::new(),
            counters: HashMap::new(),
            paragraphs: Vec::new(),
            tables: Vec::new(),
            skipped: 0,
            reading_text: false,
            size: 0,
        }
    }

    fn run(&mut self, document: &[u8]) -> Result<(), DocumentError> {
        let mut xml = Xml::new(document)?;
        loop {
            let event = xml.read()?;
            if self.skipped > 0 {
                match &event {
                    Event::Start(_) => self.skipped += 1,
                    Event::End(_) => self.skipped -= 1,
                    _ => (),
                }
                continue;
            }
            match event {
                Event::Start(start) => self.start(&xml, &start)?,
                Event::Empty(empty) => self.empty(&xml, &empty)?,
                Event::End(end) => self.end(&xml, &end)?,
                Event::Text(raw) if self.reading_text => {
                    if let Some(target) = self.text_target() {
                        target.push_str(&raw.xml10_content());
                    }
                }
                Event::CData(raw) if self.reading_text => {
                    if let Some(target) = self.text_target() {
                        target.push_str(&raw.xml10_content());
                    }
                }
                Event::GeneralRef(raw) if self.reading_text => {
                    if let Some(target) = self.text_target() {
                        target.push(reference(&raw)?);
                    }
                }
                Event::Eof => break,
                _ => (),
            }
        }
        Ok(())
    }

    /// Appends the text of `word/footnotes.xml` or `word/endnotes.xml` as a list under
    /// a heading.
    fn notes(&mut self, title: &str, part: Option<&[u8]>) -> Result<(), DocumentError> {
        let Some(part) = part else {
            return Ok(());
        };
        let mut xml = Xml::new(part)?;
        let mut note: Option<String> = None;
        let mut notes: Vec<String> = Vec::new();
        let mut reading_text = false;
        loop {
            match xml.read()? {
                Event::Start(start)
                    if is(xml.namespaces(), start.name(), "footnote")
                        || is(xml.namespaces(), start.name(), "endnote") =>
                {
                    // The separator notes (ids -1 and 0) carry no text of their own.
                    let is_note = attribute(&xml, &start, "id")?
                        .and_then(|id| id.parse::<i64>().ok())
                        .is_some_and(|id| id >= 0);
                    note = is_note.then(String::new);
                }
                Event::Start(start) if is(xml.namespaces(), start.name(), "t") => {
                    reading_text = true
                }
                Event::End(end) if is(xml.namespaces(), end.name(), "t") => reading_text = false,
                Event::Text(raw) if reading_text => {
                    if let Some(note) = note.as_mut() {
                        note.push_str(&raw.xml10_content());
                    }
                }
                Event::GeneralRef(raw) if reading_text => {
                    if let Some(note) = note.as_mut() {
                        note.push(reference(&raw)?);
                    }
                }
                Event::End(end)
                    if is(xml.namespaces(), end.name(), "footnote")
                        || is(xml.namespaces(), end.name(), "endnote") =>
                {
                    if let Some(text) = note.take() {
                        let text = collapse(&text);
                        if !text.is_empty() {
                            notes.push(text);
                        }
                    }
                }
                Event::Eof => break,
                _ => (),
            }
        }
        if !notes.is_empty() {
            self.push(format!("## {title}"), false);
            let items: Vec<String> = notes.iter().map(|note| format!("- {note}")).collect();
            self.push(items.join("\n"), true);
        }
        Ok(())
    }

    fn finish(mut self) -> String {
        // A document that ends inside a paragraph or a table still keeps that text.
        while !self.paragraphs.is_empty() {
            self.close_paragraph();
        }
        while self.close_table() {}
        let mut text = String::new();
        let mut previous_list = false;
        for block in self.blocks {
            if !text.is_empty() && !(block.list && previous_list) {
                text.push('\n');
            }
            text.push_str(&block.text);
            text.push('\n');
            previous_list = block.list;
        }
        text
    }

    fn push(&mut self, mut text: String, list: bool) {
        text.truncate(text.trim_end_matches('\n').len());
        if !text.trim().is_empty() {
            self.size += text.len();
            self.blocks.push(Block { text, list });
        }
    }

    /// Paragraphs preserve their boundaries when added to a table cell.
    fn text_target(&mut self) -> Option<&mut String> {
        self.paragraphs
            .last_mut()
            .map(|paragraph| &mut paragraph.text)
    }

    fn start(&mut self, xml: &Xml<'_>, start: &BytesStart<'_>) -> Result<(), DocumentError> {
        let ns = xml.namespaces();
        if ns.is(start.name(), MARKUP, "Fallback")
            || ns.is(start.name(), MAIN, "instrText")
            || ns.is(start.name(), MAIN, "del")
        {
            self.skipped = 1;
        } else if is(ns, start.name(), "t") {
            self.reading_text = true;
        } else if is(ns, start.name(), "p") {
            // Properties follow as empty elements inside the paragraph.
            self.paragraphs.push(Paragraph::default());
        } else if is(ns, start.name(), "tbl") {
            self.tables.push(Table::default());
        } else if is(ns, start.name(), "tr") {
            if let Some(table) = self.tables.last_mut() {
                table.close_row();
                table.row = Some(Vec::new());
            }
        } else if is(ns, start.name(), "tc")
            && let Some(table) = self.tables.last_mut()
        {
            table.close_cell();
            table.cell = Some(String::new());
        }
        Ok(())
    }

    fn empty(&mut self, xml: &Xml<'_>, empty: &BytesStart<'_>) -> Result<(), DocumentError> {
        let ns = xml.namespaces();
        if is(ns, empty.name(), "tab") {
            if let Some(target) = self.text_target() {
                target.push('\t');
            }
        } else if is(ns, empty.name(), "br") || is(ns, empty.name(), "cr") {
            if let Some(target) = self.text_target() {
                target.push('\n');
            }
        } else if let Some(paragraph) = self.paragraphs.last_mut() {
            // Paragraph properties arrive as empty elements right after `w:p`.
            if is(ns, empty.name(), "pStyle") && paragraph.style.is_empty() {
                if let Some(value) = attribute(xml, empty, "val")? {
                    paragraph.style = value.into_owned();
                }
            } else if is(ns, empty.name(), "numId") {
                paragraph.num_id = attribute(xml, empty, "val")?.map(Cow::into_owned);
            } else if is(ns, empty.name(), "ilvl") {
                paragraph.list_level = attribute(xml, empty, "val")?
                    .and_then(|value| value.parse().ok())
                    .unwrap_or(0);
            } else if is(ns, empty.name(), "outlineLvl") {
                paragraph.outline = attribute(xml, empty, "val")?
                    .and_then(|value| value.parse::<u8>().ok())
                    .filter(|level| *level < 9)
                    .map(|level| level + 1);
            }
        }
        Ok(())
    }

    fn end(&mut self, xml: &Xml<'_>, end: &BytesEnd<'_>) -> Result<(), DocumentError> {
        let ns = xml.namespaces();
        if is(ns, end.name(), "t") {
            self.reading_text = false;
        } else if is(ns, end.name(), "p") {
            self.close_paragraph();
        } else if is(ns, end.name(), "tc") {
            if let Some(table) = self.tables.last_mut() {
                table.close_cell();
            }
        } else if is(ns, end.name(), "tr") {
            if let Some(table) = self.tables.last_mut() {
                table.close_row();
            }
        } else if is(ns, end.name(), "tbl") {
            self.close_table();
        }
        self.budget.check(self.size)
    }

    fn close_paragraph(&mut self) {
        let Some(paragraph) = self.paragraphs.pop() else {
            return;
        };
        // Preserve manual breaks within table cells as well as paragraph boundaries.
        if let Some(cell) = self.tables.last_mut().and_then(|table| table.cell.as_mut()) {
            let text = paragraph.text.trim();
            if !text.is_empty() {
                if !cell.is_empty() {
                    cell.push('\n');
                }
                cell.push_str(text);
            }
            return;
        }
        let text = collapse(&paragraph.text);
        if text.is_empty() {
            return;
        }
        // Numbering written on the paragraph wins; a list-bound style (such as "List
        // Bullet") applies when the paragraph carries none of its own.
        let list = match paragraph.num_id {
            Some(num_id) if num_id == "0" => None,
            Some(num_id) => Some(ListRef {
                num_id,
                level: paragraph.list_level,
            }),
            None => self.styles.list(&paragraph.style).cloned(),
        };
        let heading = paragraph
            .outline
            .or_else(|| self.styles.heading_level(&paragraph.style));
        let (block, is_list) = match (heading, list) {
            (Some(level), _) => (
                format!("{} {text}", "#".repeat(usize::from(level.min(6)))),
                false,
            ),
            (None, Some(list)) => (self.list_item(&list, &text), true),
            (None, None) => (text, false),
        };
        self.push(block, is_list);
    }

    fn list_item(&mut self, list: &ListRef, text: &str) -> String {
        let counter = self.counters.entry(list.clone()).or_default();
        *counter += 1;
        let marker = self.styles.numbering.format(list).marker(*counter);
        // Deeper levels restart after a shallower item, as Word numbers them.
        self.counters
            .retain(|other, _| other.num_id != list.num_id || other.level <= list.level);
        format!("{}{marker} {text}", "  ".repeat(usize::from(list.level)))
    }

    /// Closes the innermost table. Returns whether one was open.
    fn close_table(&mut self) -> bool {
        let Some(table) = self.tables.pop() else {
            return false;
        };
        let rendered = markdown_table(&table.rows);
        // A table nested in a cell becomes that cell's text.
        if let Some(cell) = self.tables.last_mut().and_then(|table| table.cell.as_mut()) {
            cell.push_str(&rendered);
        } else {
            self.push(rendered, false);
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::archive::ArchiveCaps;

    /// Renders a container's `word/document.xml` (plus whatever else is listed).
    fn render(parts: &[(&str, &[u8])]) -> String {
        let bytes = crate::tests_support::deflated(parts);
        let mut archive = Archive::open(&bytes, ArchiveCaps::default()).unwrap();
        match extract(&mut archive, OutputBudget::new(u64::MAX)).unwrap() {
            Output::Text { text, .. } => text,
            other => panic!("expected text, got {other:?}"),
        }
    }

    fn error(parts: &[(&str, &[u8])]) -> DocumentError {
        let bytes = crate::tests_support::deflated(parts);
        let mut archive = Archive::open(&bytes, ArchiveCaps::default()).unwrap();
        extract(&mut archive, OutputBudget::new(u64::MAX)).unwrap_err()
    }

    fn document(body: &str) -> String {
        format!(
            "<w:document xmlns:w=\"{MAIN}\" xmlns:q=\"{MAIN}\" xmlns:mc=\"{MARKUP}\" xmlns:wps=\"http://schemas.microsoft.com/office/word/2010/wordprocessingShape\"><w:body>{body}</w:body></w:document>"
        )
    }

    fn run(text: &str) -> String {
        format!("<w:r><w:t xml:space=\"preserve\">{text}</w:t></w:r>")
    }

    fn paragraph(props: &str, body: &str) -> String {
        let props = if props.is_empty() {
            String::new()
        } else {
            format!("<w:pPr>{props}</w:pPr>")
        };
        format!("<w:p>{props}{body}</w:p>")
    }

    const STYLES: &str = "<w:styles xmlns:w=\"http://schemas.openxmlformats.org/wordprocessingml/2006/main\">\
        <w:style w:type=\"paragraph\" w:styleId=\"berschrift1\"><w:name w:val=\"heading 1\"/></w:style>\
        <w:style w:type=\"paragraph\" w:styleId=\"Listenabsatz\"><w:name w:val=\"List Paragraph\"/><w:pPr><w:numPr><w:numId w:val=\"9\"/></w:numPr></w:pPr></w:style>\
        </w:styles>";

    // Files pick their own prefixes: only the namespace decides what an element is.
    #[test]
    fn prefixes_do_not_matter_only_namespaces_do() {
        let text = render(&[
            (
                "word/document.xml",
                document(&format!(
                    "{}{}",
                    paragraph(
                        "<w:pStyle w:val=\"berschrift1\"/>",
                        &run("Titel").replace("w:", "q:")
                    ),
                    paragraph(
                        "",
                        &format!("{}{}", run("Hallo "), run("Welt").replace("w:", "q:"))
                    )
                ))
                .as_bytes(),
            ),
            ("word/styles.xml", STYLES.as_bytes()),
        ]);
        assert_eq!(text, "# Titel\n\nHallo Welt\n");
    }

    // A document without styles or numbering parts is still a document.
    #[test]
    fn a_document_without_style_parts_renders_its_paragraphs() {
        let text = render(&[(
            "word/document.xml",
            document(&format!(
                "{}{}{}",
                paragraph("", &run("One")),
                paragraph("<w:outlineLvl w:val=\"2\"/>", &run("Outlined")),
                paragraph("", &run("   ")) // whitespace only: dropped
            ))
            .as_bytes(),
        )]);
        assert_eq!(text, "One\n\n### Outlined\n");
    }

    #[test]
    fn a_missing_document_part_is_malformed() {
        assert!(matches!(
            error(&[("word/styles.xml", STYLES.as_bytes())]),
            DocumentError::Malformed { .. }
        ));
    }

    // Two lists that share a definition through different numbering ids restart apart,
    // and deeper levels restart after a shallower item.
    #[test]
    fn lists_number_per_definition_and_restart_per_level() {
        let numbering = "<w:numbering xmlns:w=\"http://schemas.openxmlformats.org/wordprocessingml/2006/main\">\
            <w:abstractNum w:abstractNumId=\"7\"><w:lvl w:ilvl=\"0\"><w:numFmt w:val=\"decimal\"/></w:lvl>\
            <w:lvl w:ilvl=\"1\"><w:numFmt w:val=\"lowerLetter\"/></w:lvl></w:abstractNum>\
            <w:num w:numId=\"1\"><w:abstractNumId w:val=\"7\"/></w:num>\
            <w:num w:numId=\"2\"><w:abstractNumId w:val=\"7\"/></w:num>\
            <w:num w:numId=\"9\"><w:abstractNumId w:val=\"404\"/></w:num></w:numbering>";
        let item = |num: u8, level: u8, text: &str| {
            paragraph(
                &format!(
                    "<w:numPr><w:ilvl w:val=\"{level}\"/><w:numId w:val=\"{num}\"/></w:numPr>"
                ),
                &run(text),
            )
        };
        let text = render(&[
            (
                "word/document.xml",
                document(&format!(
                    "{}{}{}{}{}{}",
                    item(1, 0, "a"),
                    item(1, 1, "a1"),
                    item(1, 0, "b"),
                    item(1, 1, "b1"),
                    item(2, 0, "c"),
                    paragraph("<w:pStyle w:val=\"Listenabsatz\"/>", &run("styled"))
                ))
                .as_bytes(),
            ),
            ("word/styles.xml", STYLES.as_bytes()),
            ("word/numbering.xml", numbering.as_bytes()),
        ]);
        assert_eq!(text, "1. a\n  a. a1\n2. b\n  a. b1\n1. c\n- styled\n");
    }

    // A table nested in a cell is that cell's text, with its pipes escaped so it cannot
    // break out of the column.
    #[test]
    fn a_table_nested_in_a_cell_stays_inside_the_cell() {
        let inner =
            "<w:tbl><w:tr><w:tc><w:p><w:r><w:t>Inner</w:t></w:r></w:p></w:tc></w:tr></w:tbl>";
        let text = render(&[(
            "word/document.xml",
            document(&format!(
                "<w:tbl><w:tr><w:tc>{}</w:tc></w:tr><w:tr><w:tc>{inner}</w:tc></w:tr></w:tbl>",
                paragraph("", &run("Outer"))
            ))
            .as_bytes(),
        )]);
        assert_eq!(
            text,
            "| Outer |\n| --- |\n| \\| Inner \\|<br>\\| --- \\| |\n"
        );
    }

    // Word writes every text box twice, once per `mc:AlternateContent` branch; only the
    // choice branch is rendered.
    #[test]
    fn a_text_box_is_rendered_once() {
        let box_text = paragraph("", &run("Box"));
        let text = render(&[(
            "word/document.xml",
            document(&format!(
                "<w:p>{}<mc:AlternateContent><mc:Choice Requires=\"wps\">{box_text}</mc:Choice><mc:Fallback>{box_text}</mc:Fallback></mc:AlternateContent>{}</w:p>",
                run("Before "),
                run("after")
            ))
            .as_bytes(),
        )]);
        assert_eq!(text.matches("Box").count(), 1, "{text}");
        assert!(text.contains("Before after"), "{text}");
    }

    // Deleted text and field codes are not reading content; field results are.
    #[test]
    fn tracked_deletions_and_field_codes_are_left_out() {
        let text = render(&[(
            "word/document.xml",
            document(&paragraph(
                "",
                &format!(
                    "{}<w:del><w:r><w:delText>old</w:delText></w:r></w:del><w:r><w:instrText>PAGE</w:instrText></w:r>{}",
                    run("new "),
                    run("7")
                )
            ))
            .as_bytes(),
        )]);
        assert_eq!(text, "new 7\n");
    }
}
