//! The order in which the display lists the endpoints.
//!
//! There are two, see [`SortOrder`]. The user switches between them with
//! the `s` key. Until then the layout decides: panels are in the order the
//! endpoints were given in, and the compact list starts with the worst.
//!
//! [`App`](crate::ui::app::App) works out the order from worst to best once
//! a second with [`worst_first`], from the summaries of the seconds that
//! the graphs show.

use std::cmp::Ordering;

use crate::endpoint::EndpointId;
use crate::history::WindowSummary;

/// The two orders the user can choose between.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SortOrder {
    /// The order of the targets on the command line, and for a name with
    /// several addresses, of the addresses.
    AsGiven,
    /// The endpoint that most needs a look comes first.
    WorstFirst,
}

impl SortOrder {
    /// Returns the other order.
    pub fn toggled(self) -> Self {
        match self {
            Self::AsGiven => Self::WorstFirst,
            Self::WorstFirst => Self::AsGiven,
        }
    }
}

/// Returns the endpoints, worst first. `summaries` holds the summary of
/// each endpoint at the position that is the endpoint's id.
///
/// An endpoint is worse than another if it lost a larger share of its
/// probes. A lost probe is a latency of at least the timeout, which is
/// worse than any latency that was measured. Among endpoints with the same
/// loss, the one with the higher median is worse. Endpoints that are equal
/// in both keep the order they were given in, so the list does not shuffle
/// without a reason.
pub fn worst_first(summaries: &[WindowSummary]) -> Vec<EndpointId> {
    let mut order: Vec<EndpointId> = (0..summaries.len()).map(EndpointId).collect();
    // Worst first is descending badness, which is why the comparison is
    // reversed. The sort is stable, which is what keeps equal endpoints in
    // place.
    order.sort_by(|first, second| {
        compare_badness(&summaries[first.0], &summaries[second.0]).reverse()
    });
    order
}

/// Compares how bad two endpoints are. `Greater` means `first` is worse.
fn compare_badness(first: &WindowSummary, second: &WindowSummary) -> Ordering {
    // An endpoint without probes has lost none, and one without a median
    // has nothing that could be called slow.
    let loss_of = |summary: &WindowSummary| summary.loss_percent().unwrap_or(0.0);
    loss_of(first)
        .total_cmp(&loss_of(second))
        .then(first.median.cmp(&second.median))
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;
    use crate::statistics::Layers;

    /// A summary of 100 probes with the given median in microseconds, if
    /// any, and number of lost probes.
    fn summary(median_micros: Option<u64>, lost: u64) -> WindowSummary {
        WindowSummary {
            median: median_micros.map(Duration::from_micros),
            percentile_99: None,
            layers: Layers {
                network: None,
                rpc: None,
                metadata: None,
            },
            probes: 100,
            lost,
            error_replies: 0,
        }
    }

    #[test]
    fn the_highest_median_comes_first() {
        let summaries = [
            summary(Some(300), 0),
            summary(Some(1_100), 0),
            summary(Some(310), 0),
        ];
        assert_eq!(
            worst_first(&summaries),
            [EndpointId(1), EndpointId(2), EndpointId(0)]
        );
    }

    #[test]
    fn loss_counts_for_more_than_latency() {
        let summaries = [
            summary(Some(9_000), 0),
            summary(Some(300), 1),
            summary(None, 100),
        ];
        assert_eq!(
            worst_first(&summaries),
            [EndpointId(2), EndpointId(1), EndpointId(0)]
        );
    }

    #[test]
    fn equal_endpoints_keep_the_order_they_were_given_in() {
        let summaries = [
            summary(Some(300), 0),
            summary(Some(300), 0),
            summary(Some(300), 0),
        ];
        assert_eq!(
            worst_first(&summaries),
            [EndpointId(0), EndpointId(1), EndpointId(2)]
        );
    }

    #[test]
    fn an_endpoint_without_any_probe_yet_comes_last() {
        let mut nothing_yet = summary(None, 0);
        nothing_yet.probes = 0;
        let summaries = [nothing_yet, summary(Some(300), 0)];
        assert_eq!(worst_first(&summaries), [EndpointId(1), EndpointId(0)]);
    }

    #[test]
    fn toggling_switches_between_the_two_orders() {
        assert_eq!(SortOrder::AsGiven.toggled(), SortOrder::WorstFirst);
        assert_eq!(SortOrder::WorstFirst.toggled(), SortOrder::AsGiven);
    }
}
