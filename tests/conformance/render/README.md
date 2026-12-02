# Render conformance fixtures

Language-neutral cases for the Rust `render` crate (`next/crates/render`), replayed
unchanged by `next/crates/render/tests/conformance.rs`. Each file is a JSON object with
`format`, `description` and `cases`; cases are independent and their names are for humans.

There is no PHP recording behind these files. PHP has no Typst, spreadsheet, chart or
Word renderer to record from: its package renderers were deleted with the package
system, and `render_svg` only passes agent-written SVG to `rsvg-convert`. The cases were
written with the Rust implementation and state the behaviour every runtime must keep:
what each format reads back from the file a consumer opens.

## Files

| File | Format id | What it checks |
|---|---|---|
| `charts.json` | `opencompany.render.charts/v1` | A chart spec renders byte for byte to the SVG in `charts/<name>.svg`. |
| `charts-refused.json` | `opencompany.render.charts/v1` | A spec that cannot be drawn is refused with the named problem. |
| `xlsx.json` | `opencompany.render.xlsx/v1` | A workbook reads back from the `.xlsx` file with its sheets and typed cells. |
| `xlsx-refused.json` | `opencompany.render.xlsx/v1` | A workbook is refused with the error it must produce. |
| `docx.json` | `opencompany.render.docx/v1` | A document reads back from `word/document.xml` as the blocks it was written from. |
| `pdf.json` | `opencompany.render.pdf/v1` | A Typst document has the expected pages, text, fonts and creation date. |
| `pdf-refused.json` | `opencompany.render.pdf/v1` | A document is refused with the error at the expected file, line and column. |

Every `spec`, `workbook`, `document` and `input` is the wire form of the request: it
deserialises into the crate's input types without conversion, so another runtime or the
application's own tests can replay the same cases.

### Charts

`svg` is the path of the golden SVG. Text is compared exactly, so the layout (margins,
ticks, label rotation, legend placement) is part of the contract.

### XLSX

`sheets` lists each sheet by name with its rows as plain values: numbers, strings,
booleans, `null` for an empty cell and ISO 8601 text for dates and times. A formula reads
back as its stored result, or zero when the caller gave none.

### DOCX

`blocks` lists the body as it reads back from the XML:

- a paragraph: `style` (a heading style id) when it has one, `runs` as
  `{ text, bold, italic }`, `list` as the zero-based nesting level for a list item,
  `picture` as `[width, height]` in pixels when it holds an image, and `page_break: true`.
- a table: `{ "table": [[...cell text...], ...] }`.

### PDF

`pages` is the page count and `text` lists, per page, the fragments the page
must contain. `fonts` names the fonts embedded in the file and
`creation_date` is the PDF information dictionary's date or `null` when the file
carries none.

### Refusals

`refused` is the error as the format reports it (`Serialize` on the format-specific error
type): for example `{"cell": {"sheet": "Ledger", "row": 2, "column": "Qty", "problem":
{"reason": "wrong_value", ...}}}`.

## Recording

The golden SVG files are written by the test itself:

```
RENDER_CONFORMANCE_RECORD=1 cargo test -p opencompany-render --test conformance
```

Record only together with the change that made the markup move, review the diff of the
`charts/` files, and run the test again without the variable: the normal run only
verifies, so a test run can never bless a change by itself. The JSON expectations are
written by hand and are not recorded.
