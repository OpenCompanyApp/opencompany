//! SVG to PNG: what is rasterised, and what an SVG may not reach for.

mod support;

use opencompany_render::svg::{self, PngOptions, SvgError, SvgInput};
use opencompany_render::{LimitError, Limits, RenderInput, RenderJob, fonts::Fonts, render};

fn to_png(markup: &str, options: &PngOptions, limits: &Limits) -> Result<svg::Png, SvgError> {
    svg::to_png(markup, options, limits, &Fonts::load().unwrap())
}

const RED: &str = "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"200\" height=\"100\">\
<rect width=\"200\" height=\"100\" fill=\"#ff0000\"/></svg>";

// The PNG has the SVG's own size, or the size asked for with the drawing
// kept in proportion and centred.
#[test]
fn rasterises_at_the_svg_size_or_a_requested_one() {
    let intrinsic = to_png(RED, &PngOptions::default(), &Limits::DEFAULT).unwrap();
    assert_eq!((intrinsic.width, intrinsic.height), (200, 100));
    assert_eq!(
        support::rgba(&intrinsic.bytes).get_pixel(199, 99).0,
        [255, 0, 0, 255]
    );

    let wide = to_png(
        RED,
        &PngOptions {
            width: Some(400),
            height: None,
        },
        &Limits::DEFAULT,
    )
    .unwrap();
    assert_eq!((wide.width, wide.height), (400, 200));
    let tall = to_png(
        RED,
        &PngOptions {
            width: None,
            height: Some(50),
        },
        &Limits::DEFAULT,
    )
    .unwrap();
    assert_eq!((tall.width, tall.height), (100, 50));

    let square = to_png(
        RED,
        &PngOptions {
            width: Some(100),
            height: Some(100),
        },
        &Limits::DEFAULT,
    )
    .unwrap();
    assert_eq!((square.width, square.height), (100, 100));
    let pixels = support::rgba(&square.bytes);
    assert_eq!(
        pixels.get_pixel(50, 25).0,
        [255, 0, 0, 255],
        "the drawing is centred"
    );
    assert_eq!(
        pixels.get_pixel(50, 2).0,
        [0, 0, 0, 0],
        "the rest of the canvas is transparent"
    );

    let same = to_png(RED, &PngOptions::default(), &Limits::DEFAULT).unwrap();
    assert_eq!(
        same.bytes, intrinsic.bytes,
        "the same SVG gives the same PNG"
    );
}

// Text is drawn with the bundled fonts, whichever family the SVG names.
#[test]
fn draws_text_with_the_bundled_fonts() {
    let text = |attributes: &str| {
        format!(
            "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"300\" height=\"60\">\
<rect width=\"300\" height=\"60\" fill=\"#fff\"/>\
<text x=\"10\" y=\"40\" font-size=\"28\" {attributes}>Hello ffi</text></svg>"
        )
    };
    let plain = to_png(&text(""), &PngOptions::default(), &Limits::DEFAULT).unwrap();
    let mono = to_png(
        &text("font-family=\"monospace\""),
        &PngOptions::default(),
        &Limits::DEFAULT,
    )
    .unwrap();
    let bold = to_png(
        &text("font-weight=\"bold\""),
        &PngOptions::default(),
        &Limits::DEFAULT,
    )
    .unwrap();
    let serif = to_png(
        &text("font-family=\"serif\""),
        &PngOptions::default(),
        &Limits::DEFAULT,
    )
    .unwrap();
    for image in [&plain, &mono, &bold, &serif] {
        assert!(
            support::ink(&support::rgba(&image.bytes)) > 200,
            "text was drawn"
        );
    }
    // Each of the three fonts draws the word differently.
    assert_ne!(plain.bytes, mono.bytes);
    assert_ne!(plain.bytes, bold.bytes);
    // The serif family is mapped onto the bundled sans as well.
    assert_eq!(plain.bytes, serif.bytes);
}

// An SVG can embed images only as data URLs. Anything else is not loaded,
// and never read from disk; an oversized data URL is refused.
#[test]
fn embeds_data_urls_and_nothing_else() {
    let with_image = |href: &str| {
        format!(
            "<svg xmlns=\"http://www.w3.org/2000/svg\" xmlns:xlink=\"http://www.w3.org/1999/xlink\" width=\"40\" height=\"40\">\
<image x=\"0\" y=\"0\" width=\"40\" height=\"40\" xlink:href=\"{href}\"/></svg>"
        )
    };
    let png = support::image(image::ImageFormat::Png, 4, 4);
    let data = format!("data:image/png;base64,{}", support::base64(&png));
    let embedded = to_png(&with_image(&data), &PngOptions::default(), &Limits::DEFAULT).unwrap();
    let pixels = support::rgba(&embedded.bytes);
    assert_eq!(
        pixels.get_pixel(0, 0).0,
        [0, 0, 128, 255],
        "the gradient's corner: {:?}",
        pixels.get_pixel(0, 0).0
    );
    assert_eq!(pixels.get_pixel(39, 39).0, [3, 3, 128, 255]);
    assert!(support::ink(&pixels) > 100);

    // A JPEG is embedded too; a path, a `file:` URL and an `http:` URL are not.
    let jpeg = format!(
        "data:image/jpeg;base64,{}",
        support::base64(&support::image(image::ImageFormat::Jpeg, 4, 4))
    );
    let embedded = to_png(&with_image(&jpeg), &PngOptions::default(), &Limits::DEFAULT).unwrap();
    assert!(support::ink(&support::rgba(&embedded.bytes)) > 100);
    for href in [
        "/etc/passwd",
        "file:///etc/passwd",
        "https://example.com/x.png",
        "C:\\Windows\\win.ini",
    ] {
        let image = to_png(&with_image(href), &PngOptions::default(), &Limits::DEFAULT).unwrap();
        assert_eq!(
            support::rgba(&image.bytes).get_pixel(20, 20).0[3],
            0,
            "{href}: nothing was drawn"
        );
    }

    // The size in the header is checked before anything is decoded.
    let bomb = format!(
        "data:image/png;base64,{}",
        support::base64(&support::png_claiming(5000, 4))
    );
    assert_eq!(
        to_png(&with_image(&bomb), &PngOptions::default(), &Limits::DEFAULT).unwrap_err(),
        SvgError::Limit(LimitError::ImageWidth {
            limit: 4096,
            actual: 5000
        })
    );
}

// Markup that is not SVG, sizes that cannot be, and every limit.
#[test]
fn refuses_what_it_cannot_rasterise() {
    let error = to_png(
        "<html><body>not svg</body></html>",
        &PngOptions::default(),
        &Limits::DEFAULT,
    )
    .unwrap_err();
    assert!(matches!(error, SvgError::Parse(_)), "{error}");
    assert!(
        matches!(error, SvgError::Parse(_) | SvgError::Size(_)),
        "{error}"
    );
    let error = to_png(
        RED,
        &PngOptions {
            width: Some(0),
            height: None,
        },
        &Limits::DEFAULT,
    )
    .unwrap_err();
    assert!(matches!(error, SvgError::Size(_)), "{error}");

    let narrow = Limits {
        max_image_width: 100,
        ..Limits::DEFAULT
    };
    assert_eq!(
        to_png(RED, &PngOptions::default(), &narrow).unwrap_err(),
        SvgError::Limit(LimitError::ImageWidth {
            limit: 100,
            actual: 200
        })
    );
    let source = Limits {
        max_source_bytes: RED.len() - 1,
        ..Limits::DEFAULT
    };
    assert_eq!(
        to_png(RED, &PngOptions::default(), &source).unwrap_err(),
        SvgError::Limit(LimitError::InputBytes {
            limit: RED.len() - 1,
            actual: RED.len()
        })
    );
    let full = to_png(RED, &PngOptions::default(), &Limits::DEFAULT).unwrap();
    let output = Limits {
        max_output_bytes: full.bytes.len() - 1,
        ..Limits::DEFAULT
    };
    assert_eq!(
        to_png(RED, &PngOptions::default(), &output).unwrap_err(),
        SvgError::Limit(LimitError::OutputBytes {
            limit: full.bytes.len() - 1,
            actual: Some(full.bytes.len())
        })
    );
}

// Through the sandbox boundary an SVG is a PNG with its size.
#[test]
fn a_job_renders_an_svg_to_a_png() {
    let output = render(&RenderJob {
        limits: Limits::DEFAULT,
        input: RenderInput::Svg(SvgInput {
            svg: RED.to_owned(),
            png: PngOptions::default(),
        }),
    })
    .unwrap();
    assert_eq!(output.media_type, opencompany_render::PNG_MEDIA_TYPE);
    assert_eq!(output.extension, "png");
    assert_eq!(
        output.size,
        Some(opencompany_render::ImageSize {
            width: 200,
            height: 100
        })
    );
    assert!(
        output
            .bytes
            .as_slice()
            .starts_with(&[0x89, b'P', b'N', b'G'])
    );
    assert_eq!(
        serde_json::from_str::<SvgInput>(r#"{"svg": "<svg/>", "png": {"width": 300}}"#)
            .unwrap()
            .png
            .width,
        Some(300)
    );
}
