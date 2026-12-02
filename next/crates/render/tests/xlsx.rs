//! Spreadsheets: what a workbook contains when it is read back, and what is
//! refused.
//!
//! Every workbook is read back with `calamine`, and the sheet and style XML
//! is inspected where the reader hides the detail: frozen panes, column
//! widths and the header row's style.

mod support;

use opencompany_render::xlsx::{
    self, Cell, CellProblem, CellReason, Column, ColumnKind, FreezePanes, NumberFormat, Sheet,
    SheetProblem, Workbook, XlsxError,
};
use opencompany_render::{LimitError, Limits};
use serde_json::json;

fn cell_problem(error: &XlsxError) -> &CellProblem {
    match error {
        XlsxError::Cell(problem) => problem,
        other => panic!("expected a cell problem, got {other:?}"),
    }
}

// Every cell type survives the round trip with its type: a date stays a date,
// a number a number, and an empty cell stays empty.
#[test]
fn writes_typed_cells_and_reads_them_back() {
    let workbook = Workbook {
        title: Some("Ledger".into()),
        sheets: vec![Sheet {
            name: "Ledger".into(),
            columns: vec![
                Column::typed("Day", ColumnKind::Date),
                Column::named("Who"),
                Column::named("Sum"),
                Column::named("Ratio"),
                Column::named("Paid"),
            ],
            rows: vec![
                vec![
                    Cell::Date {
                        date: "2026-12-02".parse().unwrap(),
                    },
                    "Ada".into(),
                    Cell::number(12.5).unwrap(),
                    Cell::Formula {
                        formula: "=1/8".into(),
                        cached: Some(0.125),
                    },
                    Cell::Bool(true),
                ],
                vec![
                    Cell::DateTime {
                        datetime: "2026-12-03T08:30:00".parse().unwrap(),
                    },
                    "Bob & <Co>".into(),
                    Cell::number(-3.0).unwrap(),
                    Cell::Blank,
                    Cell::Bool(false),
                ],
                vec![
                    Cell::Blank,
                    Cell::Text("multi\nline".into()),
                    Cell::number(0.0).unwrap(),
                    Cell::Blank,
                    Cell::Blank,
                ],
            ],
            ..Sheet::default()
        }],
        ..Workbook::default()
    };
    let spreadsheet = xlsx::build(&workbook, &Limits::DEFAULT).unwrap();
    assert_eq!(spreadsheet.sheets, ["Ledger"]);
    assert_eq!(spreadsheet.rows, 4);
    assert_eq!(
        support::xlsx_sheets(&spreadsheet.bytes),
        json!([{ "name": "Ledger", "rows": [
            ["Day", "Who", "Sum", "Ratio", "Paid"],
            ["2026-12-02", "Ada", 12.5, 0.125, true],
            ["2026-12-03T08:30:00", "Bob & <Co>", -3.0, null, false],
            [null, "multi\nline", 0.0, null, null],
        ] }])
    );
    // The stored formula is there for a spreadsheet application to evaluate.
    let sheet = support::part_text(
        &support::zip_parts(&spreadsheet.bytes),
        "xl/worksheets/sheet1.xml",
    );
    assert!(sheet.contains("<f>1/8</f><v>0.125</v>"), "{sheet}");
}

// A column's kind turns plain values into that type, so a query result can be
// handed over without converting each value first.
#[test]
fn column_kinds_turn_plain_values_into_types() {
    let workbook: Workbook = serde_json::from_value(json!({
        "sheets": [{
            "name": "Rows",
            "columns": [
                { "name": "Booked", "kind": "date" },
                { "name": "Updated", "kind": "datetime" },
                { "name": "Qty", "kind": "integer" },
                { "name": "Price", "kind": "number", "format": "thousands" },
                { "name": "Share", "format": { "decimal": 2 } },
                { "name": "Account", "kind": "text" },
                { "name": "Paid", "kind": "bool" }
            ],
            "rows": [
                ["2026-12-02", "2026-12-02 08:30:00", 3, 12500.5, 0.5, "ACME", true],
                ["2026-12-03", "2026-12-03", -1, 300, 0, "Globex", null],
                [null, null, null, null, null, null, null]
            ]
        }]
    }))
    .unwrap();
    let spreadsheet = xlsx::build(&workbook, &Limits::DEFAULT).unwrap();
    assert_eq!(
        support::xlsx_sheets(&spreadsheet.bytes),
        json!([{ "name": "Rows", "rows": [
            ["Booked", "Updated", "Qty", "Price", "Share", "Account", "Paid"],
            ["2026-12-02", "2026-12-02T08:30:00", 3.0, 12500.5, 0.5, "ACME", true],
            ["2026-12-03", "2026-12-03", -1.0, 300.0, 0.0, "Globex", null],
        ] }])
    );

    // The reader omits a midnight time and trailing blank rows. Check the
    // date/time and numeric formats stored in the underlying workbook.
    let parts = support::zip_parts(&spreadsheet.bytes);
    let sheet = support::part_text(&parts, "xl/worksheets/sheet1.xml");
    assert!(
        sheet.contains("<c r=\"D2\" s="),
        "the price cell carries a format: {sheet}"
    );
    let styles = support::part_text(&parts, "xl/styles.xml");
    for format in ["yyyy-mm-dd", "yyyy-mm-dd hh:mm", "0", "#,##0", "0.00"] {
        assert!(
            styles.contains(&format!("formatCode=\"{format}\"")),
            "{format}: {styles}"
        );
    }
}

// The sheet names, the styled header, the fitted widths and the frozen header
// row are all in the file, where a reader would not show them.
#[test]
fn sheets_carry_names_styled_headers_widths_and_frozen_panes() {
    let workbook = Workbook {
        sheets: vec![
            Sheet {
                name: "Revenue".into(),
                columns: vec![
                    Column {
                        width: Some(24.5),
                        ..Column::named("A rather long header")
                    },
                    Column::named("Q"),
                    Column::named("EUR"),
                ],
                rows: vec![vec![
                    "a short value".into(),
                    "x".into(),
                    Cell::number(1.0).unwrap(),
                ]],
                ..Sheet::default()
            },
            Sheet {
                name: "Notes".into(),
                columns: vec![Column::named("Note")],
                rows: vec![vec!["wide enough to be measured".into()]],
                header: false,
                freeze: Some(FreezePanes {
                    rows: 0,
                    columns: 1,
                }),
            },
        ],
        ..Workbook::default()
    };
    let spreadsheet = xlsx::build(&workbook, &Limits::DEFAULT).unwrap();
    let parts = support::zip_parts(&spreadsheet.bytes);

    let workbook_xml = support::part_text(&parts, "xl/workbook.xml");
    assert!(
        workbook_xml.contains("<sheet name=\"Revenue\""),
        "{workbook_xml}"
    );
    assert!(
        workbook_xml.contains("<sheet name=\"Notes\""),
        "{workbook_xml}"
    );

    let first = support::part_text(&parts, "xl/worksheets/sheet1.xml");
    assert!(
        first.contains(
            "<pane ySplit=\"1\" topLeftCell=\"A2\" activePane=\"bottomLeft\" state=\"frozen\"/>"
        ),
        "{first}"
    );
    assert!(
        first.contains("<col min=\"1\" max=\"1\" width=\"25.28515625\" customWidth=\"1\"/>"),
        "{first}"
    );
    // The writer stores the explicit width with Excel padding. The other
    // two columns take the minimum fitted width.
    assert!(
        first.contains("<col min=\"2\" max=\"3\" width=\"8.7109375\" customWidth=\"1\"/>"),
        "{first}"
    );
    // The header cells share one style; the data cells have none.
    assert!(first.contains("<c r=\"A1\" s=\"1\" t=\"s\">"), "{first}");
    assert!(first.contains("<c r=\"C1\" s=\"1\" t=\"s\">"), "{first}");
    assert!(first.contains("<c r=\"A2\" t=\"s\">"), "{first}");

    let second = support::part_text(&parts, "xl/worksheets/sheet2.xml");
    assert!(second.contains("<pane xSplit=\"1\""), "{second}");
    assert!(
        !second.contains("s=\"1\" t=\"s\">"),
        "no header row: {second}"
    );

    // Style 1 is bold on a grey band with a thin rule underneath.
    let styles = support::part_text(&parts, "xl/styles.xml");
    let document = roxmltree::Document::parse(&styles).unwrap();
    let namespace = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
    let first_format = document
        .descendants()
        .find(|node| node.has_tag_name((namespace, "cellXfs")))
        .and_then(|cell_formats| {
            cell_formats
                .children()
                .filter(|node| node.is_element())
                .nth(1)
        })
        .expect("a cell format");
    assert_eq!(first_format.attribute("applyFont"), Some("1"));
    assert_eq!(first_format.attribute("applyFill"), Some("1"));
    let first_font_is_bold = document
        .descendants()
        .find(|node| node.has_tag_name((namespace, "fonts")))
        .and_then(|fonts| fonts.children().filter(|node| node.is_element()).nth(1))
        .is_some_and(|font| {
            font.children()
                .any(|child| child.has_tag_name((namespace, "b")))
        });
    assert!(first_font_is_bold, "the header font is bold: {styles}");
    assert!(styles.contains("<fgColor rgb=\"FFF3F4F6\"/>"), "{styles}");
    assert!(
        styles.contains("<bottom style=\"thin\"><color rgb=\"FFD1D5DB\"/>"),
        "{styles}"
    );
}

// A sheet without columns keeps the shape of its rows: no header row, no
// frozen row, and short rows padded to the widest one.
#[test]
fn a_sheet_without_columns_keeps_its_shape() {
    let spreadsheet = xlsx::build(
        &Workbook {
            sheets: vec![Sheet {
                name: "Loose".into(),
                rows: vec![
                    vec![Cell::number(1.0).unwrap()],
                    vec!["a".into(), "b".into()],
                ],
                ..Sheet::default()
            }],
            ..Workbook::default()
        },
        &Limits::DEFAULT,
    )
    .unwrap();
    assert_eq!(
        support::xlsx_sheets(&spreadsheet.bytes),
        json!([{ "name": "Loose", "rows": [[1.0, null], ["a", "b"]] }])
    );
    assert_eq!(spreadsheet.rows, 2);
    let sheet = support::part_text(
        &support::zip_parts(&spreadsheet.bytes),
        "xl/worksheets/sheet1.xml",
    );
    assert!(!sheet.contains("<pane"), "{sheet}");
}

// A value a spreadsheet cannot hold exactly, or that is not of its column's
// kind, is refused with the sheet, the row and the column it is in.
#[test]
fn cells_that_cannot_be_held_are_refused_with_their_position() {
    let cases: Vec<(&str, Column, Cell, CellReason)> = vec![
        (
            "too large an integer",
            Column::typed("Id", ColumnKind::Integer),
            serde_json::from_str::<Cell>("9007199254740993").unwrap(),
            CellReason::Imprecise {
                value: "9007199254740993".into(),
            },
        ),
        (
            "a fraction in an integer column",
            Column::typed("Qty", ColumnKind::Integer),
            Cell::number(1.5).unwrap(),
            CellReason::WrongValue {
                expected: "a whole number",
                found: "the number 1.5".into(),
            },
        ),
        (
            "a number in a text column",
            Column::typed("Account", ColumnKind::Text),
            Cell::number(7.0).unwrap(),
            CellReason::WrongValue {
                expected: "text",
                found: "the number 7.0".into(),
            },
        ),
        (
            "an impossible date",
            Column::typed("Day", ColumnKind::Date),
            "2026-02-30".into(),
            CellReason::InvalidDate {
                error: "2026-02-30"
                    .parse::<opencompany_render::Date>()
                    .unwrap_err(),
            },
        ),
        (
            "a date before spreadsheets begin",
            Column::named("Day"),
            Cell::Date {
                date: "1800-01-01".parse().unwrap(),
            },
            CellReason::OutOfRange {
                value: "1800-01-01".into(),
            },
        ),
        (
            "text in a boolean column",
            Column::typed("Paid", ColumnKind::Bool),
            "yes".into(),
            CellReason::WrongValue {
                expected: "a boolean",
                found: "the text \"yes\"".into(),
            },
        ),
        (
            "a blank formula",
            Column::named("Sum"),
            Cell::Formula {
                formula: "  ".into(),
                cached: None,
            },
            CellReason::BlankFormula,
        ),
    ];
    for (name, column, cell, reason) in cases {
        let column_name = column.name.clone();
        let error = xlsx::build(
            &Workbook {
                sheets: vec![Sheet {
                    name: "Ledger".into(),
                    columns: vec![column],
                    rows: vec![vec![cell]],
                    ..Sheet::default()
                }],
                ..Workbook::default()
            },
            &Limits::DEFAULT,
        )
        .unwrap_err();
        assert_eq!(
            cell_problem(&error),
            &CellProblem {
                sheet: "Ledger".into(),
                row: 2,
                column: column_name,
                problem: reason.clone()
            },
            "{name}"
        );
        assert_eq!(
            error.to_string(),
            format!(
                "sheet Ledger, row 2, column {}: {reason}",
                reason_column(&reason)
            ),
            "{name}"
        );
    }

    let error = xlsx::build(
        &Workbook {
            sheets: vec![Sheet {
                name: "Wide".into(),
                columns: vec![Column::named("A"), Column::named("B")],
                rows: vec![vec!["x".into()], vec!["x".into(), "y".into(), "z".into()]],
                ..Sheet::default()
            }],
            ..Workbook::default()
        },
        &Limits::DEFAULT,
    )
    .unwrap_err();
    assert_eq!(
        cell_problem(&error),
        &CellProblem {
            sheet: "Wide".into(),
            row: 3,
            column: "C".into(),
            problem: CellReason::RowTooWide {
                expected: 2,
                found: 3
            },
        }
    );

    // A column's own format is a problem of the column, so it has no row.
    let error = xlsx::build(
        &Workbook {
            sheets: vec![Sheet {
                name: "S".into(),
                columns: vec![Column {
                    format: Some(NumberFormat::Decimal(10)),
                    ..Column::named("X")
                }],
                ..Sheet::default()
            }],
            ..Workbook::default()
        },
        &Limits::DEFAULT,
    )
    .unwrap_err();
    assert_eq!(
        cell_problem(&error),
        &CellProblem {
            sheet: "S".into(),
            row: 0,
            column: "X".into(),
            problem: CellReason::TooManyDecimals { decimals: 10 },
        }
    );
}

/// The name of the column of each refused value above.
fn reason_column(reason: &CellReason) -> String {
    match reason {
        CellReason::Imprecise { .. } => "Id",
        CellReason::WrongValue { expected, .. } => match *expected {
            "a whole number" => "Qty",
            "text" => "Account",
            "a boolean" => "Paid",
            other => panic!("no column for {other}"),
        },
        CellReason::InvalidDate { .. } | CellReason::OutOfRange { .. } => "Day",
        CellReason::BlankFormula => "Sum",
        other => panic!("no column for {other}"),
    }
    .to_owned()
}

// Sheet names follow the spreadsheet rules, and a workbook has at least one
// sheet.
#[test]
fn sheets_are_refused_for_their_names() {
    let workbook = |names: &[&str]| Workbook {
        sheets: names
            .iter()
            .map(|name| Sheet {
                name: (*name).into(),
                ..Sheet::default()
            })
            .collect(),
        ..Workbook::default()
    };
    for names in [
        vec![""],
        vec!["Revenue", "REVENUE"],
        vec!["a/b"],
        vec!["History[1]"],
        vec!["'quoted'"],
        vec!["Way too long a name for a sheet tab"],
    ] {
        match xlsx::build(&workbook(&names), &Limits::DEFAULT) {
            Err(XlsxError::Sheet(SheetProblem::Rejected { index, .. })) => {
                assert_eq!(index, names.len(), "{names:?}");
            }
            other => panic!("{names:?}: {other:?}"),
        }
    }
    assert_eq!(
        xlsx::build(&workbook(&[]), &Limits::DEFAULT).unwrap_err(),
        XlsxError::Sheet(SheetProblem::NoSheets)
    );
    // The two sheets are fine apart; the clash is what is refused.
    assert!(xlsx::build(&workbook(&["Q1", "Q2"]), &Limits::DEFAULT).is_ok());
}

// Limits bound the rows, the columns and the file.
#[test]
fn limits_bound_rows_columns_and_the_file() {
    let workbook = Workbook {
        sheets: vec![Sheet {
            name: "S".into(),
            columns: vec![Column::named("A"), Column::named("B")],
            rows: vec![vec!["x".into(), "y".into()]; 3],
            ..Sheet::default()
        }],
        ..Workbook::default()
    };
    // The header row counts.
    assert_eq!(
        xlsx::build(
            &workbook,
            &Limits {
                max_rows: 3,
                ..Limits::DEFAULT
            }
        )
        .unwrap_err(),
        XlsxError::Limit(LimitError::Rows {
            limit: 3,
            actual: 4
        })
    );
    assert_eq!(
        xlsx::build(
            &workbook,
            &Limits {
                max_columns: 1,
                ..Limits::DEFAULT
            }
        )
        .unwrap_err(),
        XlsxError::Limit(LimitError::Columns {
            limit: 1,
            actual: 2
        })
    );
    let full = xlsx::build(&workbook, &Limits::DEFAULT).unwrap();
    let error = xlsx::build(
        &workbook,
        &Limits {
            max_output_bytes: 200,
            ..Limits::DEFAULT
        },
    )
    .unwrap_err();
    assert_eq!(
        error,
        XlsxError::Limit(LimitError::OutputBytes {
            limit: 200,
            actual: None
        })
    );
    assert_eq!(
        xlsx::build(
            &workbook,
            &Limits {
                max_output_bytes: full.bytes.len(),
                ..Limits::DEFAULT
            }
        )
        .unwrap(),
        full
    );
}

// The same workbook gives the same bytes. The only timestamp is the one the
// request names, or the placeholder when it names none.
#[test]
fn output_is_reproducible_and_carries_the_request_date() {
    let workbook = |created: Option<&str>| Workbook {
        created: created.map(|created| created.parse().unwrap()),
        sheets: vec![Sheet {
            name: "S".into(),
            columns: vec![Column::named("A")],
            rows: vec![vec!["x".into()]],
            ..Sheet::default()
        }],
        ..Workbook::default()
    };
    let first = xlsx::build(&workbook(None), &Limits::DEFAULT).unwrap();
    assert_eq!(
        first.bytes,
        xlsx::build(&workbook(None), &Limits::DEFAULT)
            .unwrap()
            .bytes
    );
    let dated = xlsx::build(&workbook(Some("2026-12-02T10:20:30")), &Limits::DEFAULT).unwrap();
    assert_ne!(first.bytes, dated.bytes);

    let core = |bytes: &[u8]| support::part_text(&support::zip_parts(bytes), "docProps/core.xml");
    assert!(core(&first.bytes).contains(
        "<dcterms:created xsi:type=\"dcterms:W3CDTF\">1980-01-01T00:00:00Z</dcterms:created>"
    ));
    assert!(core(&dated.bytes).contains(
        "<dcterms:modified xsi:type=\"dcterms:W3CDTF\">2026-12-02T10:20:30Z</dcterms:modified>"
    ));

    // The zip entries carry a fixed date too, so nothing else varies.
    let mut archive = zip::ZipArchive::new(std::io::Cursor::new(dated.bytes.as_slice())).unwrap();
    for index in 0..archive.len() {
        let entry = archive.by_index(index).unwrap();
        assert!(entry.last_modified().is_some(), "entries have a timestamp");
    }
}
