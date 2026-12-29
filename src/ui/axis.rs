//! The latency scale shared by every graph on screen.
//!
//! All panels use one scale, so that a slow endpoint looks slow next to its
//! peers. A scale per panel would stretch every endpoint to the same height
//! and hide exactly the difference the display exists to show.

use std::time::Duration;

/// Width in characters of a label on the axis. Latencies up to the largest
/// timeout, 60,000 ms, fit.
pub const LABEL_WIDTH: usize = 5;

/// The top of the scale while there is no latency to take it from.
const DEFAULT_TOP: Duration = Duration::from_millis(1);

/// The smallest top the scale may have. Below 0.01 ms the labels of the rows,
/// which have three decimals, would no longer differ.
const SMALLEST_TOP: Duration = Duration::from_micros(10);

/// The leading digits a scale top may have.
const ROUND_DIGITS: [u128; 3] = [1, 2, 5];

/// Returns the top of the scale for graphs whose tallest column is
/// `tallest`: the smallest of 1, 2 or 5 times a power of ten that is not
/// below it. `None` means there is no column yet.
pub fn scale_top(tallest: Option<Duration>) -> Duration {
    let Some(tallest) = tallest else {
        return DEFAULT_TOP;
    };
    let needed = tallest.max(SMALLEST_TOP).as_nanos();
    let mut power_of_ten: u128 = 1;
    loop {
        for digit in ROUND_DIGITS {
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

/// Formats the latency at one mark of the axis, in milliseconds, right
/// aligned in [`LABEL_WIDTH`] characters.
///
/// The number of decimals depends on the top of the scale and not on the
/// value, so that all labels of an axis line up.
pub fn label(value: Duration, scale_top: Duration) -> String {
    let decimals = if scale_top >= Duration::from_millis(100) {
        0
    } else if scale_top >= Duration::from_millis(10) {
        1
    } else if scale_top >= Duration::from_millis(1) {
        2
    } else {
        3
    };
    let milliseconds = value.as_secs_f64() * 1000.0;
    format!("{milliseconds:>LABEL_WIDTH$.decimals$}")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn top_for_micros(tallest: u64) -> Duration {
        scale_top(Some(Duration::from_micros(tallest)))
    }

    #[test]
    fn the_top_is_one_two_or_five_times_a_power_of_ten() {
        assert_eq!(top_for_micros(310), Duration::from_micros(500));
        assert_eq!(top_for_micros(501), Duration::from_millis(1));
        assert_eq!(top_for_micros(1_100), Duration::from_millis(2));
        assert_eq!(top_for_micros(2_001), Duration::from_millis(5));
        assert_eq!(top_for_micros(5_001), Duration::from_millis(10));
        assert_eq!(top_for_micros(73_000), Duration::from_millis(100));
        assert_eq!(top_for_micros(1_500_000), Duration::from_secs(2));
    }

    #[test]
    fn a_column_that_is_exactly_a_round_value_reaches_the_top() {
        assert_eq!(top_for_micros(2_000), Duration::from_millis(2));
        assert_eq!(top_for_micros(500), Duration::from_micros(500));
    }

    #[test]
    fn without_data_the_scale_has_a_default() {
        assert_eq!(scale_top(None), Duration::from_millis(1));
    }

    #[test]
    fn the_scale_has_a_smallest_top() {
        assert_eq!(top_for_micros(3), Duration::from_micros(10));
        assert_eq!(scale_top(Some(Duration::ZERO)), Duration::from_micros(10));
    }

    #[test]
    fn labels_have_as_many_decimals_as_the_scale_needs() {
        let half = Duration::from_micros(500);
        assert_eq!(label(half, Duration::from_micros(500)), "0.500");
        assert_eq!(label(half, Duration::from_millis(2)), " 0.50");
        assert_eq!(
            label(Duration::from_millis(15), Duration::from_millis(20)),
            " 15.0"
        );
        assert_eq!(
            label(Duration::from_millis(150), Duration::from_millis(200)),
            "  150"
        );
        assert_eq!(
            label(Duration::from_secs(45), Duration::from_secs(60)),
            "45000"
        );
        assert_eq!(label(Duration::ZERO, Duration::from_millis(2)), " 0.00");
    }
}
