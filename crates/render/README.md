# OpenCompany render

`opencompany-render` lets a computerless agent deliver a finished file: a PDF typeset
from Typst, a spreadsheet, a chart as SVG or PNG, or a Word document (Linear GIN-2803).
It can also rasterise SVG. Fonts are compiled in, document inputs stay in memory,
and output metadata uses caller-supplied dates.

## Use

The application runs it inside the sandboxed render child. The boundary is one
serialisable value each way, so the child can be sent a job and send back a result:

```rust
use opencompany_render::{Limits, RenderInput, RenderJob, render};

let job = RenderJob {
    limits: Limits::default(),
    input: RenderInput::Pdf(opencompany_render::pdf::PdfInput {
        source: "#let data = json(\"data.json\")\n= Invoice #data.number\nTotal: #data.total EUR".into(),
        data: Some(serde_json::json!({ "number": "2026-0042", "total": 117.5 })),
        ..Default::default()
    }),
};
let output = render(&job)?;
// output.media_type, output.extension, output.bytes (base64 on the wire),
// output.pages, output.warnings
```

`RenderError::failure()` returns the format, message and any located diagnostics.
Format-specific errors also serialise typed details such as `{"cell": {...}}`,
`{"limit": {...}}` or `{"compile": {...}}`. Call `pdf::compile`, `xlsx::build`,
`chart::render`, `docx::build` or `svg::to_png` to use a renderer directly.

## What each renderer does

| Format | In | Out | Notes |
|---|---|---|---|
| `pdf` | Typst source, JSON data, extra files, `sys.inputs`, `today`, creation date | PDF, page count, warnings | No packages, no host files, no network. Same request, same bytes. |
| `xlsx` | Sheets with typed cells, or columns with a kind that turns plain values into types | `.xlsx` | Styled header, fitted widths, frozen header row. Formulas are stored, not evaluated. |
| `chart` | A declarative spec: bar, line, area, pie, scatter | SVG, and PNG on request | Own spec, see below. Deterministic SVG text. |
| `docx` | Blocks: headings, paragraphs with bold/italic/code runs, lists, tables, pictures | `.docx` | Images are stored as PNG whatever they arrive as. |
| `svg` | SVG markup | PNG | Images only as data URLs; a file path or URL resolves to nothing. |

### PDF

The document is `/main.typ`. Its JSON data is `/data.json` (`json("data.json")`), extra
files are given as `{"path":"chapter.typ","content":{"text":"..."}}` or
`{"path":"logo.png","content":{"base64":"..."}}` and loaded from a virtual path (`#include "chapter.typ"`, `image("logo.png")`,
CSV, TOML, YAML, XML, CBOR), and `inputs` are the strings behind `sys.inputs`. A document
that asks for anything else gets an ordinary file error with a hint saying why.

Errors carry the file, the line and the column, counted from one in characters, also for
included files and data files that do not parse. Warnings (an unknown font family, for
one) come back located and do not fail the render.

`datetime.today()` is the request's `today`; without it the call is an error, with a hint
to pass the day. The creation date in the PDF is the request's `creation_date`, unless the
document sets its own with `set document(date: ..)`; with neither the PDF carries no date.

**Process lifetime.** Typst interns every path a document mentions for the life of the
process, in a space of 65 535 names, and panics when it runs out. `pdf::compile` turns
that panic into `PdfError::Internal`, but afterwards Typst is unusable in that process.
This is one reason to render in a child that exits after each job.

### XLSX

A column's `kind` (`text`, `integer`, `number`, `bool`, `date`, `datetime`) says what plain
values in it mean, so a SQL result or a table export is passed as it is. A cell may also
carry its type: `{"date": "2026-12-02"}`, `{"datetime": "..."}` or
`{"formula": "SUM(B2:B5)", "cached": 1234.5}`. A value a spreadsheet cannot keep (an
integer beyond 2^53, an impossible date, text in a boolean column) is refused with the
sheet, row and column.

Without `created` the file carries the placeholder `1980-01-01T00:00:00Z`; the zip
entries carry a fixed date too, so the same workbook is the same bytes.

### Charts

OpenCompany uses a small server-side chart spec with mark types, series, axis
titles, stacking, legends and data labels. Client-side Artifact charts use Vega-Lite.
A point is `[x, y]`. Bars, pies and charts with string `x` values get a categorical
axis. Other charts put numeric `x` values on a linear axis. The default palette
is Tableau 10. A series or the whole chart may choose its own colours.

The layout uses measured label widths. Long categories rotate and thin out, legends
can sit at the right or below, and a missing category breaks a line. The conformance
fixtures record the exact SVG for representative charts.

### DOCX

Inline text is a string or an array of runs with `bold`, `italic` and `code`. Lists nest
by `level` up to 2 and number from 1 again for each list. A picture is shown at its own
size, narrowed to the page width, or at the `width` asked for; it is stored as PNG.
Headings use the built-in heading styles, so they show in a reader's navigation pane.
The title, author, subject and dates come from the request (`docx-rs` cannot set them, so
the properties part is written directly).

## Limits

`Limits` is a parameter of every call; nothing is configured in the crate.

| Limit | Default | Bounds |
|---|---|---|
| `max_pages` | 200 | pages of a PDF |
| `max_rows` | 100 000 | rows and header rows of a workbook, points of a chart, rows and items of a document |
| `max_columns` | 256 | columns of a sheet or DOCX table |
| `max_source_bytes` | 4 MiB | Typst source and files, SVG markup |
| `max_output_bytes` | 25 MiB | the finished file |
| `max_image_width`, `max_image_height` | 4096 | embedded and rendered images, chart size |

A limit that is exceeded is a `LimitError`, never a truncated file: spreadsheet and
document writers stream through a writer that stops at the output limit. Supplied raster files are checked against pixel limits from their headers. Images
produced by Typst are also checked in the laid-out pages before PDF export.

## Fonts

Open Sans (text, charts, SVG), DejaVu Sans Mono (code in Typst) and New Computer Modern
Math (equations in Typst), 2.7 MB in total. See [fonts/README.md](fonts/README.md) for
why those, where they come from and their licences.

## Tests

```
cargo test -p opencompany-render --locked                        # unit and integration tests
cargo test -p opencompany-render --locked --features serde_json/arbitrary_precision
cargo test -p opencompany-render --locked --test conformance     # the shared fixtures
RENDER_CONFORMANCE_RECORD=1 cargo test -p opencompany-render --locked --test conformance
RENDER_PREVIEW_DIR=/tmp/charts cargo test -p opencompany-render --locked --test chart -- --ignored preview
```

Integration tests read every file back the way a consumer sees it: `calamine` for
spreadsheets, the zip and XML for documents and sheet styles, `lopdf` for PDF pages,
text, fonts and dates, and decoded pixels for PNGs. The fixtures under
`tests/conformance/render` are language-neutral (see their README). The preview test
writes a PNG of one chart of each kind for a person to look at.

## Notes for the sandbox

- Typst lays out on a thread pool (`rayon`); the child needs to allow threads.
- Rendering is synchronous and CPU-bound; a PDF is laid out in full before its page count
  is known, so `max_pages` is checked after layout. The sandbox enforces time and memory limits
  during layout, image decoding and PDF export.
- A document image is decoded in memory: up to 8 bytes per pixel for a 16-bit PNG. A PNG
  of the chart's size is `width × height × 4` bytes.
- On the output-limit path the spreadsheet writer's zip library prints a drop warning to
  stderr. It is harmless.
