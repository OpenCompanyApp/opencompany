//! Images: header facts only.
//!
//! For a raster image the projection is the format, the pixel dimensions and the colour
//! type, read from the file header without decoding a single pixel: a 200-megapixel
//! scan needs no pixel buffer. EXIF and other ancillary metadata are excluded from
//! the projection. They can carry location, device
//! and camera details that nobody needs for reading a document, and each one is another
//! parser for hostile input. Thumbnails are left to the app, which knows the size it
//! needs; nothing here prevents adding them inside the same sandbox later.
//!
//! Dimensions are bounded at 65536 per side. A header that claims more is either
//! corrupt or an attempt to make a decoder allocate absurdly.

use crate::error::{DocumentError, malformed};
use crate::model::Output;
use image::ImageDecoder;
use std::io::Cursor;

/// Largest dimension in pixels accepted from an image header.
const MAX_DIMENSION: u32 = 1 << 16;

pub(crate) fn extract(bytes: &[u8]) -> Result<Output, DocumentError> {
    let mut reader = image::ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|error| malformed("the image could not be read", &error))?;
    let format = reader.format();
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(MAX_DIMENSION);
    limits.max_image_height = Some(MAX_DIMENSION);
    // No pixel buffer is ever allocated here, so the byte budget of the defaults
    // (which a large but legitimate scan would exceed) does not apply.
    limits.max_alloc = None;
    reader.limits(limits);
    let decoder = reader.into_decoder().map_err(image_error)?;
    let (width, height) = decoder.dimensions();
    if width == 0 || height == 0 || width > MAX_DIMENSION || height > MAX_DIMENSION {
        return Err(DocumentError::Malformed {
            detail: "image dimensions are outside the supported range".into(),
        });
    }
    let format = match format {
        Some(image::ImageFormat::Png) => "png",
        Some(image::ImageFormat::Jpeg) => "jpeg",
        Some(image::ImageFormat::Gif) => "gif",
        Some(image::ImageFormat::WebP) => "webp",
        Some(image::ImageFormat::Bmp) => "bmp",
        Some(image::ImageFormat::Tiff) => "tiff",
        _ => {
            return Err(DocumentError::Unsupported {
                reason: "not a PNG, JPEG, GIF, WebP, BMP or TIFF image".into(),
            });
        }
    };
    Ok(Output::Image {
        format: format.to_string(),
        width,
        height,
        color: format!("{:?}", decoder.color_type()).to_lowercase(),
    })
}

fn image_error(error: image::ImageError) -> DocumentError {
    match error {
        image::ImageError::Unsupported(_) => DocumentError::Unsupported {
            reason: "not a PNG, JPEG, GIF, WebP, BMP or TIFF image".into(),
        },
        other => malformed("the image could not be read", &other),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // A complete 3x2 8-bit greyscale PNG, byte for byte: header facts must come from
    // the header, and a file cut off after the header is still refused.
    const GREYSCALE_PNG: &[u8] = &[
        0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48, 0x44,
        0x52, 0x00, 0x00, 0x00, 0x03, 0x00, 0x00, 0x00, 0x02, 0x08, 0x00, 0x00, 0x00, 0x00, 0xb8,
        0x1f, 0x39, 0xc6, 0x00, 0x00, 0x00, 0x10, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9c, 0x63, 0x60,
        0x88, 0xda, 0xc2, 0xf0, 0x5f, 0xb7, 0x1d, 0x00, 0x09, 0x86, 0x02, 0xc2, 0x7f, 0xec, 0x6c,
        0x08, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4e, 0x44, 0xae, 0x42, 0x60, 0x82,
    ];

    #[test]
    fn png_header_yields_dimensions_and_colour_type_without_decoding() {
        assert_eq!(
            extract(GREYSCALE_PNG).unwrap(),
            Output::Image {
                format: "png".into(),
                width: 3,
                height: 2,
                color: "l8".into(),
            }
        );
    }

    #[test]
    fn non_images_and_truncated_headers_are_refused() {
        assert!(matches!(
            extract(b"not an image at all"),
            Err(DocumentError::Unsupported { .. })
        ));
        assert!(matches!(
            extract(&GREYSCALE_PNG[..16]),
            Err(DocumentError::Malformed { .. })
        ));
    }
}
