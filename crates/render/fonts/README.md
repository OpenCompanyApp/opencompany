# Bundled fonts

The fonts `opencompany-render` compiles into the binary and renders with on every
install, self-hosted or Cloud. They are embedded with `include_bytes!` from
`src/fonts.rs`, which is the only place that refers to them, and nothing here is read at
runtime. Total: 2.7 MB.

| Directory | Family | Style | Bytes | Licence |
|---|---|---|---|---|
| `OpenSans/` | Open Sans | variable, upright (weights 300–800) | 532 636 | SIL Open Font License 1.1 |
| `OpenSans/` | Open Sans | variable, italic | 583 992 | SIL Open Font License 1.1 |
| `DejaVuSansMono/` | DejaVu Sans Mono | Book | 340 712 | Bitstream Vera licence, DejaVu changes in the public domain |
| `NewComputerModernMath/` | New Computer Modern Math | Regular | 1 306 268 | GUST Font License |

Each directory holds the licence text next to the font. `opencompany_render::fonts::LICENCES`
carries the same texts in the binary for an about or licence screen.

## Why these three

Open Sans is the default text font for documents, charts and SVG. It is a variable font,
so one file per slant covers every weight a template or a bold run asks for.

The typesetter (Typst 0.15) sets raw text in **DejaVu Sans Mono** and equations in **New
Computer Modern Math** by name, with no setting to change that from the outside. A
document with a code span or a formula does not compile unless the font book has those
exact families, so they are bundled under those names. Without New Computer Modern Math a
formula fails with "no font could be found"; the 1.3 MB is the price of math working the
way it does in Typst's own tool.

## Sources

Unmodified copies, renamed only to drop characters that are awkward in file names.

| File | Source | Upstream commit | SHA-256 |
|---|---|---|---|
| `OpenSans-Variable.ttf` | [google/fonts](https://github.com/google/fonts/blob/main/ofl/opensans/OpenSans%5Bwdth%2Cwght%5D.ttf), `ofl/opensans` | `38f49ace70adb7c6cfa5953562eba3fd59a01cb7` (2026-12-02) | `36643644f318a812aab2d2ed3bb98f8cf0872527f835fe9398d95fe6b9adb878` |
| `OpenSans-Italic-Variable.ttf` | google/fonts, `ofl/opensans/OpenSans-Italic[wdth,wght].ttf` | same | `fe269381e992f32e135801740998544d6235061e37c93ec067ad2be3edd5b17b` |
| `OFL.txt` | google/fonts, `ofl/opensans/OFL.txt` | same | |
| `DejaVuSansMono.ttf` | [typst/typst-assets](https://github.com/typst/typst-assets/blob/main/files/fonts/DejaVuSansMono.ttf), the copy Typst ships | `3e4a92a121f9bdb58601f12a96da471b52e37f33`; file last changed 2024-02-27 | `b4a6c3e4faab8773f4ff761d56451646409f29abedd68f05d38c2df667d3c582` |
| `LICENSE.txt` (DejaVu) | [dejavu-fonts/dejavu-fonts](https://github.com/dejavu-fonts/dejavu-fonts/blob/master/LICENSE) | `07522768850b2dd674fe45f5f9e144588805a599` | |
| `NewCMMath-Regular.otf` | [typst/typst-assets](https://github.com/typst/typst-assets/blob/main/files/fonts/NewCMMath-Regular.otf), from [CTAN](https://ctan.org/pkg/newcomputermodern) | same as above; file last changed 2026-06-30 | `d66ac1cc91c55c24d3636ae2df1238076debdff51841f9893fc5419cc2df3df7` |
| `LICENSE.txt` (New CM Math) | the GUST Font License as published by [GUST](https://www.gust.org.pl/projects/e-foundry/newcomputermodern) | | |

## Updating

Replace the file, update the table above, and run `cargo test -p opencompany-render --lib`:
the tests check that each file parses, names the family the renderer expects, and still
carries its licence text.

## Not covered

CJK, Arabic, Hebrew and other scripts outside these three families render as missing-glyph
boxes. A font with that coverage is an order of magnitude larger and is a separate
decision.
