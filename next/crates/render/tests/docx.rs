//! Word documents: what a document contains when its XML is read back, and
//! what is refused.

mod support;

use opencompany_render::docx::{
    self, Block, Document, DocumentProblem, DocxError, Inline, ListItem, Run, StyledRun,
};
use opencompany_render::{Bytes, LimitError, Limits};
use support::Block as Read;
use support::Run as ReadRun;

fn styled(text: &str, bold: bool, italic: bool) -> Run {
    Run::Styled(StyledRun {
        text: text.into(),
        bold,
        italic,
        code: false,
    })
}

fn read(text: &str, bold: bool, italic: bool) -> ReadRun {
    ReadRun {
        text: text.into(),
        bold,
        italic,
    }
}

fn paragraph(runs: Vec<ReadRun>) -> Read {
    Read::Paragraph {
        style: None,
        runs,
        list: None,
        picture: None,
        page_break: false,
    }
}

fn problem(error: DocxError) -> DocumentProblem {
    match error {
        DocxError::Invalid(problem) => problem,
        other => panic!("expected a problem with the document, got {other:?}"),
    }
}

// Headings use the built-in heading styles, and a paragraph keeps its runs
// with their bold and italic.
#[test]
fn writes_headings_paragraphs_and_runs() {
    let document: Document = serde_json::from_value(serde_json::json!({
        "blocks": [
            { "type": "heading", "level": 1, "text": "Quarterly report" },
            { "type": "paragraph", "text": "Plain paragraph." },
            { "type": "paragraph", "text": [
                "Revenue was ", { "text": "up 12%", "bold": true },
                " and ", { "text": "rising", "italic": true, "bold": true },
                " (", { "text": "code()", "code": true }, ")."
            ]},
            { "type": "heading", "level": 3, "text": "A & B <details>" }
        ]
    }))
    .unwrap();
    let file = docx::build(&document, &Limits::DEFAULT).unwrap();
    assert_eq!(
        support::docx_blocks(&file.bytes),
        vec![
            Read::Paragraph {
                style: Some("Heading1".into()),
                runs: vec![read("Quarterly report", false, false)],
                list: None,
                picture: None,
                page_break: false,
            },
            paragraph(vec![read("Plain paragraph.", false, false)]),
            paragraph(vec![
                read("Revenue was ", false, false),
                read("up 12%", true, false),
                read(" and ", false, false),
                read("rising", true, true),
                read(" (", false, false),
                read("code()", false, false),
                read(").", false, false),
            ]),
            Read::Paragraph {
                style: Some("Heading3".into()),
                runs: vec![read("A & B <details>", false, false)],
                list: None,
                picture: None,
                page_break: false,
            },
        ]
    );

    // The heading styles exist, named the way Word and LibreOffice know them.
    let styles = support::part_text(&support::zip_parts(&file.bytes), "word/styles.xml");
    for (level, outline) in [(1, 0), (3, 2)] {
        let style = format!(
            "<w:style w:type=\"paragraph\" w:styleId=\"Heading{level}\"><w:name w:val=\"heading {level}\" />"
        );
        assert!(styles.contains(&style), "{style}");
        assert!(
            styles.contains(&format!("<w:outlineLvl w:val=\"{outline}\" />")),
            "outline {outline}: {styles}"
        );
    }
    assert!(
        styles.contains("<w:sz w:val=\"32\" />"),
        "the largest heading is 16pt: {styles}"
    );
}

// Each list numbers from 1 again, nested items get their own level, a table
// has its header and rows, and a page break starts a new page.
#[test]
fn writes_lists_tables_and_page_breaks() {
    let document: Document = serde_json::from_value(serde_json::json!({
        "blocks": [
            { "type": "list", "ordered": true, "items": ["First", { "level": 1, "text": "Nested" }, "Second"] },
            { "type": "list", "items": ["Bullet one", { "level": 2, "text": "Deep" }] },
            { "type": "list", "ordered": true, "items": ["Restarts at one"] },
            { "type": "table", "header": ["Account", "EUR"], "rows": [["ACME", "12,500"], ["Globex", "300"]] },
            { "type": "paragraph", "text": "After the table" },
            { "type": "page_break" },
            { "type": "paragraph", "text": "Next page" }
        ]
    }))
    .unwrap();
    let file = docx::build(&document, &Limits::DEFAULT).unwrap();
    let item = |numbering: &str, level: usize, text: &str| Read::Paragraph {
        style: None,
        runs: vec![read(text, false, false)],
        list: Some((numbering.to_owned(), level)),
        picture: None,
        page_break: false,
    };
    assert_eq!(
        support::docx_blocks(&file.bytes),
        vec![
            item("3", 0, "First"),
            item("3", 1, "Nested"),
            item("3", 0, "Second"),
            item("4", 0, "Bullet one"),
            item("4", 2, "Deep"),
            item("5", 0, "Restarts at one"),
            Read::Table(vec![
                vec!["Account".to_owned(), "EUR".to_owned()],
                vec!["ACME".to_owned(), "12,500".to_owned()],
                vec!["Globex".to_owned(), "300".to_owned()],
            ]),
            paragraph(vec![read("After the table", false, false)]),
            Read::Paragraph {
                style: None,
                runs: vec![read("\n", false, false)],
                list: None,
                picture: None,
                page_break: true
            },
            paragraph(vec![read("Next page", false, false)]),
        ]
    );
    let parts = support::zip_parts(&file.bytes);
    let numbering = support::part_text(&parts, "word/numbering.xml");
    assert!(
        numbering.contains("<w:numFmt w:val=\"decimal\" />"),
        "{numbering}"
    );
    assert!(
        numbering.contains("<w:numFmt w:val=\"bullet\" />"),
        "{numbering}"
    );
    assert!(
        numbering.contains("<w:lvlText w:val=\"%1.\" />"),
        "{numbering}"
    );
    assert!(
        numbering.contains("<w:lvlText w:val=\"•\" />"),
        "{numbering}"
    );
    // The header cells are bold on the shaded band; the grid is light grey.
    let body = support::part_text(&parts, "word/document.xml");
    assert!(
        body.contains("<w:shd w:val=\"clear\" w:color=\"auto\" w:fill=\"F3F4F6\" />"),
        "{body}"
    );
    assert!(
        body.contains("<w:bottom w:val=\"single\" w:sz=\"4\" w:space=\"0\" w:color=\"BFBFBF\" />"),
        "{body}"
    );
}

// A picture is stored as PNG whatever it arrived as, keeps its proportions
// when narrowed, and gets an identifier that follows the document.
#[test]
fn embeds_images_as_png() {
    let png = support::image(image::ImageFormat::Png, 8, 6);
    let jpeg = support::image(image::ImageFormat::Jpeg, 40, 10);
    let document = Document {
        blocks: vec![
            Block::Image {
                data: Bytes::new(png.clone()),
                width: None,
                caption: Some("Small logo".into()),
            },
            Block::Image {
                data: Bytes::new(jpeg),
                width: Some(20),
                caption: None,
            },
            Block::Image {
                data: Bytes::new(png.clone()),
                width: Some(4000),
                caption: None,
            },
        ],
        ..Document::default()
    };
    let file = docx::build(&document, &Limits::DEFAULT).unwrap();
    let picture = |size: (u32, u32), runs: Vec<ReadRun>| Read::Paragraph {
        style: None,
        runs,
        list: None,
        picture: Some(size),
        page_break: false,
    };
    assert_eq!(
        support::docx_blocks(&file.bytes),
        vec![
            // The picture sits in a run of its own; the caption follows on a new line.
            picture(
                (8, 6),
                vec![read("", false, false), read("\nSmall logo", false, true)]
            ),
            picture((20, 5), vec![read("", false, false)]),
            // An asked-for width is honoured only up to the page width.
            picture((576, 432), vec![read("", false, false)]),
        ]
    );
    let parts = support::zip_parts(&file.bytes);
    assert_eq!(
        parts
            .keys()
            .filter(|name| name.starts_with("word/media/") && !name.ends_with('/'))
            .collect::<Vec<_>>(),
        ["word/media/rIdPicture1.png", "word/media/rIdPicture2.png"]
    );
    // A PNG is stored as it came; the JPEG became a PNG of the same size.
    assert_eq!(parts["word/media/rIdPicture1.png"], png);
    assert!(parts["word/media/rIdPicture2.png"].starts_with(b"\x89PNG"));
    let converted = image::load_from_memory(&parts["word/media/rIdPicture2.png"]).unwrap();
    assert_eq!((converted.width(), converted.height()), (40, 10));
    let rels = support::part_text(&parts, "word/_rels/document.xml.rels");
    let rels = roxmltree::Document::parse(&rels).unwrap();
    for index in 1..=2 {
        let id = format!("rIdPicture{index}");
        let target = format!("media/{id}.png");
        assert!(rels.descendants().any(|node| {
            node.tag_name().name() == "Relationship"
                && node.attribute("Id") == Some(id.as_str())
                && node.attribute("Target") == Some(target.as_str())
        }));
    }
}

// The title, author, subject and dates come from the request, and a document
// with no content is still a document Word opens.
#[test]
fn sets_the_document_properties() {
    let document = Document {
        title: Some("Weekly <report>".into()),
        creator: Some("Ada".into()),
        subject: Some("Week 49".into()),
        created: Some("2026-12-02T10:20:30".parse().unwrap()),
        blocks: vec![Block::Table {
            header: vec!["A".into()],
            rows: vec![vec!["1".into()]],
        }],
    };
    let file = docx::build(&document, &Limits::DEFAULT).unwrap();
    assert_eq!(
        support::docx_core(&file.bytes),
        [
            ("title".to_owned(), "Weekly <report>".to_owned()),
            ("subject".to_owned(), "Week 49".to_owned()),
            ("creator".to_owned(), "Ada".to_owned()),
            ("lastModifiedBy".to_owned(), "Ada".to_owned()),
            ("created".to_owned(), "2026-12-02T10:20:30Z".to_owned()),
            ("modified".to_owned(), "2026-12-02T10:20:30Z".to_owned()),
            ("revision".to_owned(), "1".to_owned()),
        ]
        .into_iter()
        .collect()
    );
    // Word wants a paragraph after a table at the end of the body.
    let blocks = support::docx_blocks(&file.bytes);
    assert_eq!(blocks.len(), 2);
    assert_eq!(blocks[1], paragraph(vec![]));

    let empty = docx::build(&Document::default(), &Limits::DEFAULT).unwrap();
    assert_eq!(support::docx_blocks(&empty.bytes), vec![paragraph(vec![])]);
    let core = support::docx_core(&empty.bytes);
    assert_eq!(
        core.get("created").map(String::as_str),
        Some("1980-01-01T00:00:00Z")
    );
    assert_eq!(core.get("creator").map(String::as_str), Some("OpenCompany"));
    assert_eq!(core.get("title").map(String::as_str), Some(""));
}

// A block that cannot be written is refused by its position, before anything
// is written.
#[test]
fn refuses_what_it_cannot_write() {
    let with = |blocks: Vec<Block>| Document {
        blocks,
        ..Document::default()
    };
    let cases: Vec<(&str, Document, DocumentProblem)> = vec![
        (
            "heading level",
            with(vec![Block::Heading {
                level: 7,
                text: "x".into(),
            }]),
            DocumentProblem::HeadingLevel { block: 1, level: 7 },
        ),
        (
            "list level",
            with(vec![Block::List {
                ordered: false,
                items: vec![ListItem::Leveled {
                    level: 3,
                    text: Inline::Plain("x".into()),
                }],
            }]),
            DocumentProblem::ListLevel {
                block: 1,
                item: 1,
                level: 3,
            },
        ),
        (
            "row too wide",
            with(vec![
                Block::Paragraph {
                    text: Inline::Plain("first".into()),
                },
                Block::Table {
                    header: vec!["A".into()],
                    rows: vec![vec!["1".into(), "2".into()]],
                },
            ]),
            DocumentProblem::RowTooWide {
                block: 2,
                row: 1,
                expected: 1,
                found: 2,
            },
        ),
        (
            "not an image",
            with(vec![Block::Image {
                data: Bytes::new(b"not an image".to_vec()),
                width: None,
                caption: None,
            }]),
            DocumentProblem::UnreadableImage { block: 1 },
        ),
        (
            "damaged image",
            with(vec![Block::Image {
                data: Bytes::new(support::image(image::ImageFormat::Png, 4, 4)[..24].to_vec()),
                width: None,
                caption: None,
            }]),
            DocumentProblem::UnreadableImage { block: 1 },
        ),
    ];
    for (name, document, expected) in cases {
        let error = docx::build(&document, &Limits::DEFAULT).unwrap_err();
        assert_eq!(problem(error), expected, "{name}");
    }

    // An image beyond the pixel limits is refused before it is decoded.
    let big = support::image(image::ImageFormat::Png, 50, 10);
    let document = with(vec![Block::Image {
        data: Bytes::new(big),
        width: Some(10),
        caption: None,
    }]);
    assert_eq!(
        docx::build(
            &document,
            &Limits {
                max_image_width: 40,
                ..Limits::DEFAULT
            }
        )
        .unwrap_err(),
        DocxError::Limit(LimitError::ImageWidth {
            limit: 40,
            actual: 50
        })
    );

    // Rows are counted across lists and tables.
    let document = with(vec![Block::Table {
        header: vec![],
        rows: vec![vec!["a".into()]; 3],
    }]);
    assert_eq!(
        docx::build(
            &document,
            &Limits {
                max_rows: 2,
                ..Limits::DEFAULT
            }
        )
        .unwrap_err(),
        DocxError::Limit(LimitError::Rows {
            limit: 2,
            actual: 3
        })
    );
    let text = "x".repeat(5_000);
    let document = with(vec![Block::Paragraph {
        text: Inline::Plain(text),
    }]);
    assert_eq!(
        docx::build(
            &document,
            &Limits {
                max_output_bytes: 2_000,
                ..Limits::DEFAULT
            }
        )
        .unwrap_err(),
        DocxError::Limit(LimitError::OutputBytes {
            limit: 2_000,
            actual: None
        })
    );
}

// The same document gives the same bytes.
#[test]
fn output_is_reproducible() {
    let document = Document {
        title: Some("Twice".into()),
        blocks: vec![
            Block::Image {
                data: Bytes::new(support::image(image::ImageFormat::Png, 8, 6)),
                width: None,
                caption: None,
            },
            Block::List {
                ordered: true,
                items: vec![ListItem::Item(Inline::Plain("one".into()))],
            },
            Block::Paragraph {
                text: Inline::Runs(vec![styled("run", true, false)]),
            },
        ],
        ..Document::default()
    };
    let first = docx::build(&document, &Limits::DEFAULT).unwrap();
    let second = docx::build(&document, &Limits::DEFAULT).unwrap();
    assert_eq!(first.bytes, second.bytes);
}
