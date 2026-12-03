//! Charts: the SVG a specification produces, the PNG made from it, and what
//! is refused.
//!
//! The SVG is checked as XML, so a chart that is merely well formed but wrong
//! would pass; what it says is checked through the text it carries and the
//! shapes it draws. `conformance.rs` keeps the exact markup.

mod support;

use opencompany_render::chart::{
    self, ChartError, ChartInput, ChartKind, ChartProblem, ChartSpec, Legend, Point, Series, X,
};
use opencompany_render::svg::PngOptions;
use opencompany_render::{LimitError, Limits};
use serde_json::json;

const FIRST: &str = "#4e79a7";
const SECOND: &str = "#f28e2b";

fn spec(value: serde_json::Value) -> ChartSpec {
    serde_json::from_value(value).unwrap()
}

fn svg(value: serde_json::Value) -> chart::Chart {
    chart::render_svg(&spec(value), &Limits::DEFAULT).unwrap()
}

fn quarters() -> serde_json::Value {
    json!([["Q1", 12.5], ["Q2", 15], ["Q3", 9.75], ["Q4", 21]])
}

/// The text of every `<text>` element, whitespace collapsed.
fn texts(svg: &str) -> Vec<String> {
    let document = roxmltree::Document::parse(svg).expect("well-formed SVG");
    document
        .descendants()
        .filter(|node| node.has_tag_name("text"))
        .map(|node| support::squash(node.text().unwrap_or_default()))
        .collect()
}

fn count(svg: &str, needle: &str) -> usize {
    svg.matches(needle).count()
}

/// The rectangles filled with `colour`, as `(x, y, width, height)`. A legend
/// swatch is a small rectangle in the series colour, so bars are told apart
/// by their size.
fn rects(svg: &str, colour: &str) -> Vec<(f64, f64, f64, f64)> {
    let document = roxmltree::Document::parse(svg).expect("well-formed SVG");
    document
        .descendants()
        .filter(|node| node.has_tag_name("rect") && node.attribute("fill") == Some(colour))
        .map(|rect| {
            let number = |name: &str| {
                rect.attribute(name)
                    .and_then(|value| value.parse().ok())
                    .expect("a number")
            };
            (number("x"), number("y"), number("width"), number("height"))
        })
        .collect()
}

/// The bars of a colour: the rectangles that are taller than a swatch.
fn bars(svg: &str, colour: &str) -> Vec<(f64, f64, f64, f64)> {
    rects(svg, colour)
        .into_iter()
        .filter(|bar| bar.3 > 12.0)
        .collect()
}

/// The `y` of the text element that says `label`.
fn text_y(svg: &str, label: &str) -> f64 {
    let document = roxmltree::Document::parse(svg).expect("well-formed SVG");
    document
        .descendants()
        .find(|node| node.has_tag_name("text") && node.text() == Some(label))
        .and_then(|node| node.attribute("y"))
        .and_then(|y| y.parse().ok())
        .unwrap_or_else(|| panic!("no text {label:?}"))
}

// Every kind of chart comes out as well-formed SVG of the asked-for size,
// with the title, the axis titles and the legend where they belong.
#[test]
fn draws_each_kind_as_well_formed_svg() {
    for kind in ["bar", "line", "area", "pie", "scatter"] {
        let chart = svg(json!({
            "type": kind,
            "title": "Revenue by quarter",
            "series": [{ "name": "Revenue", "data": quarters() }],
            "width": 640, "height": 360
        }));
        let document = roxmltree::Document::parse(&chart.svg)
            .unwrap_or_else(|error| panic!("{kind}: {error}"));
        let root = document.root_element();
        assert!(root.has_tag_name("svg"), "{kind}");
        assert_eq!(root.attribute("viewBox"), Some("0 0 640 360"), "{kind}");
        assert_eq!(root.attribute("role"), Some("img"), "{kind}");
        assert_eq!(
            root.attribute("aria-label"),
            Some("Revenue by quarter"),
            "{kind}"
        );
        assert_eq!((chart.width, chart.height), (640, 360));
        assert!(chart.png.is_none());
        let text = texts(&chart.svg);
        assert!(
            text.contains(&"Revenue by quarter".to_owned()),
            "{kind}: {text:?}"
        );
        if kind != "pie" {
            // A single series has nothing to explain: no legend.
            assert!(!text.contains(&"Revenue".to_owned()), "{kind}: {text:?}");
            assert!(
                text.contains(&"Q1".to_owned()) && text.contains(&"Q4".to_owned()),
                "{kind}: {text:?}"
            );
        }
    }

    let bar = svg(json!({ "type": "bar", "series": [{ "data": quarters() }] }));
    // One bar per point, in the first colour of the palette.
    assert_eq!(bars(&bar.svg, FIRST).len(), 4, "{}", bar.svg);

    let line = svg(json!({ "type": "line", "series": [{ "data": quarters() }] }));
    assert_eq!(
        count(
            &line.svg,
            &format!(" stroke=\"{FIRST}\" stroke-width=\"2\"")
        ),
        1,
        "{}",
        line.svg
    );

    let scatter = svg(json!({ "type": "scatter", "series": [{ "data": quarters() }] }));
    assert_eq!(count(&scatter.svg, "<circle cx="), 4, "{}", scatter.svg);

    let area = svg(json!({ "type": "area", "series": [{ "data": quarters() }] }));
    assert!(area.svg.contains("fill-opacity=\"0.3\""), "{}", area.svg);

    let pie = svg(json!({
        "type": "pie", "labels": true,
        "series": [{ "data": [["A", 1], ["B", 1], ["C", 2]] }]
    }));
    // Three slices, the first three colours of the palette; the legend
    // carries each share, and the slices big enough carry their own.
    for fill in [FIRST, SECOND, "#e15759"] {
        assert!(
            pie.svg.contains(&format!("fill=\"{fill}\"")),
            "{fill}: {}",
            pie.svg
        );
    }
    assert_eq!(
        count(&pie.svg, " A 217 217 0 "),
        3,
        "three arcs of the same radius: {}",
        pie.svg
    );
    let text = texts(&pie.svg);
    for expected in ["A (25%)", "B (25%)", "C (50%)", "25%", "50%"] {
        assert!(text.contains(&expected.to_owned()), "{expected}: {text:?}");
    }
}

// Series, axes, labels, stacking and the legend follow the specification.
#[test]
fn the_frame_follows_the_specification() {
    let two_series = json!([
        { "name": "Revenue", "data": [["Q1", 1], ["Q2", 2]] },
        { "name": "Costs", "data": [["Q1", 3], ["Q3", 4]] }
    ]);

    let grouped = svg(json!({
        "type": "bar",
        "y_axis": { "title": "EUR millions" }, "x_axis": { "title": "Quarter" },
        "series": two_series
    }));
    let text = texts(&grouped.svg);
    for expected in [
        "Revenue",
        "Costs",
        "EUR millions",
        "Quarter",
        "Q1",
        "Q2",
        "Q3",
    ] {
        assert!(text.contains(&expected.to_owned()), "{expected}: {text:?}");
    }
    // The second series has no value for Q2, so it has two bars.
    assert_eq!(bars(&grouped.svg, FIRST).len(), 2, "{}", grouped.svg);
    assert_eq!(bars(&grouped.svg, SECOND).len(), 2, "{}", grouped.svg);

    // Stacked bars fill the band from its left edge; grouped ones share it.
    let stacked = svg(json!({ "type": "bar", "stacked": true, "series": two_series }));
    let (stacked_x, grouped_x) = (
        bars(&stacked.svg, FIRST)[0].0,
        bars(&grouped.svg, FIRST)[0].0,
    );
    assert!(
        stacked_x < grouped_x,
        "a stacked bar starts at the band's edge: {stacked_x} vs {grouped_x}"
    );
    let tallest = |svg: &str| bars(svg, FIRST).iter().map(|bar| bar.3).fold(0.0, f64::max);
    assert!(
        tallest(&stacked.svg) > tallest(&grouped.svg),
        "a stack of 1 and 3 is taller than either bar alone"
    );

    // A legend on the bottom sits lower than one on the right, or there is none.
    let bottom = svg(json!({ "type": "line", "legend": "bottom", "series": two_series }));
    assert!(text_y(&bottom.svg, "Costs") > text_y(&grouped.svg, "Costs"));
    let none = svg(json!({ "type": "line", "legend": false, "series": two_series }));
    assert!(
        !texts(&none.svg).contains(&"Revenue".to_owned()),
        "{}",
        none.svg
    );

    // Values are written on the bars when asked for, and zero is marked
    // between the positive and the negative bar.
    let labelled = svg(
        json!({ "type": "bar", "labels": true, "series": [{ "data": [["A", 2.5], ["B", -1]] }] }),
    );
    let text = texts(&labelled.svg);
    assert!(
        text.contains(&"2.5".to_owned()) && text.contains(&"-1".to_owned()),
        "{text:?}"
    );
    assert!(
        labelled.svg.contains("stroke=\"#6b7280\""),
        "{}",
        labelled.svg
    );

    // Numbers on `x` give a linear axis with round ticks.
    let numeric = svg(json!({ "type": "scatter", "series": [{ "data": [[0.2, 1], [0.7, 2]] }] }));
    let text = texts(&numeric.svg);
    for tick in ["0.2", "0.4", "0.6", "1", "1.2", "1.4", "1.6", "1.8", "2"] {
        assert!(text.contains(&tick.to_owned()), "{tick}: {text:?}");
    }
    // The axis covers the data; it does not start at zero.
    assert!(!text.contains(&"0.25".to_owned()), "{text:?}");

    // Long category labels turn diagonally and thin out; short ones stay level.
    let long = (0..20)
        .map(|index| json!([format!("category number {index} with a long name"), index]))
        .collect::<Vec<_>>();
    let rotated = svg(json!({ "type": "bar", "width": 500, "series": [{ "data": long }] }));
    assert!(rotated.svg.contains("rotate(-45 "), "{}", rotated.svg);
    assert!(
        texts(&rotated.svg).iter().any(|text| text.ends_with('…')),
        "labels are cut: {:?}",
        texts(&rotated.svg)
    );
    let short = svg(json!({ "type": "bar", "series": [{ "data": quarters() }] }));
    assert!(!short.svg.contains("rotate("), "{}", short.svg);

    // A series may choose its own colour, and the palette may be replaced.
    let coloured = svg(
        json!({ "type": "line", "palette": ["#123456"], "series": [{ "color": "#abcdef", "data": quarters() }] }),
    );
    assert!(
        coloured.svg.contains("stroke=\"#abcdef\""),
        "{}",
        coloured.svg
    );
}

// Labels are text, not markup: a title with angle brackets stays a title.
#[test]
fn text_is_escaped() {
    let chart = svg(json!({
        "type": "bar",
        "title": "<b>bold</b> & \"quoted\" 'single' \u{1} done",
        "series": [{ "name": "A & B", "data": [["<x>", 1], ["y&z", 2]] }, { "data": [["<x>", 1]] }]
    }));
    let document = roxmltree::Document::parse(&chart.svg).expect("well-formed SVG");
    let title = document
        .descendants()
        .find(|node| node.has_tag_name("title"))
        .unwrap()
        .text()
        .unwrap();
    assert_eq!(title, "<b>bold</b> & \"quoted\" 'single' \u{FFFD} done");
    assert!(
        !document.descendants().any(|node| node.has_tag_name("b")),
        "no injected element"
    );
    let text = texts(&chart.svg);
    assert!(
        text.contains(&"<x>".to_owned())
            && text.contains(&"y&z".to_owned())
            && text.contains(&"A & B".to_owned()),
        "{text:?}"
    );
}

// The PNG is the SVG rasterised with the bundled fonts: the right size, with
// ink where the text and the marks are, and the same bytes every time.
#[test]
fn png_is_the_svg_rasterised_with_the_bundled_fonts() {
    let input = |png: Option<PngOptions>, background: Option<&str>| {
        let mut value = json!({
            "type": "bar", "title": "Revenue by quarter", "labels": true,
            "series": [{ "name": "Revenue", "data": quarters() }]
        });
        if let Some(background) = background {
            value["background"] = background.into();
        }
        ChartInput {
            chart: spec(value),
            png,
        }
    };
    let chart = chart::render(&input(Some(PngOptions::default()), None), &Limits::DEFAULT).unwrap();
    let png = chart.png.as_ref().unwrap();
    assert_eq!((png.width, png.height), (800, 480));
    let image = support::rgba(&png.bytes);
    // White background, and far more ink than a chart without its text
    // would have: the title, ticks, labels, legend and bars.
    assert_eq!(image.get_pixel(0, 0).0, [255, 255, 255, 255]);
    let ink = support::ink(&image);
    assert!(ink > 4_000, "ink: {ink}");
    assert_eq!(
        png.bytes,
        chart::render(&input(Some(PngOptions::default()), None), &Limits::DEFAULT)
            .unwrap()
            .png
            .unwrap()
            .bytes
    );
    // The title really is drawn: its line has dark pixels of its own.
    let title_ink: usize = (16..36)
        .map(|y| {
            (0..800)
                .filter(|x| image.get_pixel(*x, y).0[0] < 128)
                .count()
        })
        .sum();
    assert!(title_ink > 300, "title ink: {title_ink}");

    // A requested width scales the whole drawing.
    let chart = chart::render(
        &input(
            Some(PngOptions {
                width: Some(400),
                height: None,
            }),
            None,
        ),
        &Limits::DEFAULT,
    )
    .unwrap();
    let png = chart.png.unwrap();
    assert_eq!((png.width, png.height), (400, 240));

    // A transparent background keeps its alpha channel.
    let chart = chart::render(
        &input(Some(PngOptions::default()), Some("transparent")),
        &Limits::DEFAULT,
    )
    .unwrap();
    assert_eq!(
        support::rgba(&chart.png.unwrap().bytes).get_pixel(0, 0).0[3],
        0
    );
}

// What cannot be drawn is refused with the series and the point it is in.
#[test]
fn refuses_what_cannot_be_drawn() {
    let refused =
        |value: serde_json::Value| chart::render_svg(&spec(value), &Limits::DEFAULT).unwrap_err();
    assert_eq!(
        refused(json!({ "type": "bar", "series": [] })),
        ChartError::Problem(ChartProblem::NoSeries)
    );
    assert_eq!(
        refused(json!({ "type": "line", "series": [{ "data": [] }] })),
        ChartError::Problem(ChartProblem::EmptySeries { series: 1 })
    );
    assert!(matches!(
        refused(
            json!({ "type": "pie", "series": [{ "data": [["A", 1]] }, { "data": [["B", 1]] }] })
        ),
        ChartError::Problem(ChartProblem::PieSeriesCount { count: 2 })
    ));
    assert_eq!(
        refused(json!({ "type": "pie", "series": [{ "data": [["A", 0], ["B", 0]] }] })),
        ChartError::Problem(ChartProblem::EmptyPie)
    );
    assert!(matches!(
        refused(json!({ "type": "bar", "width": 32, "series": [{ "data": quarters() }] })),
        ChartError::Problem(ChartProblem::TooSmall {
            width: 32,
            height: 480,
            min: 64
        })
    ));

    let rows = Limits {
        max_rows: 3,
        ..Limits::DEFAULT
    };
    assert_eq!(
        chart::render_svg(
            &spec(json!({ "type": "bar", "series": [{ "data": quarters() }] })),
            &rows
        )
        .unwrap_err(),
        ChartError::Limit(LimitError::Rows {
            limit: 3,
            actual: 4
        })
    );
    assert_eq!(
        chart::render_svg(
            &spec(json!({ "type": "bar", "width": 8000, "series": [{ "data": quarters() }] })),
            &Limits::DEFAULT
        )
        .unwrap_err(),
        ChartError::Limit(LimitError::ImageWidth {
            limit: 4096,
            actual: 8000
        })
    );
    // The limit applies to the finished SVG, whose size is known in full.
    let full = chart::render_svg(
        &spec(json!({ "type": "bar", "series": [{ "data": quarters() }] })),
        &Limits::DEFAULT,
    )
    .unwrap();
    let bytes = Limits {
        max_output_bytes: 500,
        ..Limits::DEFAULT
    };
    assert_eq!(
        chart::render_svg(
            &spec(json!({ "type": "bar", "series": [{ "data": quarters() }] })),
            &bytes
        )
        .unwrap_err(),
        ChartError::Limit(LimitError::OutputBytes {
            limit: 500,
            actual: Some(full.svg.len())
        })
    );
    // A PNG larger than the image limits is refused by the rasteriser.
    let input = ChartInput {
        chart: spec(json!({ "type": "bar", "series": [{ "data": quarters() }] })),
        png: Some(PngOptions {
            width: Some(8000),
            height: None,
        }),
    };
    assert_eq!(
        chart::render(&input, &Limits::DEFAULT).unwrap_err(),
        ChartError::Svg(opencompany_render::svg::SvgError::Limit(
            LimitError::ImageWidth {
                limit: 4096,
                actual: 8000
            }
        ))
    );
}

// The Rust types describe the same chart as the JSON.
#[test]
fn the_types_match_the_wire_form() {
    let chart = chart::render_svg(
        &ChartSpec {
            kind: ChartKind::Line,
            title: Some("Signups".into()),
            legend: Legend::NONE,
            series: vec![Series {
                name: None,
                color: None,
                data: vec![
                    Point {
                        x: X::Number(1.0),
                        y: 3.0,
                    },
                    Point {
                        x: X::Number(2.0),
                        y: 5.0,
                    },
                ],
            }],
            ..ChartSpec::default()
        },
        &Limits::DEFAULT,
    )
    .unwrap();
    assert!(texts(&chart.svg).contains(&"Signups".to_owned()));
    assert!(!texts(&chart.svg).contains(&"Series 1".to_owned()));
    let same = svg(
        json!({ "type": "line", "title": "Signups", "legend": false, "series": [{ "data": [[1, 3], {"x": 2, "y": 5}] }] }),
    );
    assert_eq!(chart.svg, same.svg);
}

// Writes a PNG of one chart of each kind for a person to look at. Ignored by
// default: `RENDER_PREVIEW_DIR=... cargo test -p opencompany-render --test chart -- --ignored preview`.
#[test]
#[ignore = "writes files for a visual check; set RENDER_PREVIEW_DIR"]
fn preview() {
    let directory = std::env::var_os("RENDER_PREVIEW_DIR").expect("RENDER_PREVIEW_DIR");
    let charts = [
        (
            "bar",
            json!({ "type": "bar", "title": "Revenue by quarter", "subtitle": "EUR millions", "y_axis": { "title": "EUR millions" }, "labels": true, "series": [{ "name": "Revenue", "data": quarters() }, { "name": "Costs", "data": [["Q1", 8], ["Q2", 7.5], ["Q3", 6], ["Q4", 9]] }] }),
        ),
        (
            "stacked",
            json!({ "type": "bar", "title": "Stacked with a negative value", "stacked": true, "labels": true, "series": [{ "name": "Planned", "data": [["A", 5], ["B", -2], ["C", 3]] }, { "name": "Actual", "data": [["A", 3], ["B", 4], ["C", -1]] }] }),
        ),
        (
            "long-labels",
            json!({ "type": "bar", "title": "Twenty long category names", "width": 600, "series": [{ "name": "Count", "data": (0..20).map(|index| json!([format!("category number {index} with a long name"), (index * 37 % 11) as f64 + 0.5])).collect::<Vec<_>>() }] }),
        ),
        (
            "line",
            json!({ "type": "line", "title": "Signups per day", "labels": true, "series": [{ "name": "Web", "data": [[1, 3], [2, 5], [3, 4], [4, 8], [5, 6]] }, { "name": "Mobile", "data": [[1, 1], [2, 2], [3, 4.5], [4, 4], [5, 9]] }] }),
        ),
        (
            "gap",
            json!({ "type": "line", "title": "A missing value breaks the line", "series": [{ "name": "Web", "data": [["Mon", 3], ["Tue", 5], ["Thu", 4], ["Fri", 8]] }, { "name": "Mobile", "data": [["Mon", 1], ["Wed", 2], ["Thu", 4.5], ["Fri", 9]] }] }),
        ),
        (
            "area",
            json!({ "type": "area", "title": "Area, stacked", "stacked": true, "legend": "bottom", "series": [{ "name": "A", "data": [[1, 3], [2, 5], [3, 4], [4, 8], [5, 6]] }, { "name": "B", "data": [[1, 1], [2, 2], [3, 4.5], [4, 4], [5, 9]] }] }),
        ),
        (
            "pie",
            json!({ "type": "pie", "title": "Market share", "labels": true, "series": [{ "data": [["Acme", 31], ["Globex", 24], ["Initech", 17], ["Umbrella", 12], ["Stark", 9], ["Wayne", 7]] }] }),
        ),
        (
            "scatter",
            json!({ "type": "scatter", "title": "Price against rating", "x_axis": { "title": "Price" }, "y_axis": { "title": "Rating" }, "series": [{ "name": "Books", "data": [[10, 3.2], [12, 4.1], [15, 4.5], [19, 4.2], [22, 4.8], [30, 4.6]] }, { "name": "Games", "data": [[20, 3.9], [25, 4.4], [35, 4.1], [45, 4.7], [60, 4.9]] }] }),
        ),
        (
            "extremes",
            json!({ "type": "bar", "title": "A tiny value, a huge one and a negative one", "series": [{ "data": [["small", 1500], ["large", 2500000], ["tiny", 0.004], ["negative", -800000]] }] }),
        ),
        (
            "tiny",
            json!({ "type": "line", "title": "A very small chart", "width": 200, "height": 120, "series": [{ "data": [[1, 1], [2, 4], [3, 2], [4, 5]] }] }),
        ),
    ];
    for (name, value) in charts {
        let chart = chart::render(
            &ChartInput {
                chart: spec(value),
                png: Some(PngOptions {
                    width: Some(1600),
                    height: None,
                }),
            },
            &Limits::DEFAULT,
        )
        .unwrap_or_else(|error| panic!("{name}: {error}"));
        let path = std::path::Path::new(&directory).join(format!("{name}.png"));
        std::fs::write(&path, chart.png.unwrap().bytes).unwrap();
    }
}
