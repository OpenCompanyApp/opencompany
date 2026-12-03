//! Laying out a validated chart: where every mark goes, and the SVG for it.
//!
//! All charts share one frame: an optional title and subtitle on top, a plot
//! rectangle with round-number grid lines, axis titles, and a legend to the
//! right or below. The rectangle follows from measured label widths, so by
//! construction nothing is clipped or covered.
//!
//! The output is deterministic: the same chart gives the same bytes, because
//! nothing here reads a clock, a map's iteration order or randomness.

use std::collections::HashMap;
use std::f64::consts::{FRAC_1_SQRT_2, PI, TAU};
use std::fmt::Write as _;

use super::canvas::{Anchor, INK, Svg, WHITE, fit, ink_on};
use super::scale::LinearScale;
use super::spec::Chart;
use super::text::Measurer;
use super::{Background, ChartKind, Placement, X};
use crate::colour::Colour;
use crate::xml::{coordinate, one_line, percent, tick, value_label};

/// Space between the image edge and anything drawn.
const PADDING: f64 = 16.0;
const TITLE_SIZE: f64 = 18.0;
const SUBTITLE_SIZE: f64 = 12.0;
const TICK_SIZE: f64 = 11.0;
const AXIS_TITLE_SIZE: f64 = 12.0;
const LEGEND_SIZE: f64 = 12.0;
const LABEL_SIZE: f64 = 11.0;
/// Cap height of the bundled font, as a fraction of the font size.
const CAP: f64 = 0.72;
/// Distance between the baselines of two stacked lines of one size.
const LINE_HEIGHT: f64 = 1.36;
/// Side of a legend swatch.
const SWATCH: f64 = 12.0;
/// Widest category label when labels are turned diagonally.
const MAX_DIAGONAL_LABEL: f64 = 150.0;
/// Narrowest bar that can carry its value.
const LABELLED_BAR: f64 = 28.0;

const FAINT: Colour = Colour::rgb(0x6b, 0x72, 0x80);
const GRID: Colour = Colour::rgb(0xe5, 0xe7, 0xeb);
const AXIS: Colour = Colour::rgb(0x9c, 0xa3, 0xaf);

/// A point placed in the plot: its pixel position and its value.
type Placed = (f64, f64, f64);

/// Draw the chart as SVG markup.
pub(crate) fn draw(chart: &Chart) -> String {
    let mut measurer = Measurer::new();
    let mut svg = Svg::default();
    if let Background::Colour(colour) = chart.background {
        svg.rect(0.0, 0.0, chart.width, chart.height, colour, "");
    }
    let top = draw_titles(chart, &mut svg, &mut measurer);
    match chart.kind {
        ChartKind::Pie => draw_pie(chart, &mut svg, &mut measurer, top),
        _ => draw_axes(chart, &mut svg, &mut measurer, top),
    }
    let label = chart
        .title
        .as_deref()
        .map(one_line)
        .unwrap_or_else(|| "Chart".to_owned());
    svg.finish(chart.width, chart.height, &label)
}

/// Draw the title and subtitle, and return where the plot may start.
fn draw_titles(chart: &Chart, svg: &mut Svg, measurer: &mut Measurer) -> f64 {
    let room = chart.width - 2.0 * PADDING;
    let mut y = PADDING;
    if let Some(title) = &chart.title {
        let title = fit(&one_line(title), room, measurer, TITLE_SIZE, 600);
        svg.text(
            (PADDING, y + CAP * TITLE_SIZE),
            &title,
            (TITLE_SIZE, 600),
            INK,
            Anchor::Start,
            "",
        );
        y += TITLE_SIZE * LINE_HEIGHT + 2.0;
    }
    if let Some(subtitle) = &chart.subtitle {
        let subtitle = fit(&one_line(subtitle), room, measurer, SUBTITLE_SIZE, 400);
        svg.text(
            (PADDING, y + CAP * SUBTITLE_SIZE),
            &subtitle,
            (SUBTITLE_SIZE, 400),
            FAINT,
            Anchor::Start,
            "",
        );
        y += SUBTITLE_SIZE * LINE_HEIGHT;
    }
    y + 6.0
}

/// The legend entries, and how much room the legend needs.
struct Legend {
    place: Placement,
    entries: Vec<(Colour, String)>,
    /// Widest entry text in pixels.
    text_width: f64,
    /// Rows the entries need when laid out along the bottom.
    rows: usize,
}

impl Legend {
    /// Width of a legend on the right.
    fn width(&self) -> f64 {
        SWATCH + 8.0 + self.text_width + 24.0
    }

    /// Height of a legend along the bottom.
    fn height(&self) -> f64 {
        self.rows as f64 * LEGEND_SIZE * LINE_HEIGHT + 8.0
    }

    /// Build the legend for `entries`, or `None` when the chart hides it.
    ///
    /// `flow_width` is the width the entries have to flow along at the
    /// bottom of the plot.
    fn build(
        chart: &Chart,
        entries: Vec<(Colour, String)>,
        measurer: &mut Measurer,
        flow_width: f64,
    ) -> Option<Self> {
        let place = chart.legend?;
        // On the right the legend must leave most of the width to the plot.
        let max_text = match place {
            Placement::Right => (chart.width * 0.3 - SWATCH - 32.0).max(40.0),
            Placement::Bottom => (flow_width - SWATCH - 32.0).max(40.0),
        };
        let entries: Vec<(Colour, String)> = entries
            .into_iter()
            .map(|(colour, text)| {
                let text = fit(&one_line(&text), max_text, measurer, LEGEND_SIZE, 400);
                (colour, text)
            })
            .collect();
        let mut width = |text: &str| measurer.width(text, LEGEND_SIZE, 400);
        let text_width = entries
            .iter()
            .map(|(_, text)| width(text))
            .fold(0.0, f64::max);
        let rows = match place {
            Placement::Right => entries.len(),
            Placement::Bottom => {
                let (mut rows, mut used) = (1usize, 0.0);
                for (_, text) in &entries {
                    // The gap after an entry is not spent at a row's end.
                    let item = SWATCH + 8.0 + width(text);
                    if used > 0.0 && used + 24.0 + item > flow_width {
                        rows += 1;
                        used = 0.0;
                    }
                    used += 24.0 + item;
                }
                rows
            }
        };
        Some(Self {
            place,
            entries,
            text_width,
            rows,
        })
    }

    /// Draw the legend with its top-left corner at (`x`, `y`).
    fn draw(&self, svg: &mut Svg, measurer: &mut Measurer, x: f64, y: f64, flow_width: f64) {
        let (mut cursor_x, mut cursor_y) = (x, y + 4.0);
        for (colour, text) in &self.entries {
            let text_width = measurer.width(text, LEGEND_SIZE, 400);
            let item = SWATCH + 8.0 + text_width;
            let wraps =
                self.place == Placement::Bottom && cursor_x > x && cursor_x + item > x + flow_width;
            if wraps {
                cursor_x = x;
                cursor_y += LEGEND_SIZE * LINE_HEIGHT;
            }
            let baseline = cursor_y + CAP * LEGEND_SIZE;
            svg.rect(
                cursor_x,
                baseline + 1.0 - SWATCH,
                SWATCH,
                SWATCH,
                *colour,
                " rx=\"2\"",
            );
            svg.text(
                (cursor_x + SWATCH + 8.0, baseline),
                text,
                (LEGEND_SIZE, 400),
                INK,
                Anchor::Start,
                "",
            );
            if self.place == Placement::Bottom {
                cursor_x += item + 24.0;
            } else {
                cursor_y += LEGEND_SIZE * LINE_HEIGHT;
            }
        }
    }
}

/// The rectangle the marks are drawn in.
#[derive(Debug, Clone, Copy)]
struct Plot {
    x0: f64,
    y0: f64,
    x1: f64,
    y1: f64,
}

impl Plot {
    fn width(self) -> f64 {
        self.x1 - self.x0
    }

    fn height(self) -> f64 {
        self.y1 - self.y0
    }
}

/// How a point's `x` places it horizontally.
#[derive(Debug)]
enum Horizontal {
    /// One band per category, in order of first appearance.
    Categories { band: f64 },
    /// A linear axis.
    Linear { scale: LinearScale },
}

impl Horizontal {
    /// The pixel of the centre of a category band.
    fn category(&self, plot: Plot, category: usize) -> f64 {
        match self {
            Self::Categories { band } => plot.x0 + (category as f64 + 0.5) * band,
            Self::Linear { .. } => plot.x0,
        }
    }

    /// The pixel of a value on the linear axis.
    fn number(&self, plot: Plot, value: f64) -> f64 {
        match self {
            Self::Categories { .. } => plot.x0,
            Self::Linear { scale } => plot.x0 + scale.ratio(value) * plot.width(),
        }
    }
}

/// The label a point's `x` shows.
fn label_of(x: &X) -> String {
    match x {
        X::Category(text) => one_line(text),
        X::Number(number) => value_label(*number),
    }
}

/// Draw a chart with axes: bars, lines, areas or points.
fn draw_axes(chart: &Chart, svg: &mut Svg, measurer: &mut Measurer, top: f64) {
    let categorical = chart.kind == ChartKind::Bar
        || chart.series.iter().any(|series| {
            series
                .points
                .iter()
                .any(|(x, _)| matches!(x, X::Category(_)))
        });

    // The categories in order of first appearance, and each series' value
    // per category, `None` where the series has no point there.
    let mut labels: Vec<String> = Vec::new();
    let mut index: HashMap<String, usize> = HashMap::new();
    let mut by_category: Vec<Vec<Option<f64>>> = vec![Vec::new(); chart.series.len()];
    if categorical {
        for series in &chart.series {
            for (x, _) in &series.points {
                let label = label_of(x);
                let next = labels.len();
                if let std::collections::hash_map::Entry::Vacant(slot) = index.entry(label.clone())
                {
                    slot.insert(next);
                    labels.push(label);
                }
            }
        }
        for (values, series) in by_category.iter_mut().zip(&chart.series) {
            values.resize(labels.len(), None);
            for (x, value) in &series.points {
                values[index[&label_of(x)]] = Some(*value);
            }
        }
    }
    // Stacking is per category, so a chart without categories cannot stack.
    let stacked = chart.stacked && categorical;

    // The vertical domain. Bars and areas are measured from zero, and
    // stacked ones from the running total of their category.
    let values = || {
        chart
            .series
            .iter()
            .flat_map(|series| series.points.iter().map(|(_, value)| *value))
    };
    let (low, high) = match chart.kind {
        ChartKind::Line | ChartKind::Scatter => (
            values().fold(f64::INFINITY, f64::min),
            values().fold(f64::NEG_INFINITY, f64::max),
        ),
        ChartKind::Bar | ChartKind::Area if stacked => {
            let mut positive = vec![0.0; labels.len()];
            let mut negative = vec![0.0; labels.len()];
            for series in &by_category {
                for (category, value) in series.iter().enumerate() {
                    match value {
                        Some(value) if *value >= 0.0 => positive[category] += value,
                        Some(value) => negative[category] += value,
                        None => {}
                    }
                }
            }
            (
                negative
                    .iter()
                    .fold(0.0_f64, |low: f64, total| low.min(*total)),
                positive
                    .iter()
                    .fold(0.0_f64, |high: f64, total| high.max(*total)),
            )
        }
        _ => (
            values().fold(0.0_f64, |low: f64, value| low.min(value)),
            values().fold(0.0_f64, |high: f64, value| high.max(value)),
        ),
    };
    // One tick per `per_tick` pixels of axis, and always at least two.
    let tick_count = |pixels: f64, per_tick: f64| (pixels / per_tick).max(1.0).floor() as usize + 1;
    let vertical = LinearScale::covering(low, high, tick_count(chart.height - top - 40.0, 44.0));
    let horizontal = if categorical {
        Horizontal::Categories { band: 0.0 }
    } else {
        let xs = values_x(chart);
        Horizontal::Linear {
            scale: LinearScale::covering(
                xs.iter().copied().fold(f64::INFINITY, f64::min),
                xs.iter().copied().fold(f64::NEG_INFINITY, f64::max),
                tick_count(chart.width - 160.0, 72.0),
            ),
        }
    };

    // Label widths decide the margins.
    let y_labels: Vec<String> = vertical
        .ticks
        .iter()
        .map(|value| tick(*value, vertical.decimals))
        .collect();
    let y_label_width = y_labels
        .iter()
        .map(|label| measure(measurer, label))
        .fold(0.0, f64::max);
    let mut x_labels: Vec<String> = match &horizontal {
        Horizontal::Categories { .. } => labels.clone(),
        Horizontal::Linear { scale } => scale
            .ticks
            .iter()
            .map(|value| tick(*value, scale.decimals))
            .collect(),
    };

    let y_title_space = f64::from(u8::from(chart.y_title.is_some())) * (AXIS_TITLE_SIZE + 8.0);
    let x_title_space = f64::from(u8::from(chart.x_title.is_some())) * (AXIS_TITLE_SIZE + 8.0);
    let x0 = PADDING + y_title_space + y_label_width + 8.0;
    let right_edge = chart.width - PADDING;
    let legend = Legend::build(
        chart,
        chart
            .series
            .iter()
            .map(|series| (series.color, series.name.clone()))
            .collect(),
        measurer,
        right_edge - x0,
    );
    let right_legend = legend
        .as_ref()
        .filter(|legend| legend.place == Placement::Right);
    let x1 = right_edge - right_legend.map_or(0.0, Legend::width);

    // Category labels stay horizontal while each fits its band. Otherwise
    // they turn 45 degrees, are cut to a maximum length, and thin out when
    // the bands are narrower than the slanted labels need.
    let (rotate, stride, x_label_height) = match &horizontal {
        Horizontal::Categories { .. } => {
            let band = (x1 - x0) / labels.len() as f64;
            if x_labels
                .iter()
                .all(|label| measure(measurer, label) <= band * 1.05)
            {
                (false, 1, TICK_SIZE * LINE_HEIGHT)
            } else {
                let limit = MAX_DIAGONAL_LABEL.min(chart.height * 0.35 * FRAC_1_SQRT_2);
                x_labels = x_labels
                    .iter()
                    .map(|label| fit(label, limit, measurer, TICK_SIZE, 400))
                    .collect();
                let widest = x_labels
                    .iter()
                    .map(|label| measure(measurer, label))
                    .fold(0.0, f64::max);
                let stride = (12.0 / band).ceil().max(1.0) as usize;
                (true, stride, widest * FRAC_1_SQRT_2 + 10.0)
            }
        }
        Horizontal::Linear { .. } => (false, 1, TICK_SIZE * LINE_HEIGHT),
    };
    let bottom_legend = legend
        .as_ref()
        .filter(|legend| legend.place == Placement::Bottom);
    let legend_height = bottom_legend.map_or(0.0, Legend::height);
    // A chart can be too small for everything it must show. The plot is
    // then held at a minimum size and the last elements run off the edge,
    // rather than producing negative sizes and broken paths.
    let plot = Plot {
        x0,
        y0: top,
        x1: x1.max(x0 + 8.0),
        y1: (chart.height - PADDING - legend_height - x_title_space - x_label_height)
            .max(top + 8.0),
    };
    let horizontal = match horizontal {
        Horizontal::Categories { .. } => Horizontal::Categories {
            band: plot.width() / labels.len() as f64,
        },
        linear => linear,
    };
    let y_at = |value: f64| plot.y1 - vertical.ratio(value) * plot.height();

    draw_frame(
        chart,
        svg,
        plot,
        &vertical,
        &horizontal,
        &y_labels,
        &x_labels,
        rotate,
        stride,
        x_label_height,
    );

    match chart.kind {
        ChartKind::Bar => draw_bars(chart, svg, plot, &horizontal, &by_category, &y_at),
        ChartKind::Area => draw_areas(chart, svg, plot, &horizontal, &by_category, &y_at, stacked),
        ChartKind::Line => draw_lines(chart, svg, plot, &horizontal, &by_category, &y_at),
        ChartKind::Scatter => draw_points(chart, svg, plot, &horizontal, &by_category, &y_at),
        ChartKind::Pie => {}
    }

    if let Some(legend) = &legend {
        match legend.place {
            Placement::Right => legend.draw(svg, measurer, x1 + 8.0, plot.y0, legend.width()),
            Placement::Bottom => legend.draw(
                svg,
                measurer,
                plot.x0,
                plot.y1 + x_label_height + x_title_space,
                plot.width(),
            ),
        }
    }
}

/// Every numeric `x` of the chart, for the domain of a linear axis.
fn values_x(chart: &Chart) -> Vec<f64> {
    chart
        .series
        .iter()
        .flat_map(|series| {
            series.points.iter().filter_map(|(x, _)| match x {
                X::Number(number) => Some(*number),
                X::Category(_) => None,
            })
        })
        .collect()
}

/// Width in pixels of a tick label.
fn measure(measurer: &mut Measurer, text: &str) -> f64 {
    measurer.width(text, TICK_SIZE, 400)
}

/// Grid lines, axes, tick labels and axis titles.
#[allow(clippy::too_many_arguments)]
fn draw_frame(
    chart: &Chart,
    svg: &mut Svg,
    plot: Plot,
    vertical: &LinearScale,
    horizontal: &Horizontal,
    y_labels: &[String],
    x_labels: &[String],
    rotate: bool,
    stride: usize,
    x_label_height: f64,
) {
    let crisp = " shape-rendering=\"crispEdges\"";
    let height = plot.height();
    for (value, label) in vertical.ticks.iter().zip(y_labels) {
        let y = plot.y1 - vertical.ratio(*value) * height;
        svg.line((plot.x0, y), (plot.x1, y), GRID, 1.0, crisp);
        // Tick labels are centred on their grid line.
        svg.text(
            (plot.x0 - 8.0, y + CAP * TICK_SIZE * 0.5),
            label,
            (TICK_SIZE, 400),
            INK,
            Anchor::End,
            "",
        );
    }
    svg.line((plot.x0, plot.y0), (plot.x0, plot.y1), AXIS, 1.0, crisp);
    svg.line((plot.x0, plot.y1), (plot.x1, plot.y1), AXIS, 1.0, crisp);
    // Bars and areas are read against zero, so mark it when it lies inside
    // the plot rather than on the axis.
    if matches!(chart.kind, ChartKind::Bar | ChartKind::Area)
        && vertical.min < 0.0
        && vertical.max > 0.0
    {
        let zero = plot.y1 - vertical.ratio(0.0) * height;
        svg.line((plot.x0, zero), (plot.x1, zero), FAINT, 1.0, crisp);
    }

    match horizontal {
        Horizontal::Categories { band } => {
            for (category, label) in x_labels.iter().enumerate() {
                if category % stride != 0 {
                    continue;
                }
                let centre = plot.x0 + (category as f64 + 0.5) * band;
                if rotate {
                    // The end of a slanted label sits just right of and
                    // below its tick; the rest of it runs down to the left.
                    let (anchor_x, anchor_y) = (centre + 5.0, plot.y1 + 9.0);
                    let turn = format!(
                        " transform=\"rotate(-45 {} {})\"",
                        coordinate(anchor_x),
                        coordinate(anchor_y)
                    );
                    svg.text(
                        (anchor_x, anchor_y),
                        label,
                        (TICK_SIZE, 400),
                        INK,
                        Anchor::End,
                        &turn,
                    );
                } else {
                    svg.text(
                        (centre, plot.y1 + 5.0 + CAP * TICK_SIZE),
                        label,
                        (TICK_SIZE, 400),
                        INK,
                        Anchor::Middle,
                        "",
                    );
                }
            }
        }
        Horizontal::Linear { scale } => {
            for (value, label) in scale.ticks.iter().zip(x_labels) {
                let x = plot.x0 + scale.ratio(*value) * plot.width();
                svg.text(
                    (x, plot.y1 + 5.0 + CAP * TICK_SIZE),
                    label,
                    (TICK_SIZE, 400),
                    INK,
                    Anchor::Middle,
                    "",
                );
            }
        }
    }

    if let Some(title) = &chart.x_title {
        let title = cut_to(title, plot.width() / (AXIS_TITLE_SIZE * 0.5));
        let x = plot.x0 + plot.width() / 2.0;
        let y = plot.y1 + x_label_height + CAP * AXIS_TITLE_SIZE;
        svg.text(
            (x, y),
            &title,
            (AXIS_TITLE_SIZE, 600),
            INK,
            Anchor::Middle,
            "",
        );
    }
    if let Some(title) = &chart.y_title {
        let title = cut_to(title, plot.height() / (AXIS_TITLE_SIZE * 0.5));
        let (x, y) = (PADDING + CAP * AXIS_TITLE_SIZE, (plot.y0 + plot.y1) / 2.0);
        let turn = format!(
            " transform=\"rotate(-90 {} {})\"",
            coordinate(x),
            coordinate(y)
        );
        svg.text(
            (x, y),
            &title,
            (AXIS_TITLE_SIZE, 600),
            INK,
            Anchor::Middle,
            &turn,
        );
    }
}

/// An axis title as one line of at most `characters` characters.
///
/// Axis titles are short by nature. An estimate of half an em per character
/// is enough to keep a very long one from running across the image.
fn cut_to(text: &str, characters: f64) -> String {
    let flat = one_line(text);
    let most = characters.floor().max(4.0) as usize;
    if flat.chars().count() <= most {
        return flat;
    }
    let mut cut: String = flat.chars().take(most - 1).collect();
    cut.push('…');
    cut
}

/// One series' points placed in the plot, in drawing order.
///
/// Each inner vector is a run of consecutive points. On a categorical axis a
/// run ends wherever the series has no value for the category.
fn runs(
    series: usize,
    chart: &Chart,
    by_category: &[Vec<Option<f64>>],
    plot: Plot,
    horizontal: &Horizontal,
    y_at: &impl Fn(f64) -> f64,
) -> Vec<Vec<Placed>> {
    match horizontal {
        Horizontal::Categories { .. } => {
            let mut runs: Vec<Vec<Placed>> = Vec::new();
            let mut in_run = false;
            for (category, value) in by_category[series].iter().enumerate() {
                let Some(value) = value else {
                    in_run = false;
                    continue;
                };
                let point = (horizontal.category(plot, category), y_at(*value), *value);
                if in_run {
                    // `in_run` is only set after a run was pushed.
                    if let Some(run) = runs.last_mut() {
                        run.push(point);
                    }
                } else {
                    runs.push(vec![point]);
                    in_run = true;
                }
            }
            runs
        }
        Horizontal::Linear { .. } => {
            let points: Vec<Placed> = chart.series[series]
                .points
                .iter()
                .map(|(x, value)| match x {
                    // A linear axis exists only when every `x` is a number.
                    X::Number(number) => (horizontal.number(plot, *number), y_at(*value), *value),
                    X::Category(_) => (plot.x0, y_at(*value), *value),
                })
                .collect();
            if points.is_empty() {
                Vec::new()
            } else {
                vec![points]
            }
        }
    }
}

/// Start a path, or continue one that is open.
fn extend(data: &mut String, command: &str, x: f64, y: f64) {
    // Writing to a `String` cannot fail.
    let _ = write!(data, "{command}{} {}", coordinate(x), coordinate(y));
}

/// Write the value above a point.
fn label_point(svg: &mut Svg, x: f64, y: f64, value: f64) {
    svg.text(
        (x, y - 5.0),
        &value_label(value),
        (LABEL_SIZE, 400),
        INK,
        Anchor::Middle,
        "",
    );
}

/// Bars from zero, grouped or stacked per category.
fn draw_bars(
    chart: &Chart,
    svg: &mut Svg,
    plot: Plot,
    horizontal: &Horizontal,
    by_category: &[Vec<Option<f64>>],
    y_at: &impl Fn(f64) -> f64,
) {
    // A bar chart always has a categorical axis.
    let Horizontal::Categories { band } = horizontal else {
        return;
    };
    let categories = by_category.first().map_or(0, Vec::len);
    let group = band * 0.8;
    let stacked = chart.stacked;
    let slot = group / chart.series.len() as f64;
    let width = if stacked { group } else { slot * 0.85 };
    let (mut positive, mut negative) = (vec![0.0; categories], vec![0.0; categories]);
    for (series_index, series) in chart.series.iter().enumerate() {
        for (category, value) in by_category[series_index].iter().enumerate() {
            let Some(value) = value else { continue };
            let (base, top) = if stacked {
                if *value >= 0.0 {
                    let base = positive[category];
                    positive[category] += value;
                    (base, base + value)
                } else {
                    let base = negative[category];
                    negative[category] += value;
                    (base + value, base)
                }
            } else {
                (0.0, *value)
            };
            let centre = plot.x0 + (category as f64 + 0.5) * band;
            let x = if stacked {
                centre - group / 2.0
            } else {
                centre - group / 2.0 + series_index as f64 * slot + (slot - width) / 2.0
            };
            let (top_y, base_y) = (y_at(top), y_at(base));
            // A bar keeps one pixel however small its value, so that a value
            // of 1 next to one of a million is still visible.
            let (y, height) = (top_y.min(base_y), (base_y - top_y).abs().max(1.0));
            svg.rect(x, y, width, height, series.color, "");
            if chart.labels && width >= LABELLED_BAR {
                let text = value_label(*value);
                let baseline = if *value >= 0.0 {
                    y - 4.0
                } else {
                    y + height + 4.0 + CAP * LABEL_SIZE
                };
                svg.text(
                    (x + width / 2.0, baseline),
                    &text,
                    (LABEL_SIZE, 400),
                    INK,
                    Anchor::Middle,
                    "",
                );
            }
        }
    }
}

/// Areas between each series and zero, or between stacked series.
fn draw_areas(
    chart: &Chart,
    svg: &mut Svg,
    plot: Plot,
    horizontal: &Horizontal,
    by_category: &[Vec<Option<f64>>],
    y_at: &impl Fn(f64) -> f64,
    stacked: bool,
) {
    let categories = by_category.first().map_or(0, Vec::len);
    // The running total under each category, for stacking.
    let mut bottom = vec![0.0; categories];
    let fill_opacity = if stacked { 0.85 } else { 0.3 };
    for (series_index, series) in chart.series.iter().enumerate() {
        // Each polygon is a run of consecutive categories that have a value,
        // or the whole series on a linear axis. A point is `(x, top, under)`:
        // the total the value reaches and the total it rests on.
        let polygons: Vec<Vec<(f64, f64, f64)>> = match horizontal {
            Horizontal::Categories { .. } => {
                let mut polygons: Vec<Vec<(f64, f64, f64)>> = Vec::new();
                let mut current: Vec<(f64, f64, f64)> = Vec::new();
                for (category, value) in by_category[series_index].iter().enumerate() {
                    match value {
                        Some(value) => {
                            let under = if stacked { bottom[category] } else { 0.0 };
                            current.push((
                                horizontal.category(plot, category),
                                under + value,
                                under,
                            ));
                        }
                        None if !current.is_empty() => polygons.push(std::mem::take(&mut current)),
                        None => {}
                    }
                }
                if !current.is_empty() {
                    polygons.push(current);
                }
                polygons
            }
            Horizontal::Linear { .. } => {
                let points: Vec<(f64, f64, f64)> = chart.series[series_index]
                    .points
                    .iter()
                    .filter_map(|(x, value)| match x {
                        // A linear axis exists only when every `x` is a number.
                        X::Number(number) => Some((horizontal.number(plot, *number), *value, 0.0)),
                        X::Category(_) => None,
                    })
                    .collect();
                // A single point encloses no area.
                if points.len() < 2 {
                    Vec::new()
                } else {
                    vec![points]
                }
            }
        };
        for polygon in &polygons {
            let (mut area, mut edge) = (String::new(), String::new());
            // Along the bottom edge from left to right, then back along the
            // top, and close. Zero is in the domain of every area chart, so
            // the bottom always lies inside the plot.
            for (position, (x, _, under)) in polygon.iter().enumerate() {
                extend(
                    &mut area,
                    if position == 0 { "M" } else { " L" },
                    *x,
                    y_at(*under),
                );
            }
            for (x, top, _) in polygon.iter().rev() {
                extend(&mut area, " L", *x, y_at(*top));
            }
            for (position, (x, top, _)) in polygon.iter().enumerate() {
                extend(
                    &mut edge,
                    if position == 0 { "M" } else { " L" },
                    *x,
                    y_at(*top),
                );
            }
            area.push_str(" Z");
            svg.path(&area, Some(series.color), Some(fill_opacity), None);
            svg.path(&edge, None, None, Some((series.color, 2.0)));
            if chart.labels {
                for (x, top, under) in polygon {
                    label_point(svg, *x, y_at(*top), top - under);
                }
            }
        }
        if stacked {
            for (category, value) in by_category[series_index].iter().enumerate() {
                if let Some(value) = value {
                    bottom[category] += value;
                }
            }
        }
    }
}

/// Lines through each series' points, broken where a category has no value.
fn draw_lines(
    chart: &Chart,
    svg: &mut Svg,
    plot: Plot,
    horizontal: &Horizontal,
    by_category: &[Vec<Option<f64>>],
    y_at: &impl Fn(f64) -> f64,
) {
    for (series_index, series) in chart.series.iter().enumerate() {
        for run in runs(series_index, chart, by_category, plot, horizontal, y_at) {
            match run.as_slice() {
                // A line through one point is invisible; give it a dot.
                [(x, y, value)] => {
                    svg.circle(*x, *y, 2.5, series.color, None);
                    if chart.labels {
                        label_point(svg, *x, *y, *value);
                    }
                }
                _ => {
                    let mut data = String::new();
                    for (position, (x, y, _)) in run.iter().enumerate() {
                        extend(&mut data, if position == 0 { "M" } else { " L" }, *x, *y);
                    }
                    svg.path(&data, None, None, Some((series.color, 2.0)));
                    if chart.labels {
                        for (x, y, value) in &run {
                            label_point(svg, *x, *y, *value);
                        }
                    }
                }
            }
        }
    }
}

/// A dot per point.
fn draw_points(
    chart: &Chart,
    svg: &mut Svg,
    plot: Plot,
    horizontal: &Horizontal,
    by_category: &[Vec<Option<f64>>],
    y_at: &impl Fn(f64) -> f64,
) {
    for (series_index, series) in chart.series.iter().enumerate() {
        for run in runs(series_index, chart, by_category, plot, horizontal, y_at) {
            for (x, y, value) in run {
                svg.circle(x, y, 3.5, series.color, Some(WHITE));
                if chart.labels {
                    label_point(svg, x, y, value);
                }
            }
        }
    }
}

/// Slices of one whole, with a legend of shares.
fn draw_pie(chart: &Chart, svg: &mut Svg, measurer: &mut Measurer, top: f64) {
    let series = &chart.series[0];
    // Validation made sure the total is positive.
    let total: f64 = series.points.iter().map(|(_, value)| value).sum();
    let colour_of = |slice: usize| chart.palette[slice % chart.palette.len()];
    let entries = series
        .points
        .iter()
        .enumerate()
        .map(|(slice, (x, value))| {
            (
                colour_of(slice),
                format!("{} ({})", label_of(x), percent(value / total)),
            )
        })
        .collect();
    let legend = Legend::build(chart, entries, measurer, chart.width - 2.0 * PADDING);
    let right = chart.width
        - PADDING
        - legend
            .as_ref()
            .filter(|legend| legend.place == Placement::Right)
            .map_or(0.0, Legend::width);
    let bottom = chart.height
        - PADDING
        - legend
            .as_ref()
            .filter(|legend| legend.place == Placement::Bottom)
            .map_or(0.0, Legend::height);
    let (centre_x, centre_y) = ((PADDING + right) / 2.0, (top + bottom) / 2.0);
    let radius = (((right - PADDING).min(bottom - top)) / 2.0 - 4.0).max(1.0);

    // Slices start at twelve o'clock and run clockwise.
    let mut angle = -PI / 2.0;
    for (slice, (_, value)) in series.points.iter().enumerate() {
        let fraction = value / total;
        let sweep = fraction * TAU;
        let colour = colour_of(slice);
        if fraction >= 1.0 - 1e-9 {
            svg.circle(centre_x, centre_y, radius, colour, None);
        } else if fraction > 0.0 {
            let on_rim = |at: f64| (centre_x + radius * at.cos(), centre_y + radius * at.sin());
            let (start_x, start_y) = on_rim(angle);
            let (end_x, end_y) = on_rim(angle + sweep);
            let data = format!(
                "M {} {} L {} {} A {} {} 0 {} 1 {} {} Z",
                coordinate(centre_x),
                coordinate(centre_y),
                coordinate(start_x),
                coordinate(start_y),
                coordinate(radius),
                coordinate(radius),
                u8::from(sweep > PI),
                coordinate(end_x),
                coordinate(end_y)
            );
            svg.path(&data, Some(colour), None, Some((WHITE, 1.0)));
        }
        if chart.labels && fraction >= 0.05 {
            let middle = angle + sweep / 2.0;
            let (x, y) = (
                centre_x + radius * 0.64 * middle.cos(),
                centre_y + radius * 0.64 * middle.sin() + CAP * TICK_SIZE * 0.5,
            );
            svg.text(
                (x, y),
                &percent(fraction),
                (TICK_SIZE, 600),
                ink_on(colour),
                Anchor::Middle,
                "",
            );
        }
        angle += sweep;
    }

    if let Some(legend) = &legend {
        match legend.place {
            Placement::Right => legend.draw(svg, measurer, right + 8.0, top, legend.width()),
            Placement::Bottom => legend.draw(
                svg,
                measurer,
                PADDING,
                bottom + 4.0,
                chart.width - 2.0 * PADDING,
            ),
        }
    }
}
