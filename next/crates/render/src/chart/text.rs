//! Measuring text with the bundled font, so charts can leave room for labels.
//!
//! The measurement is the sum of glyph advances, without kerning or shaping.
//! That is close enough to decide margins and to thin out tick labels; the
//! rasteriser does the real shaping when the SVG is drawn.

use ttf_parser::Tag;

use crate::fonts;

/// Measures strings in the bundled sans font.
pub(crate) struct Measurer {
    face: Option<ttf_parser::Face<'static>>,
}

impl Measurer {
    /// Open the bundled font for measuring.
    pub fn new() -> Self {
        // The bytes are static, so the face borrows nothing that can go away.
        Self {
            face: ttf_parser::Face::parse(fonts::sans_data(), 0).ok(),
        }
    }

    /// Width in pixels of `text` set at `size` pixels and the given `weight`.
    ///
    /// Without a usable font every character is taken as half an em wide,
    /// which is a fair average and keeps the layout from collapsing.
    pub fn width(&mut self, text: &str, size: f64, weight: u16) -> f64 {
        let Some(face) = self.face.as_mut() else {
            return text.chars().count() as f64 * size * 0.5;
        };
        // The bundled font is variable; weight is an axis, not a second file.
        face.set_variation(Tag::from_bytes(b"wght"), f32::from(weight));
        let units_per_em = f64::from(face.units_per_em());
        let units: f64 = text
            .chars()
            .map(|ch| {
                face.glyph_index(ch)
                    .and_then(|glyph| face.glyph_hor_advance(glyph))
                    .map_or(0.5 * units_per_em, f64::from)
            })
            .sum();
        units / units_per_em * size
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Layout depends on three facts: wider text measures wider, bold is wider
    // than regular, and a character the font lacks still gets a width.
    #[test]
    fn measures_with_the_bundled_font() {
        let mut measurer = Measurer::new();
        let hello = measurer.width("hello", 12.0, 400);
        assert!(hello > 20.0 && hello < 40.0, "{hello}");
        assert!(measurer.width("hello hello", 12.0, 400) > hello * 1.9);
        assert!(measurer.width("hello", 12.0, 700) > hello);
        assert_eq!(measurer.width("", 12.0, 400), 0.0);
        assert!(measurer.width("日本語", 12.0, 400) > 0.0);
    }
}
