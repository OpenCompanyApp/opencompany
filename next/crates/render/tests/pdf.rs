//! Typst to PDF: what a compiled document contains, and what is refused.
//!
//! The fixtures shared with other runtimes live in `tests/conformance/render`
//! and run in `conformance.rs`; these tests pin the behaviour that only this
//! renderer has: isolation from the host, reproducibility and located errors.

mod support;

use std::collections::BTreeMap;

use opencompany_render::date;
use opencompany_render::diag::Severity;
use opencompany_render::pdf::{self, FileContent, InputFile, PdfError, PdfInput};
use opencompany_render::{LimitError, Limits, RenderInput, RenderJob, render};

fn compile(source: &str) -> Result<pdf::Pdf, PdfError> {
    pdf::compile(
        &PdfInput {
            source: source.to_owned(),
            ..PdfInput::default()
        },
        &Limits::DEFAULT,
    )
}

fn refused(input: PdfInput) -> opencompany_render::RenderError {
    render(&RenderJob {
        limits: Limits::DEFAULT,
        input: RenderInput::Pdf(input),
    })
    .expect_err("the document must be refused")
}

fn page_text(document: &pdf::Pdf) -> Vec<String> {
    support::pdf_text(&document.bytes)
}

// A document is compiled from memory into a PDF a reader can open: the text
// comes back off the page, and every font it uses is embedded.
#[test]
fn compiles_a_document_from_memory() {
    let document = compile(
        "#set page(paper: \"a5\", margin: 1cm)\n= Quarterly report\nRevenue rose by 12%.\n#pagebreak()\n== Details\nSee appendix.\n",
    )
    .unwrap();
    assert_eq!(document.pages, 2);
    assert!(document.bytes.starts_with(b"%PDF-"), "a PDF header");
    assert!(document.warnings.is_empty(), "{:?}", document.warnings);
    let pages = page_text(&document);
    assert_eq!(pages.len(), 2);
    for text in ["Quarterly report", "Revenue rose by 12%."] {
        assert!(support::has(&pages[0], text), "{text:?}: {:?}", pages[0]);
    }
    assert!(
        support::has(&pages[1], "Details") && support::has(&pages[1], "See appendix."),
        "{:?}",
        pages[1]
    );
    assert_eq!(support::pdf_fonts(&document.bytes), ["OpenSans-Regular"]);
    let info = support::pdf_info(&document.bytes);
    assert!(
        !info.contains_key("CreationDate"),
        "no date without a request: {info:?}"
    );
    assert_eq!(
        info.get("Creator").map(String::as_str),
        Some("Typst 0.15.1")
    );
}

// The JSON data, the string inputs and the extra files are the only things a
// document has besides its own source.
#[test]
fn data_inputs_and_files_reach_the_template() {
    let logo = support::image(image::ImageFormat::Png, 8, 6);
    let document = pdf::compile(
        &PdfInput {
            source: r#"
#let data = json("data.json")
#let rows = csv("rows.csv", row-type: dictionary)
#include "chapters/one.typ"

Region: #sys.inputs.at("region")

Total: #data.lines.map(l => l.qty * l.price).sum()

Rows: #rows.len(), first: #rows.at(0).name

#image("logo.png")
"#
            .to_owned(),
            data: Some(
                serde_json::json!({"lines": [{"qty": 3, "price": 12.5}, {"qty": 2, "price": 40}]}),
            ),
            files: vec![
                InputFile {
                    path: "/rows.csv".into(),
                    content: FileContent::Text("name,qty\nAda,1\nBob,2\n".into()),
                },
                InputFile {
                    path: "/chapters/one.typ".into(),
                    content: FileContent::Text("Chapter one.".into()),
                },
                InputFile {
                    path: "/logo.png".into(),
                    content: FileContent::Base64(support::base64(&logo)),
                },
            ],
            inputs: BTreeMap::from([("region".to_owned(), "EMEA".to_owned())]),
            ..PdfInput::default()
        },
        &Limits::DEFAULT,
    )
    .unwrap();
    assert!(document.warnings.is_empty(), "{:?}", document.warnings);
    let text = page_text(&document).join(" ");
    for expected in [
        "Chapter one.",
        "Region: EMEA",
        "Total: 117.5",
        "Rows: 2, first: Ada",
    ] {
        assert!(support::has(&text, expected), "{expected:?}: {text}");
    }
    // The logo was decoded and embedded as an image, not dropped.
    assert!(
        document.bytes.windows(6).any(|window| window == b"/Image"),
        "an embedded image XObject"
    );
}

// An error names the file, the line and the column, counted the way an editor
// counts them: from one, in characters rather than bytes.
#[test]
fn errors_carry_the_file_the_line_and_the_column() {
    let error = refused(PdfInput {
        source: "#let x = 1\n#set text(size: 10pt)\n#unknown_function(x)\n".into(),
        ..PdfInput::default()
    });
    let diagnostics = error.diagnostics();
    assert_eq!(diagnostics.len(), 1);
    assert_eq!(diagnostics[0].severity, Severity::Error);
    assert_eq!(diagnostics[0].message, "unknown variable: unknown_function");
    let location = diagnostics[0].location.as_ref().unwrap();
    assert_eq!(
        (location.file.as_str(), location.line, location.column),
        ("/main.typ", 3, 2)
    );
    assert!(
        error
            .to_string()
            .contains("unknown variable: unknown_function (at /main.typ:3:2)"),
        "{}",
        error
    );
    assert_eq!(error.failure().kind, "pdf");

    // The column counts characters, not bytes: after an accented word the
    // error is still where an editor puts the cursor.
    let error = refused(PdfInput {
        source: "#\"é\"\n#\"ümlaut\"  #nope\n".into(),
        ..PdfInput::default()
    });
    let location = error.diagnostics()[0].location.as_ref().unwrap();
    assert_eq!(
        (location.file.as_str(), location.line, location.column),
        ("/main.typ", 2, 13)
    );

    // An error in an included file points into that file.
    let error = refused(PdfInput {
        source: "#include \"chapter.typ\"".into(),
        files: vec![InputFile {
            path: "/chapter.typ".into(),
            content: FileContent::Text("First line\n#nope\n".into()),
        }],
        ..PdfInput::default()
    });
    let location = error.diagnostics()[0].location.as_ref().unwrap();
    assert_eq!(
        (location.file.as_str(), location.line, location.column),
        ("/chapter.typ", 2, 2)
    );

    // A data file that does not parse is reported at its own line.
    let error = refused(PdfInput {
        source: "#toml(\"bad.toml\")".into(),
        files: vec![InputFile {
            path: "/bad.toml".into(),
            content: FileContent::Text("[table]\nname = \"Ada\"\nname = \"Bob\"\n".into()),
        }],
        ..PdfInput::default()
    });
    let diagnostic = &error.diagnostics()[0];
    assert_eq!(
        diagnostic.location.as_ref().map(|l| l.file.as_str()),
        Some("/bad.toml"),
        "{diagnostic}"
    );
    assert_eq!(
        diagnostic.location.as_ref().map(|l| l.line),
        Some(3),
        "{diagnostic}"
    );
}

// Typst warns about a font it does not have instead of failing. The warning
// comes back located, so the caller can pass it on.
#[test]
fn warnings_come_back_located_and_do_not_fail_the_render() {
    let document = compile("#set text(font: \"Libertinus Serif\")\nHello\n").unwrap();
    assert_eq!(document.pages, 1);
    assert_eq!(document.warnings.len(), 1);
    let warning = &document.warnings[0];
    assert_eq!(warning.severity, Severity::Warning);
    assert_eq!(warning.message, "unknown font family: libertinus serif");
    assert_eq!(
        warning.location.as_ref().map(|l| (l.line, l.column)),
        Some((1, 17))
    );
    // The bundled font is used instead.
    assert_eq!(support::pdf_fonts(&document.bytes), ["OpenSans-Regular"]);
}

// The document sees its request and nothing else: no package download, no
// host file, no network. Every attempt ends in an ordinary file error.
#[test]
fn the_document_cannot_reach_beyond_its_request() {
    for (name, source) in [
        (
            "package",
            "#import \"@preview/tablex:0.0.8\": tablex\n#tablex(table(columns: 2)[a][b])",
        ),
        ("host image", "#image(\"/etc/passwd\")"),
        ("host include", "#include \"/etc/passwd\""),
        ("host read", "#read(\"/etc/hostname\", encoding: none)"),
        ("parent escape", "#include \"../../../../etc/passwd\""),
        ("backslash", "#read(\"/etc\\\\passwd\")"),
        ("network", "#image(\"https://example.com/x.png\")"),
        ("file url", "#read(\"file:///etc/passwd\")"),
    ] {
        let error = refused(PdfInput {
            source: source.to_owned(),
            ..PdfInput::default()
        });
        let diagnostics = error.diagnostics();
        assert!(!diagnostics.is_empty(), "{name}: {error}");
        assert!(
            diagnostics
                .iter()
                .all(|diagnostic| diagnostic.severity == Severity::Error),
            "{name}: {error}"
        );
    }
    let error = refused(PdfInput {
        source: "#import \"@preview/tablex:0.0.8\": tablex".into(),
        ..PdfInput::default()
    });
    let diagnostic = &error.diagnostics()[0];
    assert!(
        diagnostic
            .message
            .contains("packages are not available because this renderer has no network access"),
        "{diagnostic}"
    );
    let error = refused(PdfInput {
        source: "#image(\"/etc/passwd\")".into(),
        ..PdfInput::default()
    });
    let diagnostic = &error.diagnostics()[0];
    assert_eq!(
        diagnostic.message,
        "file not found (searched at /etc/passwd)"
    );
    assert!(
        diagnostic
            .hints
            .iter()
            .any(|hint| hint.contains("reads nothing from disk")),
        "{diagnostic}"
    );
}

// The same request gives the same bytes. The creation date is the request's,
// unless the document sets its own, and without either the PDF has none.
#[test]
fn output_is_reproducible() {
    let source = "#set page(paper: \"a6\")\nDated document.\n";
    let request = |creation_date: Option<date::DateTime>| PdfInput {
        source: source.to_owned(),
        creation_date,
        ..PdfInput::default()
    };
    let first = pdf::compile(&request(None), &Limits::DEFAULT).unwrap();
    let second = pdf::compile(&request(None), &Limits::DEFAULT).unwrap();
    assert_eq!(first, second);

    let dated = pdf::compile(
        &request(Some(date::DateTime::parse("2026-12-02T10:20:30").unwrap())),
        &Limits::DEFAULT,
    )
    .unwrap();
    assert_ne!(dated.bytes, first.bytes);
    let info = support::pdf_info(&dated.bytes);
    assert_eq!(
        info.get("CreationDate").map(String::as_str),
        Some("D:20261202102030Z")
    );
    assert_eq!(
        info.get("ModDate").map(String::as_str),
        Some("D:20261202102030Z")
    );
    assert!(!support::pdf_info(&first.bytes).contains_key("ModDate"));

    // A document that names its day keeps it, whatever the request says.
    let own = pdf::compile(
        &PdfInput {
            source: "#set document(date: datetime(year: 2024, month: 3, day: 5))\nOwn date.\n"
                .into(),
            creation_date: Some(date::DateTime::parse("2026-12-02T10:20:30").unwrap()),
            ..PdfInput::default()
        },
        &Limits::DEFAULT,
    )
    .unwrap();
    assert_eq!(
        support::pdf_info(&own.bytes)
            .get("CreationDate")
            .map(String::as_str),
        Some("D:20240305000000Z")
    );
}

// `datetime.today()` has no clock behind it. The day is the request's, and an
// offset moves it by whole days only, because the request carries a day.
#[test]
fn today_is_the_requests_day() {
    let error = refused(PdfInput {
        source: "#datetime.today().display()\n".into(),
        ..PdfInput::default()
    });
    let diagnostic = &error.diagnostics()[0];
    assert_eq!(diagnostic.message, "unable to get the current date");
    assert!(
        diagnostic
            .hints
            .iter()
            .any(|hint| hint.contains("pass `today`")),
        "{diagnostic}"
    );

    for (offset, expected) in [
        ("", "2026-12-31"),
        ("offset: duration(hours: 30)", "2027-01-01"),
        ("offset: -duration(hours: 24)", "2026-12-30"),
        ("offset: duration(hours: 5)", "2026-12-31"),
    ] {
        let source = format!("#datetime.today({offset}).display()\n");
        let document = pdf::compile(
            &PdfInput {
                source,
                today: "2026-12-31".parse().ok(),
                ..PdfInput::default()
            },
            &Limits::DEFAULT,
        )
        .unwrap();
        assert_eq!(page_text(&document), vec![expected.to_owned()], "{offset}");
    }
}

// Equations and code use the fonts Typst asks for by name.
#[test]
fn equations_and_code_have_their_own_fonts() {
    let document = compile("$ sum_(i=1)^n i = (n(n+1))/2 $\n\n`let x = 1;`\n").unwrap();
    assert!(document.warnings.is_empty(), "{:?}", document.warnings);
    assert_eq!(
        support::pdf_fonts(&document.bytes),
        [
            "DejaVuSansMono",
            "NewCMMath-Regular",
            "NewCMMath-Regular-Identity-H"
        ]
    );
    assert!(
        support::has(&page_text(&document)[0], "letx=1;"),
        "the code span: {:?}",
        page_text(&document)
    );
}

// A request is checked before anything is typeset.
#[test]
fn the_request_is_validated() {
    let file = |path: &str, content: &str| InputFile {
        path: path.to_owned(),
        content: FileContent::Text(content.to_owned()),
    };
    for (name, files, reason) in [
        (
            "reserved main",
            vec![file("/main.typ", "")],
            "reserved for the main source",
        ),
        (
            "reserved data",
            vec![file("/data.json", "{}")],
            "reserved for the data file",
        ),
        ("root", vec![file("/", "")], "not a valid virtual path"),
        (
            "escape",
            vec![file("/../secret", "")],
            "not a valid virtual path",
        ),
        (
            "backslash",
            vec![file("/etc\\passwd", "")],
            "not a valid virtual path",
        ),
        (
            "duplicate",
            vec![file("/a/b.typ", ""), file("/a/./b.typ", "")],
            "the same path is given twice",
        ),
    ] {
        let error = pdf::compile(
            &PdfInput {
                files,
                ..PdfInput::default()
            },
            &Limits::DEFAULT,
        )
        .unwrap_err();
        assert!(error.to_string().contains(reason), "{name}: {error}");
    }
    let bad = InputFile {
        path: "/x.png".into(),
        content: FileContent::Base64("not base64!".into()),
    };
    let error = pdf::compile(
        &PdfInput {
            files: vec![bad],
            ..PdfInput::default()
        },
        &Limits::DEFAULT,
    )
    .unwrap_err();
    assert!(error.to_string().contains("not valid base64"), "{error}");

    // A date built by hand cannot be an impossible day.
    let error = pdf::compile(
        &PdfInput {
            today: Some(date::Date {
                year: 2023,
                month: 2,
                day: 29,
            }),
            ..PdfInput::default()
        },
        &Limits::DEFAULT,
    )
    .unwrap_err();
    assert!(error.to_string().contains("2023-02-29"), "{error}");
}

// Limits bound the source, the pages and the file.
#[test]
fn limits_bound_the_source_the_pages_and_the_file() {
    let source =
        "#set page(paper: \"a6\")\n#for i in range(8) [\n  Paragraph #i\n  #pagebreak()\n]\n"
            .to_owned();
    let plain = PdfInput {
        source: source.clone(),
        ..PdfInput::default()
    };
    let pages = pdf::compile(&plain, &Limits::DEFAULT).unwrap().pages;
    assert!(pages >= 8, "{pages}");

    let error = pdf::compile(
        &plain,
        &Limits {
            max_pages: 2,
            ..Limits::DEFAULT
        },
    )
    .unwrap_err();
    assert_eq!(
        error,
        PdfError::Limit(LimitError::Pages {
            limit: 2,
            actual: pages
        })
    );

    let error = pdf::compile(
        &plain,
        &Limits {
            max_source_bytes: source.len() - 1,
            ..Limits::DEFAULT
        },
    )
    .unwrap_err();
    assert_eq!(
        error,
        PdfError::Limit(LimitError::InputBytes {
            limit: source.len() - 1,
            actual: source.len()
        })
    );

    let short = PdfInput {
        source: "Short.\n".to_owned(),
        ..PdfInput::default()
    };
    let document = pdf::compile(&short, &Limits::DEFAULT).unwrap();
    let error = pdf::compile(
        &short,
        &Limits {
            max_output_bytes: document.bytes.len() - 1,
            ..Limits::DEFAULT
        },
    )
    .unwrap_err();
    assert_eq!(
        error,
        PdfError::Limit(LimitError::OutputBytes {
            limit: document.bytes.len() - 1,
            actual: Some(document.bytes.len())
        })
    );
    assert_eq!(
        pdf::compile(
            &short,
            &Limits {
                max_output_bytes: document.bytes.len(),
                ..Limits::DEFAULT
            }
        )
        .unwrap(),
        document
    );
}

// Through the sandbox boundary a PDF is a file with its page count, and the
// warnings travel with it.
#[test]
fn a_job_renders_a_pdf_with_its_pages_and_warnings() {
    let output = render(&RenderJob {
        limits: Limits::DEFAULT,
        input: RenderInput::Pdf(PdfInput {
            source: "#set text(font: \"Libertinus Serif\")\nHello\n".into(),
            creation_date: Some(date::DateTime::parse("2026-12-02T10:20:30").unwrap()),
            ..PdfInput::default()
        }),
    })
    .unwrap();
    assert_eq!(output.media_type, opencompany_render::PDF_MEDIA_TYPE);
    assert_eq!(output.extension, "pdf");
    assert_eq!(output.pages, Some(1));
    assert!(output.bytes.as_slice().starts_with(b"%PDF-"));
    assert_eq!(output.warnings.len(), 1);
    assert_eq!(output.svg, None);
}

// Both a virtual raster file and a pixel array produced inside the document
// must respect the same dimension limit.
#[test]
fn images_respect_the_requested_pixel_limits() {
    let image = support::image(image::ImageFormat::Png, 8, 6);
    let supplied = PdfInput {
        source: "#image(\"logo.png\")".into(),
        files: vec![InputFile {
            path: "/logo.png".into(),
            content: FileContent::Base64(support::base64(&image)),
        }],
        ..PdfInput::default()
    };
    let generated = PdfInput {
        source: "#image(bytes((0,) * 8 * 6), format: (encoding: \"luma8\", width: 8, height: 6))"
            .into(),
        ..PdfInput::default()
    };
    for input in [supplied, generated] {
        let limits = Limits {
            max_image_width: 7,
            ..Limits::DEFAULT
        };
        let error = pdf::compile(&input, &limits).unwrap_err();
        assert_eq!(
            error,
            PdfError::Limit(LimitError::ImageWidth {
                limit: 7,
                actual: 8
            })
        );
    }
}

// Typst's JSON loader must preserve numeric types even when the application
// enables serde_json/arbitrary_precision. Both names share the same loader.
#[test]
fn json_loader_preserves_numbers_and_encode() {
    let source = r#"
#let value = std.json(bytes("[2.5, 1, 0.125]")).sum()
#json.encode(value, pretty: false)
"#;
    let document = compile(source).unwrap();
    assert!(support::has(&page_text(&document)[0], "3.625"));
}

// A JSON null remains data even when the request came over the wire.
#[test]
fn explicit_null_is_a_json_file() {
    let input: PdfInput = serde_json::from_str(
        r##"{"source":"#if json(\"data.json\") == none [No value]","data":null}"##,
    )
    .unwrap();
    let document = pdf::compile(&input, &Limits::DEFAULT).unwrap();
    assert!(support::has(&page_text(&document)[0], "No value"));
}
