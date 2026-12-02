//! The fonts every OpenCompany install renders with.
//!
//! Self-hosted installs and Cloud must produce the same output, so fonts are
//! compiled into the binary instead of being read from the host: nothing here
//! touches the file system. The licence texts are in [`fonts/`](../fonts/)
//! and in [`LICENCES`].
//!
//! - **Open Sans** (upright and italic, variable) is the default text font
//!   for documents and the font of every chart and SVG. SIL Open Font
//!   License 1.1.
//! - **DejaVu Sans Mono** is the font of code. Typst asks for it by name
//!   when it sets the font of raw text, which is why it is the bundled
//!   monospace family rather than a newer one. Bitstream Vera licence, with
//!   the DejaVu changes in the public domain.
//! - **New Computer Modern Math** is the font of equations. Typst asks for
//!   it by name too, and without it a document with `$...$` does not compile.
//!   GUST Font License.
//!
//! CJK and other scripts outside these families are not available yet; text
//! in them renders as missing-glyph boxes rather than failing.

use std::sync::Arc;

use typst::text::{Font, FontBook};
use typst::utils::LazyHash;

/// Family name of the bundled proportional font.
pub const SANS: &str = "Open Sans";
/// Family name of the bundled monospace font.
pub const MONO: &str = "DejaVu Sans Mono";
/// Family name of the bundled math font.
pub const MATH: &str = "New Computer Modern Math";
/// The `font-family` list written into SVG, so a viewer without the bundled
/// font falls back to its own sans-serif instead of its default serif.
pub const SVG_FAMILY: &str = "Open Sans, sans-serif";

static SANS_UPRIGHT: &[u8] = include_bytes!("../fonts/OpenSans/OpenSans-Variable.ttf");
static SANS_ITALIC: &[u8] = include_bytes!("../fonts/OpenSans/OpenSans-Italic-Variable.ttf");
static MONO_UPRIGHT: &[u8] = include_bytes!("../fonts/DejaVuSansMono/DejaVuSansMono.ttf");
static MATH_REGULAR: &[u8] = include_bytes!("../fonts/NewComputerModernMath/NewCMMath-Regular.otf");
static SANS_LICENCE: &str = include_str!("../fonts/OpenSans/OFL.txt");
static MONO_LICENCE: &str = include_str!("../fonts/DejaVuSansMono/LICENSE.txt");
static MATH_LICENCE: &str = include_str!("../fonts/NewComputerModernMath/LICENSE.txt");

/// Licence notices for the bundled fonts, as `(family, licence text)` pairs.
/// An application that lists its licences shows these.
pub const LICENCES: [(&str, &str); 3] = [
    (SANS, SANS_LICENCE),
    (MONO, MONO_LICENCE),
    (MATH, MATH_LICENCE),
];

/// The bundled font files, as `(family, file name, bytes)` in load order.
const FILES: [(&str, &str, &[u8]); 4] = [
    (SANS, "OpenSans-Variable.ttf", SANS_UPRIGHT),
    (SANS, "OpenSans-Italic-Variable.ttf", SANS_ITALIC),
    (MONO, "DejaVuSansMono.ttf", MONO_UPRIGHT),
    (MATH, "NewCMMath-Regular.otf", MATH_REGULAR),
];

/// The bundled fonts, parsed for one render.
///
/// There is no global font cache: a render builds the set it needs and drops
/// it, so one render can never observe another's state. Parsing is lazy in
/// the font engine and costs little compared with laying out.
pub struct Fonts {
    /// The fonts in [`FILES`] order, which is also the font book's index order.
    fonts: Vec<Font>,
    /// Metadata for Typst's font selection.
    book: LazyHash<FontBook>,
}

impl Fonts {
    /// Parse every bundled font. Fails only if the embedded files are
    /// corrupt, which a build cannot produce because this is tested.
    pub fn load() -> Result<Self, String> {
        let mut fonts = Vec::with_capacity(FILES.len());
        for (family, file, data) in FILES {
            let font = Font::new(typst::foundations::Bytes::new(data), 0)
                .ok_or_else(|| format!("the bundled font {file} of {family} is corrupt"))?;
            if !font.info().family.eq_ignore_ascii_case(family) {
                return Err(format!(
                    "the bundled font {file} names itself {} instead of {family}",
                    font.info().family
                ));
            }
            fonts.push(font);
        }
        let book = LazyHash::new(FontBook::from_fonts(&fonts));
        Ok(Self { fonts, book })
    }

    /// Typst's font book: which families and styles exist, and at which index.
    ///
    /// This is what a [`World`](typst::World) returns from its `book` method.
    pub fn book(&self) -> &LazyHash<FontBook> {
        &self.book
    }

    /// The font at a font book index, as a [`World`](typst::World) answers
    /// `font`. Indices outside the book yield `None`, which Typst tolerates.
    pub fn font(&self, index: usize) -> Option<Font> {
        self.fonts.get(index).cloned()
    }

    /// A font database holding only the fonts `resvg` can draw with, with the
    /// generic CSS families mapped onto them.
    ///
    /// The math font is left out: it has no use outside typesetting, and a
    /// fallback that picked it would look wrong.
    pub fn fontdb(&self) -> fontdb::Database {
        let mut database = fontdb::Database::new();
        for (_, _, data) in FILES.iter().filter(|(family, _, _)| *family != MATH) {
            database.load_font_source(fontdb::Source::Binary(Arc::new(*data)));
        }
        database.set_serif_family(SANS);
        database.set_sans_serif_family(SANS);
        database.set_monospace_family(MONO);
        database
    }
}

/// The upright bundled sans font file, for callers that measure text with
/// `ttf-parser` directly.
pub(crate) fn sans_data() -> &'static [u8] {
    SANS_UPRIGHT
}

impl std::fmt::Debug for Fonts {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_list()
            .entries(
                FILES
                    .iter()
                    .map(|(family, file, _)| format!("{family} ({file})")),
            )
            .finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fontdb::Database;

    // Typst asks for two of the bundled families under an exact name when it
    // sets the font of raw text and of equations. The book itself only knows
    // the lower-case spelling, because Typst lower-cases names first.
    #[test]
    fn bundles_the_families_typst_asks_for_by_name() {
        let fonts = Fonts::load().unwrap();
        let book = fonts.book();
        assert_eq!(book.families().count(), 3);
        assert_eq!(
            book.families().map(|(_, ids)| ids.count()).sum::<usize>(),
            4
        );
        for family in [SANS, MONO, MATH] {
            assert!(book.contains_family(&family.to_lowercase()), "{family}");
            assert!(
                book.select(&family.to_lowercase(), Default::default())
                    .is_some(),
                "{family}"
            );
        }
        for style in [
            typst::text::FontStyle::Normal,
            typst::text::FontStyle::Italic,
        ] {
            for weight in [
                typst::text::FontWeight::REGULAR,
                typst::text::FontWeight::BOLD,
            ] {
                assert!(
                    book.select(
                        &SANS.to_lowercase(),
                        typst::text::FontVariant {
                            style,
                            weight,
                            ..Default::default()
                        }
                    )
                    .is_some(),
                    "{style:?} {weight:?}"
                );
            }
        }
        assert!(!book.contains_family("libertinus serif"));
        assert!(!book.contains_family("jetbrains mono"));
    }

    // `resvg` resolves generic families through the database; an unmapped one
    // would silently fall back to whatever the host has.
    #[test]
    fn fontdb_knows_the_generic_families() {
        let fonts = Fonts::load().unwrap();
        let database = fonts.fontdb();
        assert_eq!(database.len(), 3);
        for family in [
            fontdb::Family::Serif,
            fontdb::Family::SansSerif,
            fontdb::Family::Monospace,
        ] {
            assert!(
                database
                    .query(&fontdb::Query {
                        families: &[family],
                        ..Default::default()
                    })
                    .is_some(),
                "{family:?}"
            );
        }
        assert!(
            Database::new()
                .query(&fontdb::Query {
                    families: &[fontdb::Family::SansSerif],
                    ..Default::default()
                })
                .is_none(),
            "an empty database must not resolve generic families, or the mapping above is untested"
        );
    }

    // The licence texts travel with the binary, so an "about" screen can
    // show them without shipping extra files.
    #[test]
    fn carries_the_licence_texts() {
        assert!(LICENCES.iter().all(|(_, text)| text.len() > 500));
        assert!(SANS_LICENCE.contains("SIL OPEN FONT LICENSE Version 1.1"));
        assert!(MONO_LICENCE.contains("Bitstream Vera Fonts Copyright"));
        assert!(MATH_LICENCE.contains("GUST Font License"));
    }
}
