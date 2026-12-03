//! Charts: SVG from a small declarative specification, and PNG through `resvg`.
//!
//! A chart is described by a [`ChartSpec`] and drawn as SVG with the bundled
//! font. The same markup becomes a PNG when a [`PngOptions`] is given. The
//! JSON shape is documented on [`ChartSpec`]; in short:
//!
//! ```json
//! {
//!   "type": "bar",
//!   "title": "Revenue by quarter",
//!   "series": [{ "name": "Revenue", "data": [["Q1", 12.5], ["Q2", 15]] }],
//!   "y_axis": { "title": "EUR millions" }
//! }
//! ```
//!
//! ```
//! use opencompany_render::Limits;
//! use opencompany_render::chart::{ChartError, ChartKind, ChartSpec, Point, Series, X, render_svg};
//!
//! let chart = ChartSpec {
//!     kind: ChartKind::Bar,
//!     title: Some("Revenue by quarter".into()),
//!     series: vec![Series {
//!         name: Some("Revenue".into()),
//!         color: None,
//!         data: vec![
//!             Point { x: X::Category("Q1".into()), y: 12.5 },
//!             Point { x: X::Category("Q2".into()), y: 15.0 },
//!         ],
//!     }],
//!     ..ChartSpec::default()
//! };
//! let chart = render_svg(&chart, &Limits::default())?;
//! assert_eq!((chart.width, chart.height), (800, 480));
//! assert!(chart.svg.starts_with("<svg xmlns=\"http://www.w3.org/2000/svg\""));
//! assert!(chart.svg.contains("Revenue by quarter"));
//! # Ok::<(), ChartError>(())
//! ```

mod canvas;
mod layout;
mod scale;
mod spec;
mod text;

use serde::{Deserialize, Serialize};

use crate::limits::{LimitError, Limits};
use crate::svg::{Png, PngOptions, SvgError};

pub use spec::{
    Axis, Background, ChartKind, ChartProblem, ChartSpec, DEFAULT_HEIGHT, DEFAULT_WIDTH, Legend,
    MIN_SIDE, PALETTE, Placement, Point, Series, X,
};

/// One chart to render.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChartInput {
    /// The chart.
    pub chart: ChartSpec,
    /// Produce a PNG as well, at this size. `None` produces the SVG alone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub png: Option<PngOptions>,
}

/// A rendered chart.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Chart {
    /// The SVG markup. It comes back also when a PNG was requested, because
    /// the vector form stays sharp at any size.
    pub svg: String,
    /// Width of the SVG in pixels.
    pub width: u32,
    /// Height of the SVG in pixels.
    pub height: u32,
    /// The PNG, when one was requested.
    pub png: Option<Png>,
}

/// Why a chart could not be rendered.
#[derive(Debug, PartialEq, thiserror::Error)]
pub enum ChartError {
    /// The specification describes something that cannot be drawn.
    #[error(transparent)]
    Problem(#[from] ChartProblem),
    /// A limit was exceeded.
    #[error(transparent)]
    Limit(#[from] LimitError),
    /// The PNG could not be produced.
    #[error(transparent)]
    Svg(#[from] SvgError),
}

/// The error as the render child reports it: one key naming what went wrong
/// (`problem`, `limit` or `svg`) and its detail.
impl Serialize for ChartError {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeMap;

        let mut map = serializer.serialize_map(Some(1))?;
        match self {
            Self::Problem(problem) => map.serialize_entry("problem", problem)?,
            Self::Limit(limit) => map.serialize_entry("limit", limit)?,
            Self::Svg(error) => map.serialize_entry("svg", error)?,
        }
        map.end()
    }
}

/// Draw a chart as SVG.
pub fn render_svg(spec: &ChartSpec, limits: &Limits) -> Result<Chart, ChartError> {
    let chart = spec::validate(spec, limits)?;
    let svg = layout::draw(&chart);
    limits.check_output_bytes(svg.len())?;
    Ok(Chart {
        width: spec.width,
        height: spec.height,
        svg,
        png: None,
    })
}

/// Draw a chart as SVG, and as a PNG when the input asks for one.
pub fn render(input: &ChartInput, limits: &Limits) -> Result<Chart, ChartError> {
    let mut chart = render_svg(&input.chart, limits)?;
    if let Some(options) = &input.png {
        let fonts = crate::fonts::Fonts::load().map_err(SvgError::Fonts)?;
        chart.png = Some(crate::svg::to_png(&chart.svg, options, limits, &fonts)?);
    }
    Ok(chart)
}
