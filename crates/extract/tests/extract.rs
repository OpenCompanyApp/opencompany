//! Documents generated on the spot: formats without a committed fixture, the default
//! caps, and the ways a hostile or oversized file is refused through the sandbox.

mod support;

use opencompany_extract::{
    DocumentError, DocumentKind, ExtractError, Extractor, Output, extract_in_process,
};
use opencompany_sandbox::{Limits, SandboxError, Worker};

const WORKER: &str = env!("CARGO_BIN_EXE_oc-extract-worker");
const KIB: usize = 1024;
const MIB: usize = 1024 * KIB;
const DOCX_TYPES: &[u8] =
    b"<Types><Override PartName=\"/word/document.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml\"/></Types>";

fn extractor() -> Extractor {
    Extractor::new(Worker::Binary(WORKER.into()))
}

fn text(output: &Output) -> &str {
    match output {
        Output::Text { text, .. } => text,
        other => panic!("expected text, got {other:?}"),
    }
}

fn document_error(error: ExtractError) -> DocumentError {
    match error {
        ExtractError::Document(error) => error,
        other => panic!("expected a document error, got {other}"),
    }
}

// JPEG has no committed fixture because nothing in the repository encodes one; the
// encoder of the `image` crate makes one here, so the JPEG path is still exercised
// end to end through the sandbox.
#[test]
fn encoded_jpeg_and_png_report_header_facts() {
    use image::ImageEncoder as _;
    let mut jpeg = Vec::new();
    image::codecs::jpeg::JpegEncoder::new(&mut jpeg)
        .write_image(&[200; 4 * 3 * 3], 4, 3, image::ExtendedColorType::Rgb8)
        .unwrap();
    let mut png = Vec::new();
    image::codecs::png::PngEncoder::new(&mut png)
        .write_image(
            &[1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16],
            2,
            2,
            image::ExtendedColorType::Rgba8,
        )
        .unwrap();
    for (bytes, format, width, height, color) in
        [(jpeg, "jpeg", 4, 3, "rgb8"), (png, "png", 2, 2, "rgba8")]
    {
        let extraction = extractor()
            .extract(&bytes, DocumentKind::Auto, &Limits::default())
            .unwrap();
        assert_eq!(extraction.kind, DocumentKind::Image);
        assert_eq!(extraction.searchable_text(), "");
        assert!(extraction.needs_ocr());
        assert_eq!(
            extraction.output,
            Output::Image {
                format: format.into(),
                width,
                height,
                color: color.into(),
            }
        );
    }
}

// A header that claims a 100000 x 100000 image must be refused from the header alone,
// without any attempt to allocate for it.
#[test]
fn an_image_header_claiming_an_absurd_size_is_refused() {
    let mut png = std::fs::read(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../../tests/conformance/extract/documents/dot.png"
    ))
    .unwrap();
    // IHDR is the first chunk: 8-byte signature, 4-byte length, "IHDR", then width and height.
    png[16..20].copy_from_slice(&100_000u32.to_be_bytes());
    png[20..24].copy_from_slice(&100_000u32.to_be_bytes());
    assert!(matches!(
        extractor().extract(&png, DocumentKind::Image, &Limits::default()),
        Err(ExtractError::Document(DocumentError::Malformed { .. }))
    ));
    // A file with a WebP signature and nothing behind it is recognised and malformed.
    assert!(matches!(
        extractor().extract(b"RIFF\0\0\0\0WEBP", DocumentKind::Auto, &Limits::default()),
        Err(ExtractError::Document(DocumentError::Malformed { .. }))
    ));
}

// The entry cap of the default archive limits, paid in bytes rather than in memory.
#[test]
fn a_container_with_too_many_entries_is_refused_by_the_entry_cap() {
    let mut writer = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    let options =
        zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    writer.start_file("[Content_Types].xml", options).unwrap();
    std::io::Write::write_all(&mut writer, DOCX_TYPES).unwrap();
    for index in 0..10_000 {
        writer
            .start_file(format!("filler/{index}"), options)
            .unwrap();
    }
    let bytes = writer.finish().unwrap().into_inner();
    let error = extractor()
        .extract(&bytes, DocumentKind::Auto, &Limits::default())
        .unwrap_err();
    assert_eq!(
        document_error(error),
        DocumentError::TooManyEntries {
            count: 10_001,
            limit: 10_000
        }
    );
}

#[test]
fn a_text_file_over_the_output_cap_is_a_budget_error() {
    let csv = "a,b,c\n".repeat(9 * MIB / 6);
    let error = extractor()
        .extract(csv.as_bytes(), DocumentKind::Csv, &Limits::default())
        .unwrap_err();
    assert!(error.is_budget());
    assert_eq!(
        document_error(error),
        DocumentError::OutputTooLarge {
            limit: 8 * 1024 * 1024
        }
    );
    // A larger cap lets the same document through, which is what makes it a budget.
    let limits = Limits {
        max_output_bytes: 16 * 1024 * 1024,
        ..Limits::default()
    };
    let extraction = extractor()
        .extract(csv.as_bytes(), DocumentKind::Csv, &limits)
        .unwrap();
    assert_eq!(text(&extraction.output).len(), csv.len());
}

// The sandbox's memory limit is what stands between a decompressing parser and the
// server's heap; it must surface as a typed budget error.
#[cfg(target_os = "linux")]
#[test]
fn a_document_that_cannot_fit_the_address_space_is_a_memory_limit() {
    let csv = "x".repeat(40 * MIB);
    let limits = Limits {
        max_address_space_bytes: 64 * 1024 * 1024,
        ..Limits::default()
    };
    let error = extractor()
        .extract(csv.as_bytes(), DocumentKind::Csv, &limits)
        .unwrap_err();
    assert!(
        matches!(&error, ExtractError::Sandbox(SandboxError::MemoryLimit)),
        "{error}"
    );
    assert!(error.is_budget());
}

// Auto mode names what it found instead of guessing or failing blankly.
#[test]
fn unknown_and_legacy_formats_are_named() {
    let unknown = vec![0x37, 0xfa, 0x21, 0x00, 0x99, 0x12, 0x00, 0x05];
    let error = document_error(
        extractor()
            .extract(&unknown, DocumentKind::Auto, &Limits::default())
            .unwrap_err(),
    );
    assert_eq!(
        error,
        DocumentError::Unsupported {
            reason: "not a recognised document format".into()
        }
    );

    let plain = support::deflated(&[("readme.txt", b"just a zip")]);
    let error = document_error(
        extractor()
            .extract(&plain, DocumentKind::Auto, &Limits::default())
            .unwrap_err(),
    );
    assert!(
        matches!(error, DocumentError::Unsupported { ref reason } if reason.starts_with("a zip archive"))
    );

    let mut legacy = vec![0xd0, 0xcf, 0x11, 0xe0, 0xa1, 0xb1, 0x1a, 0xe1];
    legacy.extend_from_slice(&[0x5a; 512]);
    let error = document_error(
        extractor()
            .extract(&legacy, DocumentKind::Auto, &Limits::default())
            .unwrap_err(),
    );
    assert!(
        matches!(error, DocumentError::Unsupported { ref reason } if reason.contains("OLE2")),
        "{error}"
    );
}

// The requested kind is a hint; a workbook is read by what it really is.
#[test]
fn a_workbook_is_reported_as_the_format_it_really_is() {
    let xlsx = std::fs::read(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../../tests/conformance/extract/documents/budget.xlsx"
    ))
    .unwrap();
    let extraction = extractor()
        .extract(&xlsx, DocumentKind::Xls, &Limits::default())
        .unwrap();
    assert_eq!(extraction.kind, DocumentKind::Xlsx);
    // A wrong hint that is not merely a neighbouring format is a malformed document.
    let pdf = std::fs::read(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../../tests/conformance/extract/documents/hello.pdf"
    ))
    .unwrap();
    assert!(matches!(
        extractor().extract(&pdf, DocumentKind::Docx, &Limits::default()),
        Err(ExtractError::Document(DocumentError::Malformed { .. }))
    ));
}

#[test]
fn in_process_and_sandbox_results_are_the_same_projection() {
    let docx = std::fs::read(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../../tests/conformance/extract/documents/report.docx"
    ))
    .unwrap();
    let limits = Limits::default();
    let sandboxed = extractor()
        .extract(&docx, DocumentKind::Auto, &limits)
        .unwrap();
    let in_process = extract_in_process(&docx, DocumentKind::Auto, &limits).unwrap();
    assert_eq!(in_process.kind, sandboxed.kind);
    assert_eq!(in_process.output, sandboxed.output);
    assert_eq!(in_process.warnings, sandboxed.warnings);
}
