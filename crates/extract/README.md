# opencompany-extract

Text projections for PDF, Word, PowerPoint, Excel, OpenDocument spreadsheets, CSV and
images. The crate provides searchable text, per-sheet CSV, and image metadata to VFS
callers. Callers authorize access through the original file and own cache storage and
OCR routing.

Every server-side extraction runs in a child of [opencompany-sandbox](../sandbox).
Linux provides syscall confinement. macOS is for development with best-effort limits.

## Use from the server

```rust
use opencompany_extract::{DocumentKind, extract_in_sandbox};
use opencompany_sandbox::Limits;

let limits = Limits::default();
let report = extract_in_sandbox(&bytes, DocumentKind::from_path(path).unwrap_or(DocumentKind::Auto), &limits)?;
println!("{}", report.searchable_text());
```

- `DocumentKind::from_path` maps the extension; `DocumentKind::Auto` detects from
  content inside the child. The result reports the resolved kind.
- `DocumentError` is about the document (unsupported, encrypted, malformed, over a
  cap). `ExtractError::Sandbox` means the run itself failed (budget, crash, worker).
  `ExtractError::is_budget` tells the two kinds of "too big" that a larger limit fixes.
- `Limits` bounds memory, CPU, wall clock, input and output of the child. An
  extraction either fits or fails; it never comes back different.

The host binary routes the sandbox's hidden subcommand first thing in `main`:

```rust
if opencompany_extract::is_sandbox_invocation() {
    opencompany_extract::run_sandbox_child();
}
```

A deployment that prefers a separate worker ships `oc-extract-worker` and builds an
`Extractor::new(Worker::Binary(path))` instead.

## Cache by content

Each `Extraction` carries `content_hash` (SHA-256 of the bytes), `extractor_version`
and `cache_key` (both bound together with the kind). Store projections by `cache_key`.
Bump `EXTRACTOR_VERSION` whenever the rendering changes; that is what invalidates
every stored projection.

## What is produced

| Kind | Projection |
|---|---|
| PDF (`pdf-extract`, `lopdf`; pure Rust) | Reading-order text, page count; `needs_ocr: true` for a scan |
| DOCX | Markdown: headings, bullets and numbered lists with nesting, pipe tables, footnotes and endnotes at the end |
| PPTX | Markdown per slide in presentation order: title, bullets, tables, speaker notes; a warning names skipped SmartArt and charts |
| XLSX, XLS, XLSB, ODS (`calamine`) | One CSV per sheet: RFC 4180 quoting, LF records, values not display formats, dates as ISO 8601, trailing empty rows and columns trimmed |
| CSV, TSV | Passed through; decoded from UTF-16 or Windows-1252 with a warning when not UTF-8 |
| PNG, JPEG, GIF, WebP, BMP, TIFF (`image`) | Format, dimensions, colour type from the header; OCR indicated via `Extraction::needs_ocr()` |

Left out on purpose: OCR (the app routes scans to a vision model), thumbnails, EXIF,
legacy `.doc` and `.ppt`, the number formats of spreadsheets.

## Zip bombs

ZIP-based Office parts are read through caps (`ArchiveCaps`): at most 10,000 entries,
128 MiB decompressed in total, and a compression ratio of at most 1000:1. Sizes and ratios are
measured on the bytes that come out of the decompressor, not on what the headers
claim. Spreadsheets are opened by a library that reads the container itself, so they
are first streamed through the caps end to end. Beyond the caps, the sandbox's
address-space and CPU limits are the last line.

## Tests

- `cargo test -p opencompany-extract` runs unit tests on hand-built containers, the
  conformance vectors under `tests/conformance/extract` through the real sandbox,
  and generated documents (JPEG, oversized and hostile files).
- Run them again with `--features serde_json/arbitrary_precision`.
