# Document extraction conformance fixtures

Small, self-made documents with the projection the Rust extractor must produce for
each. `opencompany-extract` extracts every file under `documents/` through the real
sandbox (`oc-extract-worker`). It uses the suffix as a hint for delimited text and
detects the other formats from their bytes. It compares each result with
`expected/<filename>.json`, which is either an extraction or the error the document must
produce. One fixture per behaviour:

| Document | What it pins |
|---|---|
| `hello.pdf` | Text layer in reading order; WinAnsi accents; page count |
| `scan.pdf` | An image-only page: empty text with `needs_ocr: true`, not an error |
| `protected.pdf` | User password set: `encrypted` |
| `restricted.pdf` | Owner password only: readable, text extracted |
| `report.docx` | Headings through style names (German style ids), runs, hyperlink text, field result kept and code dropped, tracked changes (deleted out, inserted in), bullets with nesting, style-bound bullet, numbered and lettered lists, a pipe table with an escaped pipe and a line break, a text box rendered once, a footnote appended |
| `deck.pptx` | Presentation order differs from file names; titles, indented bullets, a table, SmartArt reported as skipped, a numbered list, a picture ignored, speaker notes without the slide thumbnail |
| `budget.xlsx` | Two sheets; shared strings, floats, integers, a boolean, an error cell, a date style, a cell with a line break; trailing empties trimmed |
| `ledger.xls` | BIFF8 inside an OLE2 compound file; `LabelSst`, `Number`, integer `RK`, `BoolErr`, a date format; a UTF-16 shared string |
| `plan.ods` | ODF value types: string, float, boolean, date, a formula's cached value |
| `quotes.csv` | Pass-through of a UTF-8 file with a byte-order mark (removed), CRLF and RFC 4180 quoting left as they are |
| `legacy.csv` | Windows-1252 bytes: decoded, with a `transcoded` warning |
| `utf16.csv` | UTF-16LE with a byte-order mark: decoded, with a `transcoded` warning |
| `notes.tsv` | Tab-delimited text is passed through like CSV |
| `dot.png`, `dot.gif`, `dot.bmp`, `dot.tif` | Image header facts: format, dimensions, colour type |

JPEG has no committed file because nothing in the repository writes JPEG; the test in
`next/crates/extract/tests/extract.rs` encodes one with the `image` crate and runs it
through the sandbox.

## Provenance

Every document is written by `tools/make_fixtures.py` from literal content with the
Python standard library only: no third-party files, no Office application, nothing
under a licence other than this repository's. The script is deterministic (fixed zip
timestamps), so regenerating yields byte-identical files and content hashes.

    python3 tests/conformance/extract/tools/make_fixtures.py

## Recording

`expected/` is produced by the Rust extractor, not by the script, so it pins what the
Rust code does. After a deliberate change in how text is rendered:

1. bump `EXTRACTOR_VERSION` in `next/crates/extract/src/hash.rs`, so cached projections
   are recomputed;
2. run `OC_RECORD_EXPECTED=1 cargo test -p opencompany-extract --test conformance`;
3. read the `expected/` diff before committing it: it is the contract.

Each expected file carries the content hash and cache key of its document, so a change
to either is caught as well.
