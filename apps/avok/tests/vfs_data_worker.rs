//! Exercise the real Avok executable in the sandbox without a database.
//! This catches child registration, runtime and confinement regressions.

#![cfg(target_os = "linux")]

use opencompany_extract::{DocumentKind, Extractor};
use opencompany_render::RenderOutput;
use opencompany_sandbox::{ChildContext, Limits, PayloadError, Sandbox, SandboxError, Worker};
use serde_json::{Value, json};

const PDF: &[u8] = include_bytes!("../../../../tests/conformance/extract/documents/hello.pdf");

fn avok() -> Worker {
    Worker::Binary(env!("CARGO_BIN_EXE_avok").into())
}

/// The supervisor checks registered names, but never executes the function
/// it was given. The test binary deliberately has no parser fallback.
fn parent_only(_: &Value, _: &[u8], _: &ChildContext) -> Result<Value, PayloadError> {
    panic!("worker payload ran in the supervisor");
}

fn sandbox() -> Sandbox {
    Sandbox::new(avok())
        .with_payload("vfs_sql", parent_only)
        .with_payload("vfs_render", parent_only)
}

fn query_args(sql: &str) -> Value {
    json!({
        "statement": sql, "relations": [], "format": "json", "display_bytes": 2048,
        "input_bytes": 1024, "memory_bytes": 8 * 1024 * 1024,
        "timeout_ms": 4000, "rows": 2
    })
}

#[test]
fn avok_child_projects_documents_under_full_isolation() {
    let limits = Limits::default();
    let report = sandbox().probe(&limits).unwrap();
    assert!(report.gaps().is_empty(), "{report:?}");
    let extractor = Extractor::new(avok());
    let report = extractor.extract(PDF, DocumentKind::Pdf, &limits).unwrap();
    assert!(report.searchable_text().contains("Hello from OpenCompany"));
    assert!(!report.needs_ocr());

    for (kind, bytes) in [
        (
            DocumentKind::Docx,
            include_bytes!("../../../../tests/conformance/extract/documents/report.docx")
                .as_slice(),
        ),
        (
            DocumentKind::Pptx,
            include_bytes!("../../../../tests/conformance/extract/documents/deck.pptx").as_slice(),
        ),
        (
            DocumentKind::Xlsx,
            include_bytes!("../../../../tests/conformance/extract/documents/budget.xlsx")
                .as_slice(),
        ),
    ] {
        let report = extractor.extract(bytes, kind, &limits).unwrap();
        assert_eq!(report.kind, kind);
        assert!(!report.searchable_text().is_empty());
    }
    let image = include_bytes!("../../../../tests/conformance/extract/documents/dot.png");
    let report = extractor
        .extract(image, DocumentKind::Image, &limits)
        .unwrap();
    assert!(matches!(
        report.output,
        opencompany_extract::Output::Image { .. }
    ));
    assert!(report.needs_ocr());

    let short = Limits {
        max_input_bytes: 32,
        ..limits
    };
    assert!(
        extractor
            .extract(PDF, DocumentKind::Pdf, &short)
            .unwrap_err()
            .is_budget()
    );
    let scan = include_bytes!("../../../../tests/conformance/extract/documents/scan.pdf");
    assert!(
        extractor
            .extract(scan, DocumentKind::Pdf, &limits)
            .unwrap()
            .needs_ocr()
    );
}

#[test]
fn sandboxed_sql_uses_authorized_bytes_and_preserves_record_boundaries() {
    let limits = Limits::default();
    let sandbox = sandbox();
    let csv = b"label,n\na,1\nb,2\nc,3\n";
    let mut args =
        query_args("SELECT label, SUM(n) AS total FROM allowed GROUP BY label ORDER BY label");
    args["relations"] = json!([{"name":"allowed", "kind":"csv", "length": csv.len()}]);
    let result: Value = sandbox.run("vfs_sql", &args, csv, &limits).unwrap();
    assert_eq!(result["truncated"], true);
    assert_eq!(
        serde_json::from_str::<Value>(result["text"].as_str().unwrap()).unwrap()["rows"],
        json!([["a", 1], ["b", 2]])
    );

    let mut capped = args.clone();
    capped["into_bytes"] = json!(2048);
    assert!(
        matches!(sandbox.run::<Value>("vfs_sql", &capped, csv, &limits), Err(SandboxError::Payload(error)) if error.code == "sql_limit")
    );
    for (field, value) in [
        ("input_bytes", 1),
        ("memory_bytes", 1),
        ("display_bytes", 2),
        ("timeout_ms", 0),
    ] {
        let mut capped = args.clone();
        capped[field] = json!(value);
        assert!(
            matches!(sandbox.run::<Value>("vfs_sql", &capped, csv, &limits), Err(SandboxError::Payload(error)) if error.code == "sql_limit"),
            "{field}"
        );
    }
    let mut capped = args;
    capped["display_bytes"] = json!(49);
    let result: Value = sandbox.run("vfs_sql", &capped, csv, &limits).unwrap();
    assert_eq!(result["truncated"], true);
    assert!(serde_json::from_str::<Value>(result["text"].as_str().unwrap()).is_ok());
}

#[test]
fn avok_sandbox_renders_each_output_format() {
    let sandbox = sandbox();
    let limits = Limits::default();
    let chart =
        r#"{"chart":{"type":"bar","series":[{"name":"Sales","data":[["Jan",1],["Feb",2]]}]}}"#;
    let chart_png = r#"{"chart":{"type":"bar","series":[{"name":"Sales","data":[["Jan",1],["Feb",2]]}]},"png":{"width":128,"height":128}}"#;
    let workbook = r#"{"sheets":[{"name":"Report","columns":[{"name":"Count","kind":"integer"}],"rows":[[5]]}]}"#;
    for (format, source, extension, marker) in [
        ("pdf", "= Worker test", "pdf", b"%PDF-".as_slice()),
        ("xlsx", workbook, "xlsx", b"PK"),
        (
            "docx",
            r#"{"blocks":[{"type":"paragraph","text":"Worker test"}]}"#,
            "docx",
            b"PK",
        ),
        ("chart", chart, "svg", b"<svg"),
        ("chart", chart_png, "png", b"\x89PNG"),
    ] {
        let output: RenderOutput = sandbox
            .run(
                "vfs_render",
                &json!({"format":format,"limits":{}}),
                source.as_bytes(),
                &limits,
            )
            .unwrap_or_else(|error| panic!("{extension}: {error:?}"));
        assert_eq!(output.extension, extension);
        assert!(output.bytes.as_slice().starts_with(marker), "{extension}");
    }

    // Renderer limits and supervisor limits are independently enforced.
    for (field, value, format, source) in [
        ("max_pages", 0, "pdf", "= Worker test"),
        ("max_source_bytes", 1, "pdf", "= Worker test"),
        ("max_output_bytes", 32, "pdf", "= Worker test"),
        ("max_rows", 0, "xlsx", workbook),
        ("max_columns", 0, "xlsx", workbook),
        ("max_image_width", 32, "chart", chart_png),
        ("max_image_height", 32, "chart", chart_png),
    ] {
        let args = json!({"format":format,"limits":{(field):value}});
        assert!(
            matches!(sandbox.run::<Value>("vfs_render", &args, source.as_bytes(), &limits), Err(SandboxError::Payload(error)) if error.code == "render_failed"),
            "{field}"
        );
    }
}
