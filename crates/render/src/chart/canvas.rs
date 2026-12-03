//! A tiny SVG writer: the shapes a chart is made of, as plain strings.

use std::fmt::{self, Write as _};

use crate::colour::Colour;
use crate::xml::{coordinate, escape};

use super::text::Measurer;

/// Text colour on light fills.
pub(super) const INK: Colour = Colour::rgb(0x11, 0x18, 0x27);
/// White.
pub(super) const WHITE: Colour = Colour::rgb(0xff, 0xff, 0xff);
/// Horizontal alignment of a text element relative to its anchor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Anchor {
    /// The text starts at the anchor.
    Start,
    /// The text is centred on the anchor.
    Middle,
    /// The text ends at the anchor.
    End,
}

impl Anchor {
    fn as_str(self) -> &'static str {
        match self {
            Self::Start => "start",
            Self::Middle => "middle",
            Self::End => "end",
        }
    }
}

/// The body of an SVG document being written.
#[derive(Debug, Default)]
pub(super) struct Svg {
    body: String,
}

impl Svg {
    /// A filled rectangle.
    pub(super) fn rect(
        &mut self,
        x: f64,
        y: f64,
        width: f64,
        height: f64,
        fill: Colour,
        extra: &str,
    ) {
        self.write(format_args!(
            r#"<rect x="{}" y="{}" width="{}" height="{}" fill="{}" {extra}/>"#,
            coordinate(x),
            coordinate(y),
            coordinate(width),
            coordinate(height),
            fill.hex()
        ));
    }

    /// A line segment.
    pub(super) fn line(
        &mut self,
        (x1, y1): (f64, f64),
        (x2, y2): (f64, f64),
        stroke: Colour,
        width: f64,
        extra: &str,
    ) {
        self.write(format_args!(
            r#"<line x1="{}" y1="{}" x2="{}" y2="{}" stroke="{}" stroke-width="{}" {extra}/>"#,
            coordinate(x1),
            coordinate(y1),
            coordinate(x2),
            coordinate(y2),
            stroke.hex(),
            coordinate(width)
        ));
    }

    /// A circle.
    pub(super) fn circle(
        &mut self,
        cx: f64,
        cy: f64,
        radius: f64,
        fill: Colour,
        stroke: Option<Colour>,
    ) {
        let stroke = match stroke {
            Some(colour) => format!(r#" stroke="{}" stroke-width="1""#, colour.hex()),
            None => String::new(),
        };
        self.write(format_args!(
            r#"<circle cx="{}" cy="{}" r="{}" fill="{}"{stroke}/>"#,
            coordinate(cx),
            coordinate(cy),
            coordinate(radius),
            fill.hex()
        ));
    }

    /// A path with an optional fill and stroke.
    pub(super) fn path(
        &mut self,
        data: &str,
        fill: Option<Colour>,
        fill_opacity: Option<f64>,
        stroke: Option<(Colour, f64)>,
    ) {
        let fill = match fill {
            Some(colour) => format!(r#" fill="{}""#, colour.hex()),
            None => " fill=\"none\"".to_owned(),
        };
        let opacity = fill_opacity
            .map(|opacity| format!(r#" fill-opacity="{}""#, coordinate(opacity)))
            .unwrap_or_default();
        let stroke = match stroke {
            Some((colour, width)) => format!(
                r#" stroke="{}" stroke-width="{}" stroke-linejoin="round" stroke-linecap="round""#,
                colour.hex(),
                coordinate(width)
            ),
            None => String::new(),
        };
        self.write(format_args!(r#"<path d="{data}"{fill}{opacity}{stroke}/>"#));
    }

    /// One line of text.
    pub(super) fn text(
        &mut self,
        (x, y): (f64, f64),
        text: &str,
        (size, weight): (f64, u16),
        fill: Colour,
        anchor: Anchor,
        extra: &str,
    ) {
        self.write(format_args!(
            r#"<text x="{}" y="{}" font-size="{}" font-weight="{weight}" fill="{}" text-anchor="{}"{extra}>{}</text>"#,
            coordinate(x),
            coordinate(y),
            coordinate(size),
            fill.hex(),
            anchor.as_str(),
            escape(text)
        ));
    }

    /// Wrap the body in the document element.
    pub(super) fn finish(self, width: f64, height: f64, label: &str) -> String {
        let mut out = String::with_capacity(self.body.len() + 320);
        // Writing to a `String` cannot fail.
        let _ = write!(
            out,
            "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{w}\" height=\"{h}\" viewBox=\"0 0 {w} {h}\" role=\"img\" aria-label=\"{label}\">\n<title>{label}</title>\n<g font-family=\"{family}\">\n{body}</g>\n</svg>\n",
            w = coordinate(width),
            h = coordinate(height),
            label = escape(label),
            family = crate::fonts::SVG_FAMILY,
            body = self.body,
        );
        out
    }

    fn write(&mut self, args: fmt::Arguments<'_>) {
        // Writing to a `String` cannot fail.
        let _ = self.body.write_fmt(args);
        self.body.push('\n');
    }
}

/// The text, or the longest start of it that fits `width` once an ellipsis
/// is added.
pub(super) fn fit(
    text: &str,
    width: f64,
    measurer: &mut Measurer,
    size: f64,
    weight: u16,
) -> String {
    if measurer.width(text, size, weight) <= width {
        return text.to_owned();
    }
    let characters: Vec<char> = text.chars().collect();
    // `fits` is the longest prefix whose ellipsis form fits; `overflows` the
    // shortest that does not. Halving the gap finds the boundary in a few
    // measurements instead of one per character.
    let (mut fits, mut overflows) = (0usize, characters.len());
    while overflows - fits > 1 {
        let middle = (fits + overflows) / 2;
        let candidate: String = characters[..middle].iter().collect::<String>() + "…";
        if measurer.width(&candidate, size, weight) <= width {
            fits = middle;
        } else {
            overflows = middle;
        }
    }
    let mut fitted: String = characters[..fits].iter().collect();
    fitted.push('…');
    fitted
}

/// The text colour that stays readable on a fill of `colour`.
pub(super) fn ink_on(colour: Colour) -> Colour {
    let [red, green, blue] = [
        f64::from(colour.r),
        f64::from(colour.g),
        f64::from(colour.b),
    ];
    let luminance = 0.299 * red + 0.587 * green + 0.114 * blue;
    if luminance >= 150.0 { INK } else { WHITE }
}
