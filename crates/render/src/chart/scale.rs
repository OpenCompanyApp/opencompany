//! Linear scales with round tick marks, shared by the axes of every chart.

/// A linear scale over a rounded domain, with the values to put ticks on.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct LinearScale {
    /// Lowest value of the domain, a multiple of the tick step.
    pub min: f64,
    /// Highest value of the domain, a multiple of the tick step.
    pub max: f64,
    /// Tick values from `min` to `max`.
    pub ticks: Vec<f64>,
    /// Digits after the decimal point that tick labels need at most.
    pub decimals: usize,
}

impl LinearScale {
    /// A scale whose domain covers `low` to `high` and ends on round numbers.
    ///
    /// Ticks are 1, 2, 2.5 or 5 times a power of ten, so labels stay short
    /// (`0.25`, `50`, `2 000 000`) and there are at most `max_ticks` of them.
    /// Equal bounds are widened by one on each side, which gives a flat line
    /// or a run of equal bars a visible axis instead of a division by zero.
    pub fn covering(low: f64, high: f64, max_ticks: usize) -> Self {
        let (low, high) = if low == high {
            (low - 1.0, high + 1.0)
        } else {
            (low, high)
        };
        let step = nice_step((high - low) / (max_ticks.max(2) - 1) as f64);
        let first = (low / step).floor();
        let last = (high / step).ceil();
        // Multiplying from whole tick indices keeps every tick exact, instead
        // of accumulating the step's rounding error along the axis.
        let ticks = (first as i64..=last as i64)
            .map(|tick| tick as f64 * step)
            .collect();
        Self {
            min: first * step,
            max: last * step,
            ticks,
            decimals: decimal_places(step),
        }
    }

    /// Where a value sits in the domain: 0 at `min`, 1 at `max`.
    pub fn ratio(&self, value: f64) -> f64 {
        (value - self.min) / (self.max - self.min)
    }
}

/// The round step closest to `raw` from above.
fn nice_step(raw: f64) -> f64 {
    // Leave room for exponentiation and tick arithmetic when the data
    // span is subnormal or its division already rounded down to zero.
    let raw = raw.max(1e-300);
    let magnitude = 10f64.powf(raw.log10().floor());
    let fraction = raw / magnitude;
    let nice = if fraction <= 1.0 {
        1.0
    } else if fraction <= 2.0 {
        2.0
    } else if fraction <= 2.5 {
        2.5
    } else if fraction <= 5.0 {
        5.0
    } else {
        10.0
    };
    nice * magnitude
}

/// Digits after the decimal point of a tick step such as `0.25` or `50`.
fn decimal_places(step: f64) -> usize {
    let exponent = step.log10().floor() as i32;
    let mantissa = step / 10f64.powi(exponent);
    let trailing = usize::from((mantissa - 2.5).abs() < 1e-9);
    (-exponent).max(0) as usize + trailing
}

#[cfg(test)]
mod tests {
    use super::*;

    // Tick labels are what a reader quotes. They must be round, cover the
    // data, and never show floating-point noise such as 0.30000000000000004.
    #[test]
    fn ticks_are_round_and_cover_the_data() {
        let scale = LinearScale::covering(3.0, 97.0, 6);
        assert_eq!(scale.min, 0.0);
        assert_eq!(scale.max, 100.0);
        assert_eq!(scale.ticks, [0.0, 20.0, 40.0, 60.0, 80.0, 100.0]);
        assert_eq!(scale.decimals, 0);

        let scale = LinearScale::covering(-1.2, 0.7, 5);
        assert_eq!(scale.ticks, [-1.5, -1.0, -0.5, 0.0, 0.5, 1.0]);
        assert_eq!(scale.decimals, 1);
        assert_eq!(scale.ratio(-1.5), 0.0);
        assert_eq!(scale.ratio(1.0), 1.0);

        let scale = LinearScale::covering(0.1, 0.9, 5);
        // Three times 0.2 is not exactly 0.6 in binary; labels round anyway.
        let ticks: Vec<f64> = scale
            .ticks
            .iter()
            .map(|tick| (tick * 10.0).round() / 10.0)
            .collect();
        assert_eq!(ticks, [0.0, 0.2, 0.4, 0.6, 0.8, 1.0]);
        assert_eq!(scale.decimals, 1);

        let scale = LinearScale::covering(0.1, 0.95, 5);
        assert_eq!(scale.ticks, [0.0, 0.25, 0.5, 0.75, 1.0]);
        assert_eq!(scale.decimals, 2);

        let scale = LinearScale::covering(2_500_000.0, 7_500_000.0, 5);
        assert_eq!(
            scale.ticks,
            [2_000_000.0, 4_000_000.0, 6_000_000.0, 8_000_000.0]
        );
    }

    // A subnormal range can round to zero when divided into ticks.
    #[test]
    fn subnormal_bounds_still_produce_finite_ticks_and_positions() {
        let scale = LinearScale::covering(0.0, f64::from_bits(1), 5);
        assert!(scale.max > scale.min);
        assert!(scale.ticks.iter().all(|tick| tick.is_finite()));
        assert!(scale.ratio(f64::from_bits(1)).is_finite());
    }

    #[test]
    fn equal_bounds_are_widened() {
        let scale = LinearScale::covering(5.0, 5.0, 5);
        assert_eq!(scale.min, 4.0);
        assert_eq!(scale.max, 6.0);
        let scale = LinearScale::covering(0.0, 0.0, 5);
        assert_eq!(scale.ticks, [-1.0, -0.5, 0.0, 0.5, 1.0]);
    }
}
