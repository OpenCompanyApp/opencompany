//! SVG to PNG through `resvg`, using only the bundled fonts.
//!
//! This is the rasteriser behind [`crate::chart`] and the replacement for the
//! PHP `render_svg` tool's `rsvg-convert` subprocess. It has the same isolation
//! rule as the Typst renderer: an SVG sees no file and no network. Images can
//! be embedded only as data URLs, and their pixel size is checked from the
//! header before anything is decoded.

use std::io::Cursor;
use std::sync::{Arc, Mutex};

use resvg::usvg::{self, ImageHrefResolver, ImageKind};
use serde::{Deserialize, Serialize};

use crate::fonts::Fonts;
use crate::limits::{LimitError, Limits};

/// Size of the PNG `svg::to_png` produces.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct PngOptions {
    /// Width of the canvas in pixels. `None` keeps the SVG's own size.
    pub width: Option<u32>,
    /// Height of the canvas in pixels. `None` keeps the SVG's aspect ratio.
    pub height: Option<u32>,
}

/// SVG markup to rasterise.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SvgInput {
    /// The SVG markup.
    pub svg: String,
    /// Size of the PNG. With nothing set, the SVG's own size.
    #[serde(default)]
    pub png: PngOptions,
}

/// A PNG image.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Png {
    /// The PNG file.
    pub bytes: Vec<u8>,
    /// Width in pixels.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
}

/// Why an SVG could not be rasterised.
#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub enum SvgError {
    /// The markup is not SVG this renderer can read. The message carries the
    /// parser's position.
    #[error("the SVG could not be read: {0}")]
    Parse(String),
    /// The sizes asked for cannot be produced.
    #[error("{0}")]
    Size(String),
    /// The bundled fonts could not be loaded, which only a corrupt build causes.
    #[error("the bundled fonts could not be loaded: {0}")]
    Fonts(String),
    /// A limit was exceeded.
    #[error(transparent)]
    Limit(#[from] LimitError),
    /// The PNG encoder failed, which only happens when memory runs out.
    #[error("the PNG could not be encoded: {0}")]
    Encode(String),
}

/// The error as the render child reports it: one key naming what went wrong
/// (`parse`, `size`, `fonts`, `limit` or `encode`) and its detail.
impl serde::Serialize for SvgError {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeMap;

        let mut map = serializer.serialize_map(Some(1))?;
        match self {
            Self::Parse(message) => map.serialize_entry("parse", message)?,
            Self::Size(message) => map.serialize_entry("size", message)?,
            Self::Fonts(message) => map.serialize_entry("fonts", message)?,
            Self::Limit(limit) => map.serialize_entry("limit", limit)?,
            Self::Encode(message) => map.serialize_entry("encode", message)?,
        }
        map.end()
    }
}

/// Render SVG markup to a PNG.
///
/// With no [`PngOptions`] the image has the SVG's own size in CSS pixels. With
/// a width or a height the drawing is scaled to fit inside that box, keeping
/// its aspect ratio, and centred on a canvas of exactly that size; the canvas
/// stays transparent where the drawing does not reach.
pub fn to_png(
    svg: &str,
    options: &PngOptions,
    limits: &Limits,
    fonts: &Fonts,
) -> Result<Png, SvgError> {
    if options.width == Some(0) || options.height == Some(0) {
        return Err(SvgError::Size(
            "width and height must be at least 1 pixel".into(),
        ));
    }
    limits.check_input_bytes(svg.len())?;

    // The parser can only skip an image it will not accept, so an oversized
    // one is recorded here while parsing and refused once parsing is done.
    let oversized = Arc::new(Mutex::new(None));
    let resolver = {
        let oversized = Arc::clone(&oversized);
        ImageHrefResolver {
            resolve_data: Box::new(move |mime, data, options| {
                resolve_data(mime, data, options, limits, &oversized)
            }),
            // No path is ever opened: a file name, a URL or `file://` here
            // resolves to nothing.
            resolve_string: Box::new(|_, _| None),
        }
    };
    let usvg_options = usvg::Options {
        fontdb: Arc::new(fonts.fontdb()),
        // The SVG default family is "Times New Roman", which is not bundled.
        font_family: crate::fonts::SANS.to_owned(),
        image_href_resolver: resolver,
        ..usvg::Options::default()
    };
    let tree =
        usvg::Tree::from_str(svg, &usvg_options).map_err(|err| SvgError::Parse(err.to_string()))?;
    if let Some(limit) = oversized
        .lock()
        .unwrap_or_else(|err| err.into_inner())
        .take()
    {
        return Err(limit.into());
    }

    let size = tree.size();
    let (scale, offset_x, offset_y) = fit(size, options)?;
    let length = |value: f32| f64::from(value);
    let requested = |value: u32| f64::from(value);
    let (canvas_width, canvas_height) = match (options.width, options.height) {
        (Some(width), Some(height)) => (requested(width), requested(height)),
        (Some(width), None) => (requested(width), (length(size.height()) * scale).ceil()),
        (None, Some(height)) => ((length(size.width()) * scale).ceil(), requested(height)),
        (None, None) => (length(size.width()).ceil(), length(size.height()).ceil()),
    };
    let width = to_pixels(canvas_width)?;
    let height = to_pixels(canvas_height)?;
    limits.check_image(width, height)?;

    let mut pixmap = tiny_skia::Pixmap::new(width, height)
        .ok_or_else(|| SvgError::Size(format!("{width}x{height} pixels cannot be allocated")))?;
    resvg::render(
        &tree,
        tiny_skia::Transform::from_scale(scale as f32, scale as f32)
            .post_translate(offset_x as f32, offset_y as f32),
        &mut pixmap.as_mut(),
    );
    let bytes = pixmap
        .encode_png()
        .map_err(|err| SvgError::Encode(err.to_string()))?;
    limits.check_output_bytes(bytes.len())?;

    Ok(Png {
        bytes,
        width,
        height,
    })
}

/// Scale and centring offsets that fit the drawing into the requested canvas.
fn fit(size: usvg::Size, options: &PngOptions) -> Result<(f64, f64, f64), SvgError> {
    let (svg_width, svg_height) = (f64::from(size.width()), f64::from(size.height()));
    let per = |length: f64, requested: u32| {
        if length > 0.0 {
            Ok(f64::from(requested) / length)
        } else {
            Err(SvgError::Size(
                "the SVG has no width or height to scale".into(),
            ))
        }
    };
    Ok(match (options.width, options.height) {
        (None, None) => (1.0, 0.0, 0.0),
        (Some(width), None) => (per(svg_width, width)?, 0.0, 0.0),
        (None, Some(height)) => (per(svg_height, height)?, 0.0, 0.0),
        (Some(width), Some(height)) => {
            let scale = per(svg_width, width)?.min(per(svg_height, height)?);
            let (width, height) = (f64::from(width), f64::from(height));
            let offset_x = (width - svg_width * scale) / 2.0;
            let offset_y = (height - svg_height * scale) / 2.0;
            (scale, offset_x, offset_y)
        }
    })
}

/// A canvas length in pixels, refusing anything that does not fit a PNG.
fn to_pixels(value: f64) -> Result<u32, SvgError> {
    let rounded = value.ceil();
    if !(1.0..=f64::from(u32::MAX)).contains(&rounded) {
        return Err(SvgError::Size(format!(
            "the image would be {value} pixels, which is not a size a PNG can have"
        )));
    }
    u32::try_from(rounded as u64)
        .map_err(|_| SvgError::Size("the image is too large for a PNG".into()))
}

/// The parser's data-URL resolver, refusing images beyond the limits.
///
/// `resvg` decodes embedded rasters at render time with no bound of its own, so
/// a small file that claims huge dimensions would be expanded into memory. The
/// header alone gives the dimensions; that is all this reads.
fn resolve_data(
    mime: &str,
    data: Arc<Vec<u8>>,
    options: &usvg::Options<'_>,
    limits: &Limits,
    oversized: &Mutex<Option<LimitError>>,
) -> Option<ImageKind> {
    let kind = ImageHrefResolver::default_data_resolver()(mime, data, options)?;
    let (width, height) = match &kind {
        ImageKind::SVG(tree) => (
            tree.size().width().ceil() as u32,
            tree.size().height().ceil() as u32,
        ),
        raster => header_size(raster)?,
    };
    if let Err(limit) = limits.check_image(width, height) {
        let mut oversized = oversized.lock().unwrap_or_else(|err| err.into_inner());
        if oversized.is_none() {
            *oversized = Some(limit);
        }
        return None;
    }
    Some(kind)
}

/// `(width, height)` from the header of a PNG, JPEG, GIF or WebP buffer.
fn header_size(kind: &ImageKind) -> Option<(u32, u32)> {
    let data = match kind {
        ImageKind::JPEG(data)
        | ImageKind::PNG(data)
        | ImageKind::GIF(data)
        | ImageKind::WEBP(data) => data,
        ImageKind::SVG(_) => return None,
    };
    image::ImageReader::new(Cursor::new(data.as_slice()))
        .with_guessed_format()
        .ok()?
        .into_dimensions()
        .ok()
}
