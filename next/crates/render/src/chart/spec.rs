//! The chart specification: a small declarative description of one chart.
//!
//! This is OpenCompany's own spec rather than a Vega-Lite subset. No
//! maintained pure-Rust renderer for Vega-Lite exists, and the parts of
//! Vega-Lite an agent needs for a finished chart (mark type, series, axis
//! titles, stacking, legend) fit in a dozen fields. Everything has a default,
//! so the smallest chart is a type and one series.
//!
//! ```json
//! {
//!   "type": "bar",
//!   "title": "Revenue by quarter",
//!   "series": [{ "name": "Revenue", "data": [["Q1", 12.5], ["Q2", 15], ["Q3", 9.75]] }],
//!   "y_axis": { "title": "EUR millions" }
//! }
//! ```
//!
//! A point is `[x, y]`. For `bar` and `pie`, and for any chart whose `x`
//! values are strings, `x` is a category label; otherwise `x` is a number on
//! a linear axis. `pie` takes exactly one series, where `x` labels the slice.

use serde::{Deserialize, Serialize};

use super::ChartError;
use crate::colour::Colour;
use crate::limits::Limits;
use crate::xml::MAX_PLAIN;

/// The smallest chart, in pixels on each side.
pub const MIN_SIDE: u32 = 64;
/// Default chart width in pixels.
pub const DEFAULT_WIDTH: u32 = 800;
/// Default chart height in pixels.
pub const DEFAULT_HEIGHT: u32 = 480;

/// The default categorical palette: Tableau 10. Neutral, printable in grey,
/// and distinguishable for the common kinds of colour-vision deficiency.
pub const PALETTE: [Colour; 10] = [
    Colour::rgb(0x4e, 0x79, 0xa7),
    Colour::rgb(0xf2, 0x8e, 0x2b),
    Colour::rgb(0xe1, 0x57, 0x59),
    Colour::rgb(0x76, 0xb7, 0xb2),
    Colour::rgb(0x59, 0xa1, 0x4f),
    Colour::rgb(0xed, 0xc9, 0x48),
    Colour::rgb(0xb0, 0x7a, 0xa1),
    Colour::rgb(0xff, 0x9d, 0xa7),
    Colour::rgb(0x9c, 0x75, 0x5f),
    Colour::rgb(0xba, 0xb0, 0xac),
];

/// What the marks of the chart look like.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChartKind {
    /// Bars rising from zero, grouped or stacked per category.
    Bar,
    /// A line per series through its points.
    Line,
    /// A filled area per series between the line and zero.
    Area,
    /// Slices of one whole.
    Pie,
    /// A dot per point, nothing drawn between them.
    Scatter,
}

/// One chart, as the caller describes it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChartSpec {
    /// Kind of mark.
    #[serde(rename = "type")]
    pub kind: ChartKind,
    /// Title above the chart.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// Line under the title.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subtitle: Option<String>,
    /// Width in pixels.
    #[serde(default = "default_width")]
    pub width: u32,
    /// Height in pixels.
    #[serde(default = "default_height")]
    pub height: u32,
    /// The data. One series for a pie chart, any number otherwise.
    pub series: Vec<Series>,
    /// Settings for the horizontal axis.
    #[serde(default)]
    pub x_axis: Axis,
    /// Settings for the vertical axis.
    #[serde(default)]
    pub y_axis: Axis,
    /// `true` places the legend automatically, `false` removes it, and
    /// `"right"` or `"bottom"` places it there.
    #[serde(default)]
    pub legend: Legend,
    /// Stack the series of a bar or area chart. Ignored elsewhere.
    #[serde(default)]
    pub stacked: bool,
    /// Write the value on each bar or point, and the share on each pie slice.
    #[serde(default)]
    pub labels: bool,
    /// Background colour, `"transparent"` or a default white.
    #[serde(default)]
    pub background: Background,
    /// Colours for the series, used in order and then reused.
    #[serde(default)]
    pub palette: Vec<Colour>,
}

impl Default for ChartSpec {
    fn default() -> Self {
        Self {
            kind: ChartKind::Bar,
            title: None,
            subtitle: None,
            width: DEFAULT_WIDTH,
            height: DEFAULT_HEIGHT,
            series: Vec::new(),
            x_axis: Axis::default(),
            y_axis: Axis::default(),
            legend: Legend::AUTO,
            stacked: false,
            labels: false,
            background: Background::default(),
            palette: Vec::new(),
        }
    }
}

/// One named set of points.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Series {
    /// Name shown in the legend. Missing names become `Series 1`, `Series 2`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Colour of the series. Missing colours come from the palette.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<Colour>,
    /// The points, in drawing order.
    pub data: Vec<Point>,
}

/// One data point, written as `[x, y]` or `{"x": ..., "y": ...}`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Point {
    /// Category label, or position on the linear axis.
    #[serde(default)]
    pub x: X,
    /// The value.
    pub y: f64,
}

/// Where a point sits horizontally.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(untagged)]
pub enum X {
    /// A category. Any chart with a category `x` gets a categorical axis.
    Category(String),
    /// A number.
    Number(f64),
}

impl<'de> Deserialize<'de> for X {
    /// Preserve the category/number distinction when arbitrary precision is
    /// enabled and JSON decimals are represented as a map by the deserializer.
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        match serde_json::Value::deserialize(deserializer)? {
            serde_json::Value::String(label) => Ok(Self::Category(label)),
            serde_json::Value::Number(number) => number
                .as_f64()
                .map(Self::Number)
                .ok_or_else(|| serde::de::Error::custom("x must fit a finite number")),
            _ => Err(serde::de::Error::custom(
                "x must be a category string or a number",
            )),
        }
    }
}

impl Default for X {
    fn default() -> Self {
        Self::Category(String::new())
    }
}

/// Settings of one axis.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Axis {
    /// Caption under or beside the axis.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
}

/// Whether and where a chart shows its legend.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Legend {
    /// `true` shows the legend when there is something to explain, `false`
    /// never does.
    Flag(bool),
    /// Always show it at this place.
    Place(Placement),
}

impl Default for Legend {
    fn default() -> Self {
        Self::AUTO
    }
}

/// A place for the legend.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Placement {
    /// Right of the plot.
    Right,
    /// Under the plot.
    Bottom,
}

impl Legend {
    /// The automatic setting: a legend when it explains something.
    pub const AUTO: Self = Self::Flag(true);
    /// No legend.
    pub const NONE: Self = Self::Flag(false);

    /// The place to put the legend, if it is shown at all.
    pub(crate) fn placement(self, needed: bool) -> Option<Placement> {
        match self {
            Self::Flag(false) => None,
            Self::Flag(true) if !needed => None,
            Self::Flag(true) => Some(Placement::Right),
            Self::Place(place) => Some(place),
        }
    }
}

/// What shows behind the marks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Background {
    /// A flat colour.
    Colour(Colour),
    /// Nothing; the PNG keeps its alpha channel there.
    Transparent,
}

impl Default for Background {
    fn default() -> Self {
        Self::Colour(Colour::rgb(0xff, 0xff, 0xff))
    }
}

impl Serialize for Background {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Colour(colour) => colour.serialize(serializer),
            Self::Transparent => serializer.serialize_str("transparent"),
        }
    }
}

impl<'de> Deserialize<'de> for Background {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Visitor;

        impl serde::de::Visitor<'_> for Visitor {
            type Value = Background;

            fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                formatter.write_str("a colour as #rrggbb, or \"transparent\"")
            }

            fn visit_str<E: serde::de::Error>(self, value: &str) -> Result<Self::Value, E> {
                if value.eq_ignore_ascii_case("transparent") {
                    Ok(Background::Transparent)
                } else {
                    Colour::parse(value)
                        .map(Background::Colour)
                        .map_err(E::custom)
                }
            }
        }

        deserializer.deserialize_str(Visitor)
    }
}

fn default_width() -> u32 {
    DEFAULT_WIDTH
}

fn default_height() -> u32 {
    DEFAULT_HEIGHT
}

/// A chart that passed validation, with every value ready to plot.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Chart {
    /// Kind of mark.
    pub kind: ChartKind,
    /// Title above the chart.
    pub title: Option<String>,
    /// Line under the title.
    pub subtitle: Option<String>,
    /// Width in pixels.
    pub width: f64,
    /// Height in pixels.
    pub height: f64,
    /// The series, named and coloured.
    pub series: Vec<SeriesData>,
    /// Caption of the horizontal axis.
    pub x_title: Option<String>,
    /// Caption of the vertical axis.
    pub y_title: Option<String>,
    /// Background.
    pub background: Background,
    /// Where the legend goes, when there is one.
    pub legend: Option<Placement>,
    /// Stack the bars or areas of the categories.
    pub stacked: bool,
    /// Write values on the marks.
    pub labels: bool,
    /// Colours for pie slices.
    pub palette: Vec<Colour>,
}

/// One series of a validated chart.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct SeriesData {
    /// Legend name, never empty.
    pub name: String,
    /// Colour of the marks.
    pub color: Colour,
    /// The points.
    pub points: Vec<(X, f64)>,
}

/// Something in a chart specification that cannot be drawn.
#[derive(Debug, Clone, PartialEq, Serialize, thiserror::Error)]
#[serde(tag = "problem", rename_all = "snake_case")]
pub enum ChartProblem {
    /// There is no data at all.
    #[error("a chart needs at least one series")]
    NoSeries,
    /// A series without points has nothing to place on an axis.
    #[error("series {series} has no points")]
    EmptySeries {
        /// Index of the series, counting from 1.
        series: usize,
    },
    /// A value that is not a finite number within the plain range.
    #[error(
        "series {series}, point {point}: {value} cannot be plotted; values must be finite numbers within ±1e15"
    )]
    Unplottable {
        /// Index of the series, counting from 1.
        series: usize,
        /// Index of the point, counting from 1.
        point: usize,
        /// The value.
        value: f64,
    },
    /// Pie charts take one series.
    #[error("a pie chart takes exactly one series; this one has {count}")]
    PieSeriesCount {
        /// How many series there are.
        count: usize,
    },
    /// Pie slices cannot be negative.
    #[error("series {series}, point {point}: a pie chart cannot show the negative value {value}")]
    NegativeSlice {
        /// Index of the series, counting from 1.
        series: usize,
        /// Index of the point, counting from 1.
        point: usize,
        /// The value.
        value: f64,
    },
    /// Every slice is zero, so there are no shares to draw.
    #[error("a pie chart needs a positive total; every value is zero")]
    EmptyPie,
    /// Less than [`MIN_SIDE`] pixels on a side.
    #[error("{width}x{height} pixels is too small; a chart is at least {min} pixels on each side")]
    TooSmall {
        /// Width as given.
        width: u32,
        /// Height as given.
        height: u32,
        /// The minimum.
        min: u32,
    },
}

/// Check a specification against the rules above and the limits, and fill in
/// the defaults.
pub(crate) fn validate(spec: &ChartSpec, limits: &Limits) -> Result<Chart, ChartError> {
    let problem = |problem: ChartProblem| -> Result<Chart, ChartError> { Err(problem.into()) };
    if spec.width < MIN_SIDE || spec.height < MIN_SIDE {
        return problem(ChartProblem::TooSmall {
            width: spec.width,
            height: spec.height,
            min: MIN_SIDE,
        });
    }
    limits.check_image(spec.width, spec.height)?;
    if spec.series.is_empty() {
        return problem(ChartProblem::NoSeries);
    }
    if spec.kind == ChartKind::Pie && spec.series.len() != 1 {
        return problem(ChartProblem::PieSeriesCount {
            count: spec.series.len(),
        });
    }
    limits.check_rows(spec.series.iter().map(|series| series.data.len()).sum())?;

    let palette: Vec<Colour> = if spec.palette.is_empty() {
        PALETTE.to_vec()
    } else {
        spec.palette.clone()
    };
    let mut series = Vec::with_capacity(spec.series.len());
    for (index, input) in spec.series.iter().enumerate() {
        if input.data.is_empty() {
            return problem(ChartProblem::EmptySeries { series: index + 1 });
        }
        let mut points = Vec::with_capacity(input.data.len());
        for (position, point) in input.data.iter().enumerate() {
            if let X::Number(x) = point.x {
                check_value(x, index, position)?;
            }
            check_value(point.y, index, position)?;
            if spec.kind == ChartKind::Pie && point.y < 0.0 {
                return problem(ChartProblem::NegativeSlice {
                    series: index + 1,
                    point: position + 1,
                    value: point.y,
                });
            }
            points.push((point.x.clone(), point.y));
        }
        series.push(SeriesData {
            name: input
                .name
                .clone()
                .unwrap_or_else(|| format!("Series {}", index + 1)),
            color: input.color.unwrap_or(palette[index % palette.len()]),
            points,
        });
    }
    // The pie checks above make the first series exist and hold a value.
    if spec.kind == ChartKind::Pie && series[0].points.iter().all(|(_, value)| *value == 0.0) {
        return problem(ChartProblem::EmptyPie);
    }

    let legend_needed = series.len() > 1 || spec.kind == ChartKind::Pie;
    Ok(Chart {
        kind: spec.kind,
        title: spec.title.clone(),
        subtitle: spec.subtitle.clone(),
        width: f64::from(spec.width),
        height: f64::from(spec.height),
        series,
        x_title: spec.x_axis.title.clone(),
        y_title: spec.y_axis.title.clone(),
        background: spec.background,
        legend: spec.legend.placement(legend_needed),
        stacked: spec.stacked && matches!(spec.kind, ChartKind::Bar | ChartKind::Area),
        labels: spec.labels,
        palette,
    })
}

fn check_value(value: f64, series: usize, point: usize) -> Result<(), ChartError> {
    if !value.is_finite() || value.abs() > MAX_PLAIN {
        return Err(ChartProblem::Unplottable {
            series: series + 1,
            point: point + 1,
            value,
        }
        .into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec(kind: ChartKind, data: Vec<Point>) -> ChartSpec {
        ChartSpec {
            kind,
            series: vec![Series {
                name: None,
                color: None,
                data,
            }],
            ..ChartSpec::default()
        }
    }

    fn point(x: &str, y: f64) -> Point {
        Point {
            x: X::Category(x.to_owned()),
            y,
        }
    }

    // The wire form is what agents write. It must stay short: a point is a
    // pair, a legend is a word, and unknown fields are an error rather than
    // silently ignored.
    #[test]
    fn reads_the_documented_json_shapes() {
        let spec: ChartSpec = serde_json::from_str(
            r#"{
              "type": "line",
              "title": "Signups",
              "series": [
                {"name": "Web", "data": [[1, 3], [2, 5], {"x": 3, "y": 4}]}
              ],
              "legend": "bottom",
              "background": "transparent"
            }"#,
        )
        .unwrap();
        assert_eq!(
            spec.series[0].data,
            [
                Point {
                    x: X::Number(1.0),
                    y: 3.0
                },
                Point {
                    x: X::Number(2.0),
                    y: 5.0
                },
                Point {
                    x: X::Number(3.0),
                    y: 4.0
                },
            ]
        );
        assert_eq!(spec.legend, Legend::Place(Placement::Bottom));
        assert_eq!(spec.background, Background::Transparent);
        assert_eq!((spec.width, spec.height), (DEFAULT_WIDTH, DEFAULT_HEIGHT));

        let spec: ChartSpec = serde_json::from_str(
            r#"{"type": "pie", "series": [{"data": [["A", 1], ["B", 2]]}], "legend": false}"#,
        )
        .unwrap();
        assert_eq!(spec.legend, Legend::NONE);
        assert_eq!(spec.background, Background::default());
        // A `"#` inside would end the raw string, hence the hashes.
        let unknown_field = r##"{"type": "bar", "series": [], "colour": "#fff"}"##;
        assert!(serde_json::from_str::<ChartSpec>(unknown_field).is_err());
        assert!(serde_json::from_str::<ChartSpec>(r#"{"series": []}"#).is_err());
    }

    /// The problem for which a chart was refused.
    fn rejected(spec: &ChartSpec) -> ChartProblem {
        match validate(spec, &Limits::DEFAULT) {
            Err(ChartError::Problem(problem)) => problem,
            Err(_) => panic!("a chart of this size must be refused for what it says, not a limit"),
            Ok(_) => panic!("the chart must be refused"),
        }
    }

    // Validation is where an agent learns what is wrong with a chart. Each
    // rejection names the series and point so the fix is mechanical.
    #[test]
    fn validation_names_the_offending_series_and_point() {
        assert_eq!(rejected(&ChartSpec::default()), ChartProblem::NoSeries);
        assert_eq!(
            rejected(&spec(ChartKind::Bar, vec![])),
            ChartProblem::EmptySeries { series: 1 }
        );
        let nan = Point {
            x: X::default(),
            y: f64::NAN,
        };
        assert!(matches!(
            rejected(&spec(ChartKind::Line, vec![point("a", 1.0), nan])),
            ChartProblem::Unplottable {
                series: 1,
                point: 2,
                ..
            }
        ));
        assert_eq!(
            rejected(&spec(
                ChartKind::Pie,
                vec![point("a", 1.0), point("b", -1.0)]
            )),
            ChartProblem::NegativeSlice {
                series: 1,
                point: 2,
                value: -1.0
            }
        );
        assert_eq!(
            rejected(&spec(ChartKind::Pie, vec![point("a", 0.0)])),
            ChartProblem::EmptyPie
        );
        let mut two = spec(ChartKind::Pie, vec![point("a", 1.0)]);
        two.series.push(two.series[0].clone());
        assert_eq!(rejected(&two), ChartProblem::PieSeriesCount { count: 2 });
        let mut tiny = spec(ChartKind::Bar, vec![point("a", 1.0)]);
        tiny.height = 10;
        assert_eq!(
            rejected(&tiny),
            ChartProblem::TooSmall {
                width: DEFAULT_WIDTH,
                height: 10,
                min: MIN_SIDE
            }
        );
    }

    // Series without names or colours still come out named and coloured, in
    // palette order, reusing the palette when it runs out.
    #[test]
    fn validation_fills_names_and_colours() {
        let mut input = ChartSpec {
            kind: ChartKind::Line,
            ..ChartSpec::default()
        };
        for _ in 0..12 {
            input.series.push(Series {
                name: None,
                color: None,
                data: vec![point("a", 1.0)],
            });
        }
        let chart = validate(&input, &Limits::DEFAULT).unwrap();
        assert_eq!(chart.series[0].name, "Series 1");
        assert_eq!(chart.series[11].color, PALETTE[1]);
        assert_eq!(chart.series[3].color, PALETTE[3]);
    }
}
