//! The latency scale of a graph: which latencies its bottom and its top
//! stand for, and where a latency lies between them.
//!
//! This module only does the arithmetic. The [`panel`](crate::ui::panel)
//! draws the axis from it, and the graphs ask it where to draw a latency.
//!
//! The layer graphs that are on screen together share one scale, so that a
//! slow endpoint looks slow next to its peers. A scale for each panel would
//! stretch every endpoint to the same height and hide exactly the
//! difference the display exists to show. [`Scale::for_columns`] takes that
//! scale from the columns of all these graphs.
//!
//! That scale is linear unless the user asks for a logarithmic one. On a
//! linear scale the bands of a column are as thick as their share of the
//! latency. One endpoint that is a hundred times slower than the others
//! turns the others into a line at the bottom, though, and a logarithmic
//! scale keeps all of them readable. The price is that the thickness of a
//! band no longer says how large it is: on that scale only the positions of
//! the edges mean something, and the figures in the frame say the rest.
//!
//! The heatmap has a scale of its own, which is always logarithmic; see
//! [`Scale::logarithmic_for_samples`]. Its rows count samples and have no
//! bands, so they lose nothing on a logarithmic scale, and the slow samples
//! it is there to show can take a hundred times as long as the others.

use std::time::Duration;

/// Width in characters of a label on the axis. Latencies up to the largest
/// timeout, 60,000 ms, fit.
pub const LABEL_WIDTH: usize = 5;

/// The top of the scale while there is no latency to take it from.
const DEFAULT_TOP: Duration = Duration::from_millis(1);

/// The smallest top the scale may have. Below 0.01 ms the labels of the rows,
/// which have three decimals, would no longer differ.
const SMALLEST_TOP: Duration = Duration::from_micros(10);

/// The leading digits the top of a linear scale may have.
const ROUND_DIGITS: [u128; 3] = [1, 2, 5];

/// The only leading digit the ends of a logarithmic scale may have, so that
/// the scale covers whole powers of ten.
const POWER_OF_TEN_DIGITS: [u128; 1] = [1];

/// The bottom of a logarithmic scale while there is no latency to take it
/// from: two powers of ten below [`DEFAULT_TOP`].
const DEFAULT_LOG_BOTTOM: Duration = Duration::from_micros(10);

/// The lowest bottom a logarithmic scale may have. It is the smallest
/// latency a label of three decimals can show.
const LOWEST_LOG_BOTTOM: Duration = Duration::from_micros(1);

/// The most powers of ten a logarithmic scale for layer graphs spans. With
/// more, a graph of a few rows would give each power of ten less than a row.
const MOST_POWERS_OF_TEN: u32 = 4;

/// The two kinds of scale the user can choose between.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScaleKind {
    /// Equal differences of latency take equal room.
    Linear,
    /// Equal ratios of latency take equal room.
    Logarithmic,
}

/// How the latencies of the columns are placed between the bottom and the
/// top of a graph.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scale {
    /// From zero at the bottom to `top`, in equal steps.
    Linear {
        /// The latency at the top of the graph.
        top: Duration,
    },
    /// From `bottom` to `top`, each row a constant factor above the one
    /// below it. Zero is not on this scale, and what is below `bottom` is
    /// drawn at the bottom.
    Logarithmic {
        /// The latency at the bottom of the graph.
        bottom: Duration,
        /// The latency at the top of the graph.
        top: Duration,
    },
}

impl Scale {
    /// Returns the scale of the given kind for layer graphs.
    ///
    /// `tallest` is the height of the tallest column in these graphs.
    /// `lowest_band_top` is the latency at which the bottom band of a
    /// column ends, the smallest among all columns. Only a logarithmic
    /// scale needs it, to find its bottom.
    ///
    /// Both are `None` while there is no column yet, and the scale is then
    /// a default one. A logarithmic scale needs both, so it is the default
    /// one as well if only one of them is given.
    pub fn for_columns(
        kind: ScaleKind,
        lowest_band_top: Option<Duration>,
        tallest: Option<Duration>,
    ) -> Self {
        match kind {
            ScaleKind::Linear => Self::linear(tallest),
            ScaleKind::Logarithmic => Self::logarithmic_for_columns(lowest_band_top, tallest),
        }
    }

    /// Returns the linear scale for layer graphs whose tallest column is
    /// `tallest`. Its top is the smallest of 1, 2 or 5 times a power of ten
    /// that is not below the column.
    pub fn linear(tallest: Option<Duration>) -> Self {
        let top = match tallest {
            Some(tallest) => round_up(tallest.max(SMALLEST_TOP), &ROUND_DIGITS),
            None => DEFAULT_TOP,
        };
        Self::Linear { top }
    }

    /// Returns the logarithmic scale for layer graphs. The arguments are
    /// those of [`Scale::for_columns`].
    ///
    /// The top is the smallest power of ten that is not below the tallest
    /// column. The bottom is the largest power of ten that is not above
    /// `lowest_band_top`, so that every band has room. The scale spans at
    /// least one power of ten and at most [`MOST_POWERS_OF_TEN`]. A band
    /// that ends below such a bottom is drawn at the bottom.
    pub fn logarithmic_for_columns(
        lowest_band_top: Option<Duration>,
        tallest: Option<Duration>,
    ) -> Self {
        Self::powers_of_ten(lowest_band_top, tallest, Some(MOST_POWERS_OF_TEN))
    }

    /// Returns the logarithmic scale for a heatmap whose samples took from
    /// `lowest` to `highest`. `None` means there is no sample yet.
    ///
    /// Unlike the scale for layer graphs, this one spans however many
    /// powers of ten lie between the two. Each row of a heatmap is a range
    /// of latency that collects the samples falling into it, so a row that
    /// stands for less than a power of ten is no loss there, while a sample
    /// drawn in a row it does not belong to would be.
    pub fn logarithmic_for_samples(lowest: Option<Duration>, highest: Option<Duration>) -> Self {
        Self::powers_of_ten(lowest, highest, None)
    }

    /// Returns the logarithmic scale from the largest power of ten that is
    /// not above `lowest` to the smallest that is not below `highest`. With
    /// `most_powers`, the bottom is no further below the top than that
    /// many powers of ten.
    fn powers_of_ten(
        lowest: Option<Duration>,
        highest: Option<Duration>,
        most_powers: Option<u32>,
    ) -> Self {
        let (Some(lowest), Some(highest)) = (lowest, highest) else {
            return Self::Logarithmic {
                bottom: DEFAULT_LOG_BOTTOM,
                top: DEFAULT_TOP,
            };
        };
        let top = round_up(highest.max(SMALLEST_TOP), &POWER_OF_TEN_DIGITS);
        let lowest_bottom = match most_powers {
            Some(most_powers) => (top / 10_u32.pow(most_powers)).max(LOWEST_LOG_BOTTOM),
            None => LOWEST_LOG_BOTTOM,
        };

        let mut bottom = top / 10;
        while bottom > lowest && bottom > lowest_bottom {
            bottom /= 10;
        }
        Self::Logarithmic { bottom, top }
    }

    /// Returns where `latency` lies between the bottom of the graph, 0, and
    /// its top, 1. A latency beyond either end lies at that end.
    ///
    /// The functions above return no scale whose top is zero, or whose top
    /// is not above its bottom. The fields are public, though, so such a
    /// scale can be built. Every latency then lies at the bottom, so that
    /// drawing with it does not divide by zero.
    pub fn position(self, latency: Duration) -> f64 {
        let position = match self {
            Self::Linear { top } => {
                if top.is_zero() {
                    return 0.0;
                }
                latency.as_secs_f64() / top.as_secs_f64()
            }
            Self::Logarithmic { bottom, top } => {
                let has_no_range = bottom.is_zero() || top <= bottom;
                // Zero has no logarithm, and nothing else below the bottom
                // has a place on the scale either.
                if has_no_range || latency <= bottom {
                    return 0.0;
                }
                let span_in_powers_of_ten = (top.as_secs_f64() / bottom.as_secs_f64()).log10();
                (latency.as_secs_f64() / bottom.as_secs_f64()).log10() / span_in_powers_of_ten
            }
        };
        position.clamp(0.0, 1.0)
    }

    /// Returns the latency that lies at `position` between the bottom of
    /// the graph, 0, and its top, 1. A position beyond either end gives the
    /// latency at that end.
    ///
    /// # Panics
    ///
    /// Panics if `position` is not a number.
    pub fn latency_at(self, position: f64) -> Duration {
        assert!(!position.is_nan(), "a position must be a number");
        let position = position.clamp(0.0, 1.0);
        match self {
            Self::Linear { top } => top.mul_f64(position),
            Self::Logarithmic { bottom, top } => {
                // A bottom of zero has no ratio to the top. Only a scale
                // that was built by hand has one; see `Scale::position`.
                if bottom.is_zero() {
                    return Duration::ZERO;
                }
                let ratio = top.as_secs_f64() / bottom.as_secs_f64();
                bottom.mul_f64(ratio.powf(position))
            }
        }
    }

    /// Formats the latency at one mark of the axis, in milliseconds, right
    /// aligned in [`LABEL_WIDTH`] characters.
    ///
    /// On a linear scale the number of decimals depends on the top of the
    /// scale and not on the value, so that all labels of an axis line up.
    /// The labels of a logarithmic scale differ by factors, so each gets
    /// the decimals its own size needs.
    pub fn label(self, value: Duration) -> String {
        let decimals = match self {
            Self::Linear { top } => decimals_for(top),
            Self::Logarithmic { .. } => decimals_for(value),
        };
        let milliseconds = value.as_secs_f64() * 1000.0;
        format!("{milliseconds:>LABEL_WIDTH$.decimals$}")
    }
}

/// Returns how many decimals a label in milliseconds gets when it has to
/// show a latency as large as `magnitude`.
///
/// The decimals are chosen so that a label shows three digits that mean
/// something and still fits in [`LABEL_WIDTH`] characters: `0.316`,
/// ` 3.16`, ` 31.6`, `  316`. A latency below 1 ms gets three decimals,
/// and each digit more in front of the point takes one of them away.
fn decimals_for(magnitude: Duration) -> usize {
    if magnitude >= Duration::from_millis(100) {
        0
    } else if magnitude >= Duration::from_millis(10) {
        1
    } else if magnitude >= Duration::from_millis(1) {
        2
    } else {
        3
    }
}

/// Returns the smallest duration that is not below `needed` and is one of
/// `digits` times a power of ten, counted in nanoseconds.
fn round_up(needed: Duration, digits: &[u128]) -> Duration {
    let needed = needed.as_nanos();
    let mut power_of_ten: u128 = 1;
    loop {
        for digit in digits {
            let candidate = digit * power_of_ten;
            if candidate >= needed {
                // A latency cannot exceed the timeout, which is at most a
                // minute, so the value fits with room to spare.
                let nanoseconds = u64::try_from(candidate).unwrap_or(u64::MAX);
                return Duration::from_nanos(nanoseconds);
            }
        }
        power_of_ten *= 10;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn micros(value: u64) -> Duration {
        Duration::from_micros(value)
    }

    fn linear_top_for_micros(tallest: u64) -> Duration {
        match Scale::linear(Some(micros(tallest))) {
            Scale::Linear { top } => top,
            Scale::Logarithmic { .. } => panic!("asked for a linear scale"),
        }
    }

    /// Returns the bottom and the top of the logarithmic scale for layer
    /// graphs with these columns.
    fn logarithmic_for_columns(lowest_band_top: u64, tallest: u64) -> (Duration, Duration) {
        let lowest_band_top = Some(micros(lowest_band_top));
        match Scale::logarithmic_for_columns(lowest_band_top, Some(micros(tallest))) {
            Scale::Logarithmic { bottom, top } => (bottom, top),
            Scale::Linear { .. } => panic!("asked for a logarithmic scale"),
        }
    }

    fn assert_close(actual: f64, expected: f64) {
        assert!(
            (actual - expected).abs() < 1e-9,
            "{actual} is not {expected}"
        );
    }

    #[test]
    fn the_top_is_one_two_or_five_times_a_power_of_ten() {
        assert_eq!(linear_top_for_micros(310), micros(500));
        assert_eq!(linear_top_for_micros(501), Duration::from_millis(1));
        assert_eq!(linear_top_for_micros(1_100), Duration::from_millis(2));
        assert_eq!(linear_top_for_micros(2_001), Duration::from_millis(5));
        assert_eq!(linear_top_for_micros(5_001), Duration::from_millis(10));
        assert_eq!(linear_top_for_micros(73_000), Duration::from_millis(100));
        assert_eq!(linear_top_for_micros(1_500_000), Duration::from_secs(2));
    }

    #[test]
    fn a_column_that_is_exactly_a_round_value_reaches_the_top() {
        assert_eq!(linear_top_for_micros(2_000), Duration::from_millis(2));
        assert_eq!(linear_top_for_micros(500), micros(500));
    }

    #[test]
    fn without_data_the_scale_has_a_default() {
        assert_eq!(
            Scale::linear(None),
            Scale::Linear {
                top: Duration::from_millis(1)
            }
        );
        let default_logarithmic = Scale::Logarithmic {
            bottom: micros(10),
            top: Duration::from_millis(1),
        };
        assert_eq!(
            Scale::logarithmic_for_columns(None, None),
            default_logarithmic
        );
        // One of the two is not enough for a logarithmic scale.
        assert_eq!(
            Scale::logarithmic_for_columns(None, Some(micros(300))),
            default_logarithmic
        );
        assert_eq!(
            Scale::logarithmic_for_columns(Some(micros(90)), None),
            default_logarithmic
        );
    }

    #[test]
    fn the_scale_has_a_smallest_top() {
        assert_eq!(linear_top_for_micros(3), micros(10));
        assert_eq!(
            Scale::linear(Some(Duration::ZERO)),
            Scale::Linear { top: micros(10) }
        );
    }

    #[test]
    fn the_kind_chooses_between_the_two_scales() {
        let lowest_band_top = Some(micros(90));
        let tallest = Some(micros(310));
        assert_eq!(
            Scale::for_columns(ScaleKind::Linear, lowest_band_top, tallest),
            Scale::linear(tallest)
        );
        assert_eq!(
            Scale::for_columns(ScaleKind::Logarithmic, lowest_band_top, tallest),
            Scale::logarithmic_for_columns(lowest_band_top, tallest)
        );
    }

    #[test]
    fn a_linear_position_is_the_share_of_the_top() {
        let scale = Scale::Linear {
            top: Duration::from_millis(2),
        };
        assert_close(scale.position(Duration::ZERO), 0.0);
        assert_close(scale.position(micros(500)), 0.25);
        assert_close(scale.position(Duration::from_millis(2)), 1.0);
        assert_close(scale.position(Duration::from_millis(9)), 1.0);
    }

    #[test]
    fn a_logarithmic_scale_for_columns_ends_at_the_powers_of_ten_around_them() {
        // The lowest band ends at 0.09 ms and the tallest column at
        // 0.31 ms: from 0.01 ms to 1 ms.
        assert_eq!(
            logarithmic_for_columns(90, 310),
            (micros(10), Duration::from_millis(1))
        );
        // A tallest column of 1.1 ms needs the next power of ten.
        assert_eq!(
            logarithmic_for_columns(90, 1_100),
            (micros(10), Duration::from_millis(10))
        );
        // Ends that are powers of ten themselves are kept.
        assert_eq!(
            logarithmic_for_columns(100, 1_000),
            (micros(100), Duration::from_millis(1))
        );
    }

    #[test]
    fn a_logarithmic_scale_for_columns_spans_one_to_four_powers_of_ten() {
        // The lowest band ends close below the tallest column. The scale
        // still spans one power of ten.
        assert_eq!(
            logarithmic_for_columns(800, 900),
            (micros(100), Duration::from_millis(1))
        );
        // The lowest band ends six powers of ten below the tallest column.
        // The scale stops four below the top.
        assert_eq!(
            logarithmic_for_columns(1, 1_000_000),
            (micros(100), Duration::from_secs(1))
        );
        // A bottom below a thousandth of a millisecond could not be
        // labelled.
        assert_eq!(
            logarithmic_for_columns(0, 500),
            (micros(1), Duration::from_millis(1))
        );
    }

    #[test]
    fn a_logarithmic_position_counts_powers_of_ten() {
        let scale = Scale::Logarithmic {
            bottom: micros(10),
            top: Duration::from_millis(1),
        };
        assert_close(scale.position(micros(10)), 0.0);
        assert_close(scale.position(micros(100)), 0.5);
        assert_close(scale.position(Duration::from_millis(1)), 1.0);
        // What is below the bottom, zero included, lies at the bottom.
        assert_close(scale.position(micros(3)), 0.0);
        assert_close(scale.position(Duration::ZERO), 0.0);
        assert_close(scale.position(Duration::from_secs(1)), 1.0);
    }

    #[test]
    fn the_latency_at_a_position_is_the_reverse_of_the_position_of_a_latency() {
        let linear = Scale::Linear {
            top: Duration::from_millis(2),
        };
        assert_eq!(linear.latency_at(0.0), Duration::ZERO);
        assert_eq!(linear.latency_at(0.25), micros(500));

        let logarithmic = Scale::Logarithmic {
            bottom: micros(10),
            top: Duration::from_millis(1),
        };
        assert_eq!(logarithmic.latency_at(0.0), micros(10));
        assert_eq!(logarithmic.latency_at(0.5), micros(100));
        assert_eq!(logarithmic.latency_at(1.0), Duration::from_millis(1));
    }

    #[test]
    fn a_position_beyond_either_end_gives_the_latency_at_that_end() {
        let linear = Scale::Linear {
            top: Duration::from_millis(2),
        };
        assert_eq!(linear.latency_at(-0.5), Duration::ZERO);
        assert_eq!(linear.latency_at(1.5), Duration::from_millis(2));

        let logarithmic = Scale::Logarithmic {
            bottom: micros(10),
            top: Duration::from_millis(1),
        };
        assert_eq!(logarithmic.latency_at(-0.5), micros(10));
        assert_eq!(logarithmic.latency_at(1.5), Duration::from_millis(1));
    }

    #[test]
    #[should_panic(expected = "a position must be a number")]
    fn a_position_that_is_not_a_number_has_no_latency() {
        let scale = Scale::Linear {
            top: Duration::from_millis(2),
        };
        scale.latency_at(f64::NAN);
    }

    #[test]
    fn a_scale_without_a_range_puts_everything_at_the_bottom() {
        // These scales cannot come from the functions above. Drawing with
        // one must still not divide by zero.
        let flat = Scale::Linear {
            top: Duration::ZERO,
        };
        assert_close(flat.position(micros(5)), 0.0);

        let upside_down = Scale::Logarithmic {
            bottom: micros(100),
            top: micros(10),
        };
        assert_close(upside_down.position(micros(50)), 0.0);

        let from_zero = Scale::Logarithmic {
            bottom: Duration::ZERO,
            top: Duration::from_millis(1),
        };
        assert_close(from_zero.position(micros(50)), 0.0);
    }

    #[test]
    fn a_logarithmic_scale_with_a_bottom_of_zero_has_no_latency_but_zero() {
        // The ratio of the top to such a bottom cannot be computed.
        let from_zero = Scale::Logarithmic {
            bottom: Duration::ZERO,
            top: Duration::from_millis(1),
        };
        assert_eq!(from_zero.latency_at(0.5), Duration::ZERO);
    }

    #[test]
    fn linear_labels_have_as_many_decimals_as_the_scale_needs() {
        let linear = |top: Duration| Scale::Linear { top };
        let half = micros(500);
        assert_eq!(linear(micros(500)).label(half), "0.500");
        assert_eq!(linear(Duration::from_millis(2)).label(half), " 0.50");
        assert_eq!(
            linear(Duration::from_millis(20)).label(Duration::from_millis(15)),
            " 15.0"
        );
        assert_eq!(
            linear(Duration::from_millis(200)).label(Duration::from_millis(150)),
            "  150"
        );
        assert_eq!(
            linear(Duration::from_secs(60)).label(Duration::from_secs(45)),
            "45000"
        );
        assert_eq!(
            linear(Duration::from_millis(2)).label(Duration::ZERO),
            " 0.00"
        );
    }

    #[test]
    fn logarithmic_labels_have_the_decimals_their_own_size_needs() {
        let scale = Scale::Logarithmic {
            bottom: micros(10),
            top: Duration::from_secs(1),
        };
        assert_eq!(scale.label(micros(10)), "0.010");
        assert_eq!(scale.label(micros(316)), "0.316");
        assert_eq!(scale.label(micros(3_162)), " 3.16");
        assert_eq!(scale.label(micros(31_623)), " 31.6");
        assert_eq!(scale.label(micros(316_228)), "  316");
    }

    #[test]
    fn a_logarithmic_scale_for_samples_has_no_limit_of_powers_of_ten() {
        // From 0.02 ms to 3 s there are more than five powers of ten. The
        // scale for layer graphs would stop four below its top, at 1 ms.
        assert_eq!(
            Scale::logarithmic_for_samples(Some(micros(20)), Some(micros(3_000_000))),
            Scale::Logarithmic {
                bottom: micros(10),
                top: micros(10_000_000),
            }
        );
        assert_eq!(
            Scale::logarithmic_for_columns(Some(micros(20)), Some(micros(3_000_000))),
            Scale::Logarithmic {
                bottom: micros(1_000),
                top: micros(10_000_000),
            }
        );
    }

    #[test]
    fn a_logarithmic_scale_for_samples_spans_at_least_one_power_of_ten() {
        // Every sample is between 0.25 and 0.9 ms: the scale is 0.1 to 1 ms.
        assert_eq!(
            Scale::logarithmic_for_samples(Some(micros(250)), Some(micros(900))),
            Scale::Logarithmic {
                bottom: micros(100),
                top: micros(1_000),
            }
        );
        // Without a sample it is the same scale as for layer graphs.
        assert_eq!(
            Scale::logarithmic_for_samples(None, None),
            Scale::logarithmic_for_columns(None, None)
        );
    }
}
