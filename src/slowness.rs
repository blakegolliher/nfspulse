//! Decides which layers of which endpoints to call slow.
//!
//! The endpoints of one run usually belong to one cluster, so they should
//! answer about equally fast. A layer of an endpoint is slow when it stands
//! out from the same layer of the other endpoints, its peers:
//!
//! - it is more than [`SLOW_FACTOR`] times the median of its peers, and
//! - it is at least [`SLOW_MARGIN`] above that median, and
//! - both hold in each of [`SLOW_SECONDS`] seconds in a row.
//!
//! The factor finds what is out of proportion. The margin keeps tiny
//! numbers from counting: 0.04 ms next to peers at 0.01 ms is four times as
//! much and still nothing to worry about. The run of seconds keeps one bad
//! second from raising a label.
//!
//! With fewer than [`MIN_ENDPOINTS`] endpoints nothing is called slow. Of
//! two endpoints that differ, neither is the odd one out.
//!
//! Which seconds count is up to the caller. [`slow_layers`] judges the
//! seconds it is given, and the live display gives it the latest
//! [`SLOW_SECONDS`] seconds in which every probe has its outcome.

use std::time::Duration;

use crate::history::Band;
use crate::statistics::Layers;

/// A slow layer is more than this many times the median of its peers.
pub const SLOW_FACTOR: u32 = 3;

/// A slow layer is at least this much above the median of its peers.
pub const SLOW_MARGIN: Duration = Duration::from_micros(100);

/// A layer is called slow once it has been slow for this many seconds in a
/// row.
pub const SLOW_SECONDS: usize = 5;

/// The fewest endpoints a run must have for any of them to be called slow.
pub const MIN_ENDPOINTS: usize = 3;

/// The layers that can be called slow, in the order they are named.
const LAYERS: [Band; 3] = [Band::Network, Band::Rpc, Band::Metadata];

/// Returns, for each endpoint, the layers that were slow in every one of
/// the seconds given.
///
/// `recent[e][s]` holds the layers of endpoint `e` in second `s`. The caller
/// passes the same seconds for every endpoint, and [`SLOW_SECONDS`] of them
/// for the rule this module describes. A layer without a value in a second
/// is not slow in that second, and is left out of the median of the peers.
///
/// The result has one entry for each endpoint, in the same order.
///
/// # Panics
///
/// Panics if the endpoints do not all have the same number of seconds,
/// which would be a bug in the caller.
pub fn slow_layers(recent: &[Vec<Layers>]) -> Vec<Vec<Band>> {
    let second_count = seconds_per_endpoint(recent);
    let mut slow = vec![Vec::new(); recent.len()];
    // Without a second to judge by, "slow in every second" would hold for
    // every layer.
    if recent.len() < MIN_ENDPOINTS || second_count == 0 {
        return slow;
    }
    for (endpoint, slow_of_endpoint) in slow.iter_mut().enumerate() {
        for layer in LAYERS {
            if is_slow_in_every_second(recent, endpoint, layer) {
                slow_of_endpoint.push(layer);
            }
        }
    }
    slow
}

/// Returns the number of seconds that each endpoint is judged by, or zero
/// if there is no endpoint.
///
/// # Panics
///
/// Panics if the endpoints do not all have the same number of seconds.
fn seconds_per_endpoint(recent: &[Vec<Layers>]) -> usize {
    let Some(first) = recent.first() else {
        return 0;
    };
    for seconds in recent {
        assert_eq!(
            seconds.len(),
            first.len(),
            "the caller passes the same seconds for every endpoint"
        );
    }
    first.len()
}

/// Returns true if `layer` of `endpoint` stood out from its peers in every
/// one of the seconds.
fn is_slow_in_every_second(recent: &[Vec<Layers>], endpoint: usize, layer: Band) -> bool {
    for second in 0..recent[endpoint].len() {
        if !is_slow_in_second(recent, endpoint, second, layer) {
            return false;
        }
    }
    true
}

/// Returns true if `layer` of `endpoint` stood out from its peers in one
/// second.
fn is_slow_in_second(recent: &[Vec<Layers>], endpoint: usize, second: usize, layer: Band) -> bool {
    let Some(own) = thickness_of(&recent[endpoint][second], layer) else {
        return false;
    };
    let mut peers = Vec::with_capacity(recent.len() - 1);
    for (peer, seconds) in recent.iter().enumerate() {
        if peer == endpoint {
            continue;
        }
        if let Some(value) = thickness_of(&seconds[second], layer) {
            peers.push(value);
        }
    }
    // The rule needs three endpoints so that one can be compared with a
    // group. In a second in which only one peer has a value there is no
    // group.
    if peers.len() + 1 < MIN_ENDPOINTS {
        return false;
    }
    let peer_median = median_of_peers(&mut peers);
    own > peer_median * SLOW_FACTOR && own >= peer_median + SLOW_MARGIN
}

/// Returns the thickness of one layer, if it is known.
fn thickness_of(layers: &Layers, layer: Band) -> Option<Duration> {
    match layer {
        Band::Network => layers.network,
        Band::Rpc => layers.rpc,
        Band::Metadata => layers.metadata,
        // Latency that could not be given to a layer says nothing about
        // any layer.
        Band::Unknown => None,
    }
}

/// Returns the median of what the peers measured: the middle one of
/// `values`, or the mean of the two in the middle if their number is even.
/// Sorts the slice.
///
/// The median of a probe's latencies is always a latency that was observed
/// and never a mean of two, so that no figure shown is a latency that
/// nobody measured. This median is not shown. It is the level an endpoint
/// is compared with, and among an even number of peers no single one is in
/// the middle. A run of three endpoints gives each of them two peers: the
/// lower of the two would compare an endpoint with its fastest peer alone,
/// and the mean lets both count.
///
/// # Panics
///
/// Panics if `values` is empty.
fn median_of_peers(values: &mut [Duration]) -> Duration {
    assert!(!values.is_empty(), "the median of nothing is not defined");
    values.sort_unstable();
    let middle = values.len() / 2;
    if values.len() % 2 == 1 {
        values[middle]
    } else {
        (values[middle - 1] + values[middle]) / 2
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn micros(value: u64) -> Duration {
        Duration::from_micros(value)
    }

    /// The layers of a healthy endpoint: a network layer of 90, an RPC
    /// layer of 50 and a metadata layer of 170 microseconds.
    const HEALTHY: Layers = Layers {
        network: Some(Duration::from_micros(90)),
        rpc: Some(Duration::from_micros(50)),
        metadata: Some(Duration::from_micros(170)),
    };

    /// Healthy layers, but for an RPC layer of `rpc` microseconds.
    fn with_rpc(rpc: u64) -> Layers {
        Layers {
            rpc: Some(micros(rpc)),
            ..HEALTHY
        }
    }

    /// Healthy layers, but for a metadata layer of `metadata` microseconds.
    fn with_metadata(metadata: u64) -> Layers {
        Layers {
            metadata: Some(micros(metadata)),
            ..HEALTHY
        }
    }

    /// Builds the recent seconds of a run: every endpoint is healthy in
    /// every second, except that the layers of the last endpoint are
    /// `odd_one` in the seconds listed in `odd_seconds`.
    fn recent_seconds(
        endpoints: usize,
        odd_one: Layers,
        odd_seconds: &[usize],
    ) -> Vec<Vec<Layers>> {
        let mut recent = vec![vec![HEALTHY; SLOW_SECONDS]; endpoints];
        for &second in odd_seconds {
            recent[endpoints - 1][second] = odd_one;
        }
        recent
    }

    const EVERY_SECOND: [usize; SLOW_SECONDS] = [0, 1, 2, 3, 4];

    #[test]
    fn the_median_of_peers_is_the_middle_value_or_the_mean_of_the_middle_two() {
        assert_eq!(median_of_peers(&mut [micros(7)]), micros(7));
        assert_eq!(median_of_peers(&mut [micros(30), micros(10)]), micros(20));
        assert_eq!(
            median_of_peers(&mut [micros(30), micros(10), micros(500)]),
            micros(30)
        );
        assert_eq!(
            median_of_peers(&mut [micros(40), micros(10), micros(500), micros(20)]),
            micros(30)
        );
    }

    #[test]
    fn with_two_peers_an_endpoint_is_compared_with_both_of_them() {
        // RPC layers of 50, 300 and 830. Next to the faster of its peers
        // alone, the endpoint at 300 would be slow as well. Next to the
        // mean of 50 and 830 it is not.
        let mut recent = recent_seconds(3, with_rpc(830), &EVERY_SECOND);
        recent[1] = vec![with_rpc(300); SLOW_SECONDS];
        assert_eq!(slow_layers(&recent), [vec![], vec![], vec![Band::Rpc]]);
    }

    #[test]
    fn a_layer_far_above_its_peers_for_five_seconds_is_slow() {
        // RPC at 0.83 ms next to peers at 0.05 ms.
        let recent = recent_seconds(3, with_rpc(830), &EVERY_SECOND);
        assert_eq!(
            slow_layers(&recent),
            [vec![], vec![], vec![Band::Rpc]],
            "only the RPC layer of the third endpoint stands out"
        );
    }

    #[test]
    fn four_seconds_in_a_row_are_not_enough() {
        let recent = recent_seconds(3, with_rpc(830), &[1, 2, 3, 4]);
        assert_eq!(slow_layers(&recent), [vec![], vec![], vec![]]);
    }

    #[test]
    fn one_normal_second_in_the_middle_breaks_the_run() {
        let recent = recent_seconds(3, with_rpc(830), &[0, 1, 3, 4]);
        assert_eq!(slow_layers(&recent), [vec![], vec![], vec![]]);
    }

    #[test]
    fn exactly_three_times_the_peers_is_not_more_than_three_times() {
        // Peers have a metadata layer of 170. Three times that is 510.
        let at_the_limit = recent_seconds(3, with_metadata(510), &EVERY_SECOND);
        assert_eq!(slow_layers(&at_the_limit)[2], Vec::<Band>::new());
        let just_above = recent_seconds(3, with_metadata(511), &EVERY_SECOND);
        assert_eq!(slow_layers(&just_above)[2], [Band::Metadata]);
    }

    #[test]
    fn a_small_layer_must_also_be_a_tenth_of_a_millisecond_above_its_peers() {
        // Peers have an RPC layer of 0.02 ms. An endpoint at 0.11 ms is
        // more than five times that, but only 0.09 ms above it.
        let mut recent = vec![vec![with_rpc(20); SLOW_SECONDS]; 3];
        recent[2] = vec![with_rpc(110); SLOW_SECONDS];
        assert_eq!(slow_layers(&recent)[2], Vec::<Band>::new());
        // At 0.12 ms it is 0.10 ms above, which is enough.
        recent[2] = vec![with_rpc(120); SLOW_SECONDS];
        assert_eq!(slow_layers(&recent)[2], [Band::Rpc]);
    }

    #[test]
    fn two_endpoints_are_too_few_to_call_either_slow() {
        let recent = recent_seconds(2, with_rpc(830), &EVERY_SECOND);
        assert_eq!(slow_layers(&recent), [vec![], vec![]]);
    }

    #[test]
    fn several_layers_of_one_endpoint_can_be_slow_at_once() {
        // A network layer of 900 next to peers at 90, and an RPC layer of
        // 830 next to peers at 50.
        let network_and_rpc = Layers {
            network: Some(micros(900)),
            ..with_rpc(830)
        };
        let recent = recent_seconds(4, network_and_rpc, &EVERY_SECOND);
        assert_eq!(slow_layers(&recent)[3], [Band::Network, Band::Rpc]);
    }

    #[test]
    fn the_median_of_the_peers_is_not_moved_by_one_other_slow_endpoint() {
        // Of five endpoints, two have a slow RPC layer. For each of them
        // the peers are three healthy endpoints and the other slow one, and
        // the median of those four is (50 + 50) / 2.
        let mut recent = recent_seconds(5, with_rpc(830), &EVERY_SECOND);
        recent[0] = vec![with_rpc(700); SLOW_SECONDS];
        let slow = slow_layers(&recent);
        assert_eq!(slow[0], [Band::Rpc]);
        assert_eq!(slow[4], [Band::Rpc]);
        assert_eq!(slow[1], Vec::<Band>::new());
    }

    #[test]
    fn a_layer_without_a_value_is_neither_slow_nor_a_peer() {
        // The third endpoint's RPC layer is unknown in one second, so its
        // run of slow seconds is broken.
        let mut recent = recent_seconds(3, with_rpc(830), &EVERY_SECOND);
        recent[2][2].rpc = None;
        assert_eq!(slow_layers(&recent)[2], Vec::<Band>::new());

        // One peer has no value in one second. That leaves a single peer
        // there, which is no group to stand out from.
        let mut recent = recent_seconds(3, with_rpc(830), &EVERY_SECOND);
        recent[0][2].rpc = None;
        assert_eq!(slow_layers(&recent)[2], Vec::<Band>::new());

        // With four endpoints, two peers are left and the rule still works.
        let mut recent = recent_seconds(4, with_rpc(830), &EVERY_SECOND);
        recent[0][2].rpc = None;
        assert_eq!(slow_layers(&recent)[3], [Band::Rpc]);
    }

    #[test]
    #[should_panic(expected = "the same seconds for every endpoint")]
    fn endpoints_with_different_numbers_of_seconds_are_refused() {
        let mut recent = recent_seconds(3, with_rpc(830), &EVERY_SECOND);
        recent[1].pop();
        slow_layers(&recent);
    }

    #[test]
    fn without_seconds_or_endpoints_nothing_is_slow() {
        assert_eq!(slow_layers(&[]), Vec::<Vec<Band>>::new());
        let no_seconds = vec![Vec::new(); 3];
        assert_eq!(slow_layers(&no_seconds), [vec![], vec![], vec![]]);
    }
}
