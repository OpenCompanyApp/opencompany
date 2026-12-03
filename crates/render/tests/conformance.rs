//! The shared render fixtures: inputs in wire form with the output every
//! runtime must produce, replayed from `tests/conformance/render`.
//!
//! The README there documents the files. In short: a chart's SVG is compared
//! byte for byte with a golden file; a spreadsheet and a document are read
//! back from the finished file; a PDF is checked for its pages, its text and
//! its fonts; and refusals are compared with the error they must produce.
//!
//! Setting `RENDER_CONFORMANCE_RECORD=1` writes the golden SVG files instead
//! of comparing them.

mod support;

use std::path::PathBuf;

use opencompany_render::Limits;
use opencompany_render::chart::{ChartError, ChartSpec, render_svg};
use opencompany_render::docx::{self, Document};
use opencompany_render::pdf::{self, PdfInput};
use opencompany_render::xlsx::{self, Workbook};
use serde_json::Value;

const ROOT: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../../tests/conformance/render"
);

fn fixture(name: &str) -> Value {
    let path = PathBuf::from(ROOT).join(name);
    let text = std::fs::read_to_string(&path)
        .unwrap_or_else(|error| panic!("{}: {error}", path.display()));
    serde_json::from_str(&text).unwrap_or_else(|error| panic!("{}: {error}", path.display()))
}

fn cases(fixture: &Value, format: &str) -> Vec<(String, Value)> {
    assert_eq!(fixture["format"], format, "the fixture format");
    fixture["cases"]
        .as_array()
        .expect("cases")
        .iter()
        .map(|case| {
            (
                case["name"].as_str().expect("a case name").to_owned(),
                case.clone(),
            )
        })
        .collect()
}

fn recording() -> bool {
    std::env::var_os("RENDER_CONFORMANCE_RECORD").is_some()
}

fn limits(case: &Value) -> Limits {
    case.get("limits").map_or_else(Limits::default, |limits| {
        serde_json::from_value(limits.clone()).expect("limits")
    })
}

// A chart's exact markup is the contract: the frame, the ticks, the labels and
// the legend all come from the layout, and a change anywhere shows here.
#[test]
fn charts_render_to_their_golden_svg() {
    let fixture = fixture("charts.json");
    for (name, case) in cases(&fixture, "opencompany.render.charts/v1") {
        let spec: ChartSpec = serde_json::from_value(case["spec"].clone())
            .unwrap_or_else(|error| panic!("{name}: {error}"));
        let chart =
            render_svg(&spec, &limits(&case)).unwrap_or_else(|error| panic!("{name}: {error}"));
        let golden = PathBuf::from(ROOT).join(case["svg"].as_str().expect("the golden file"));
        if recording() {
            std::fs::write(&golden, &chart.svg)
                .unwrap_or_else(|error| panic!("{}: {error}", golden.display()));
            continue;
        }
        let expected = std::fs::read_to_string(&golden).unwrap_or_else(|error| {
            panic!(
                "{name}: {}: {error}. Set RENDER_CONFORMANCE_RECORD=1 to write the golden file.",
                golden.display()
            )
        });
        assert_eq!(chart.svg, expected, "{name}");
    }
}

#[test]
fn charts_that_cannot_be_drawn_are_refused() {
    let fixture = fixture("charts-refused.json");
    for (name, case) in cases(&fixture, "opencompany.render.charts/v1") {
        // `"refused": "spec"`: the specification itself is not read.
        if case["refused"] == "spec" {
            assert!(
                serde_json::from_value::<ChartSpec>(case["spec"].clone()).is_err(),
                "{name}: the specification must not be read"
            );
            continue;
        }
        let spec: ChartSpec = serde_json::from_value(case["spec"].clone()).unwrap();
        let error = render_svg(&spec, &limits(&case)).expect_err(&name);
        assert!(
            matches!(error, ChartError::Problem(_) | ChartError::Limit(_)),
            "{name}: {error:?}"
        );
        assert_eq!(
            serde_json::to_value(&error).unwrap(),
            case["refused"],
            "{name}"
        );
    }
}
// A spreadsheet is what a reader sees in it: the sheets by name, and every
// cell with its type.
#[test]
fn workbooks_read_back_with_their_cells() {
    let fixture = fixture("xlsx.json");
    for (name, case) in cases(&fixture, "opencompany.render.xlsx/v1") {
        let workbook: Workbook = serde_json::from_value(case["workbook"].clone()).unwrap();
        let spreadsheet = xlsx::build(&workbook, &limits(&case))
            .unwrap_or_else(|error| panic!("{name}: {error}"));
        assert_eq!(
            support::xlsx_sheets(&spreadsheet.bytes),
            case["sheets"],
            "{name}"
        );
        assert_eq!(
            spreadsheet.rows as u64,
            case["rows"].as_u64().expect("rows"),
            "{name}"
        );
    }
}

#[test]
fn workbooks_are_refused_as_recorded() {
    let fixture = fixture("xlsx-refused.json");
    for (name, case) in cases(&fixture, "opencompany.render.xlsx/v1") {
        if case["refused"] == "workbook" {
            assert!(
                serde_json::from_value::<Workbook>(case["workbook"].clone()).is_err(),
                "{name}"
            );
            continue;
        }
        let workbook: Workbook = serde_json::from_value(case["workbook"].clone()).unwrap();
        let error = xlsx::build(&workbook, &limits(&case)).expect_err(&name);
        assert_eq!(
            serde_json::to_value(&error).unwrap(),
            case["refused"],
            "{name}"
        );
    }
}

// A document is what Word reads from its XML: the blocks in order, with their
// styles, runs, list levels, pictures and page breaks.
#[test]
fn documents_read_back_as_their_blocks() {
    let fixture = fixture("docx.json");
    for (name, case) in cases(&fixture, "opencompany.render.docx/v1") {
        let document: Document = serde_json::from_value(case["document"].clone()).unwrap();
        let file = docx::build(&document, &limits(&case))
            .unwrap_or_else(|error| panic!("{name}: {error}"));
        let actual: Vec<Value> = support::docx_blocks(&file.bytes)
            .iter()
            .map(block)
            .collect();
        assert_eq!(Value::Array(actual), case["blocks"], "{name}");
        if let Some(properties) = case.get("properties") {
            let core: std::collections::BTreeMap<String, String> =
                support::docx_core(&file.bytes).into_iter().collect();
            assert_eq!(
                serde_json::to_value(&core).unwrap(),
                *properties,
                "{name}: document properties"
            );
        }
    }
}

/// A block of a document as the fixture states it.
fn block(block: &support::Block) -> Value {
    match block {
        support::Block::Paragraph {
            style,
            runs,
            list,
            picture,
            page_break,
        } => {
            let mut value = serde_json::json!({
                "runs": runs.iter().map(|run| serde_json::json!({
                    "text": run.text, "bold": run.bold, "italic": run.italic,
                })).collect::<Vec<_>>(),
            });
            // The numbering id is an internal of the writer; a fixture states
            // the level a reader sees.
            if let Some((_, level)) = list {
                value["list"] = (*level).into();
            }
            if let Some(style) = style {
                value["style"] = style.clone().into();
            }
            if let Some((width, height)) = picture {
                value["picture"] = serde_json::json!([width, height]);
            }
            if *page_break {
                value["page_break"] = true.into();
            }
            value
        }
        support::Block::Table(rows) => serde_json::json!({ "table": rows }),
    }
}

// A PDF has the pages, the text and the fonts it was compiled for, and the
// creation date of its request.
#[test]
fn pdfs_have_their_pages_text_fonts_and_date() {
    let fixture = fixture("pdf.json");
    for (name, case) in cases(&fixture, "opencompany.render.pdf/v1") {
        let input: PdfInput = serde_json::from_value(case["input"].clone()).unwrap();
        let document =
            pdf::compile(&input, &limits(&case)).unwrap_or_else(|error| panic!("{name}: {error}"));
        let expect = &case["pages"];
        assert_eq!(
            u64::from(document.pages),
            expect.as_u64().expect("pages"),
            "{name}: page count"
        );
        let pages = support::pdf_text(&document.bytes);
        assert_eq!(pages.len(), document.pages as usize, "{name}");
        for (index, fragments) in case["text"].as_array().expect("text").iter().enumerate() {
            for fragment in fragments.as_array().expect("a page's fragments") {
                let fragment = fragment.as_str().expect("a fragment");
                assert!(
                    support::has(&pages[index], fragment),
                    "{name}, page {}: {fragment:?} not in {:?}",
                    index + 1,
                    pages[index]
                );
            }
        }
        assert_eq!(
            serde_json::to_value(support::pdf_fonts(&document.bytes)).unwrap(),
            case["fonts"],
            "{name}: fonts"
        );
        let date = support::pdf_info(&document.bytes)
            .get("CreationDate")
            .cloned();
        assert_eq!(
            serde_json::to_value(&date).unwrap(),
            case["creation_date"],
            "{name}: creation date"
        );
        let warnings = document
            .warnings
            .iter()
            .map(|warning| serde_json::to_value(warning).unwrap())
            .collect::<Vec<_>>();
        assert_eq!(Value::Array(warnings), case["warnings"], "{name}: warnings");
    }
}

#[test]
fn documents_that_do_not_compile_are_refused_at_the_recorded_position() {
    let fixture = fixture("pdf-refused.json");
    for (name, case) in cases(&fixture, "opencompany.render.pdf/v1") {
        let input: PdfInput = serde_json::from_value(case["input"].clone()).unwrap();
        let error = pdf::compile(&input, &limits(&case)).expect_err(&name);
        assert_eq!(
            serde_json::to_value(&error).unwrap(),
            case["refused"],
            "{name}"
        );
    }
}
