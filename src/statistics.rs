//! Statistics over the samples of a run: which layer its latency is spent
//! in, and how the latencies of a whole run are spread.
//!
//! Everything here is plain computation over [`Sample`] values and the
//! medians taken from them. Nothing touches a clock, a socket, or the
//! terminal, so every number can be checked in a unit test with a handful of
//! hand-written samples.
//!
//! The module has two parts, in this order.
//!
//! # Layers
//!
//! The three probes reach successively deeper into the server. A handshake
//! is answered by the server's kernel, so it costs a network round trip and
//! little else. A NULL call also passes through the server's RPC layer. A
//! GETATTR call also passes through its metadata path. A layer is what one
//! probe takes beyond the probe before it.
//!
//! The layers come from the median of each kind of probe over a stretch of
//! time, a [`ProbeMedians`]: the whole run for the summary, or a single
//! second in [`history`](crate::history). [`Boundaries`] holds the edges
//! between the layers, and [`Layers`] how thick each layer is.
//!
//! # The statistics of a whole run
//!
//! [`RunStatistics`] takes in every sample of a run. For each kind of probe
//! on each endpoint, a [`ProbeStatistics`] counts the probes and keeps a
//! histogram of their latencies, from which the summary takes its
//! percentiles.
//!
//! Latency statistics cover answered probes only. Lost probes and error
//! replies are counted next to them and never enter a latency figure, because
//! a lost probe has no latency: recording it as zero would make an outage
//! look fast, and recording it as the timeout would invent a measurement.

use std::time::Duration;

use hdrhistogram::Histogram;

use crate::endpoint::EndpointId;
use crate::sample::{ProbeKind, ProbeOutcome, Sample};

/// The median latency of each kind of probe over one stretch of time: the
/// whole run in the summary, or one second on the graph.
///
/// `None` stands for a probe without a single answer in that time, either
/// because it is not part of the run or because every probe was lost.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProbeMedians {
    /// Median time of a TCP handshake with the NFS port.
    pub handshake: Option<Duration>,
    /// Median latency of the NULL probes.
    pub null: Option<Duration>,
    /// Median latency of the GETATTR probes.
    pub getattr: Option<Duration>,
}

/// The upper edge of each layer, measured from zero latency.
///
/// [`Layers`] holds how thick each layer is, which is what the summary
/// prints. The graph stacks the layers on top of each other, so it needs the
/// edges themselves. An edge is `None` when its probe has no median.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Boundaries {
    /// Upper edge of the network layer.
    pub network_top: Option<Duration>,
    /// Upper edge of the RPC layer.
    pub rpc_top: Option<Duration>,
    /// Upper edge of the metadata layer, which is the median of GETATTR.
    pub metadata_top: Option<Duration>,
}

impl Boundaries {
    /// Finds the edges between the layers.
    ///
    /// The upper edge of each layer is the median of its probe, but never
    /// above the edge of the layer over it. Without that limit, noise could
    /// put the median of a shallower probe above that of a deeper one, and
    /// the layer between them would come out negative. With every median
    /// known:
    ///
    /// ```text
    /// metadata_top = getattr
    /// rpc_top      = min(null, metadata_top)
    /// network_top  = min(handshake, rpc_top)
    /// ```
    ///
    /// An edge whose own probe has no median is `None`, and a probe is only
    /// held below the nearest edge above it that is known.
    pub fn from_medians(medians: ProbeMedians) -> Self {
        let metadata_top = medians.getattr;
        let rpc_top = at_most(medians.null, metadata_top);
        // If NULL has no median, the handshake is still held below GETATTR,
        // so that the network layer cannot exceed the whole.
        let network_top = at_most(medians.handshake, rpc_top.or(metadata_top));
        Self {
            network_top,
            rpc_top,
            metadata_top,
        }
    }

    /// Returns the highest edge that is known: the full latency of the
    /// deepest probe that was answered. `None` if no probe was answered.
    pub fn top(&self) -> Option<Duration> {
        self.metadata_top.or(self.rpc_top).or(self.network_top)
    }
}

/// Returns `median`, lowered to `ceiling` if it lies above. A ceiling of
/// `None` means there is no deeper probe to stay below.
fn at_most(median: Option<Duration>, ceiling: Option<Duration>) -> Option<Duration> {
    match (median, ceiling) {
        (Some(median), Some(ceiling)) => Some(median.min(ceiling)),
        (median, None) => median,
        (None, Some(_)) => None,
    }
}

/// An estimate of where the latency of an endpoint goes: how thick each
/// layer is. The text at the top of this module says what the layers are.
///
/// The layers are stacked, so they always add up to the median of the
/// deepest probe that was answered: GETATTR, or NULL when no export is
/// probed.
///
/// These are estimates. Each is a difference between the medians of
/// separate probes sent at different moments, and the handshake travels on
/// a connection of its own, which may take a different path through the
/// network than the RPC connection does.
///
/// A layer is `None` when a probe it rests on has no median. It is never
/// reported as zero in that case, and its share is never added to another
/// layer, because either would show a measurement that was not made.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Layers {
    /// Time in the network: the handshake's median.
    pub network: Option<Duration>,
    /// Time in the server's RPC layer: what NULL takes beyond the handshake.
    pub rpc: Option<Duration>,
    /// Time in the server's metadata path: what GETATTR takes beyond NULL.
    pub metadata: Option<Duration>,
}

impl Layers {
    /// Divides the latency into layers. See [`Boundaries::from_medians`] for
    /// how the edges between them are found.
    pub fn from_medians(medians: ProbeMedians) -> Self {
        Self::from_boundaries(Boundaries::from_medians(medians))
    }

    /// Returns the thickness of each layer between the given edges.
    pub fn from_boundaries(boundaries: Boundaries) -> Self {
        Self {
            network: boundaries.network_top,
            rpc: thickness(boundaries.network_top, boundaries.rpc_top),
            metadata: thickness(boundaries.rpc_top, boundaries.metadata_top),
        }
    }
}

/// Returns the distance between the two edges of a layer, or `None` if
/// either edge is unknown.
fn thickness(bottom: Option<Duration>, top: Option<Duration>) -> Option<Duration> {
    // `at_most` has made sure that the top is not below the bottom, so the
    // subtraction cannot go below zero.
    Some(top?.saturating_sub(bottom?))
}

/// Decimal digits of precision the latency histograms keep. Three digits put
/// every reported percentile within 0.1% of the true value, which is far
/// finer than the run-to-run variation of any network.
const HISTOGRAM_SIGNIFICANT_DIGITS: u8 = 3;

/// Fewest answered probes for which a 99.9th percentile means anything.
///
/// The 99.9th percentile is set by the slowest 0.1% of the samples. Below
/// 10,000 samples that is fewer than ten probes, and a figure resting on so
/// few would mostly be noise.
pub const MIN_SAMPLES_FOR_P999: u64 = 10_000;

/// Statistics of one kind of probe on one endpoint, over the whole run.
#[derive(Debug, Clone)]
pub struct ProbeStatistics {
    /// Latencies of the answered probes, in nanoseconds.
    latencies: Histogram<u64>,
    /// The histogram rounds values, so the exact extremes are kept as well.
    fastest: Option<Duration>,
    slowest: Option<Duration>,
    probes: u64,
    lost: u64,
    error_replies: u64,
    late_sends: u64,
}

impl ProbeStatistics {
    /// Creates empty statistics for probes that are declared lost after
    /// `timeout`. No answered probe can have a latency above the timeout, so
    /// the timeout bounds the histogram.
    pub fn new(timeout: Duration) -> Self {
        // The histogram insists on an upper bound of at least twice its lower
        // bound of one nanosecond.
        let highest_latency = nanoseconds(timeout).max(2);
        let latencies =
            Histogram::new_with_bounds(1, highest_latency, HISTOGRAM_SIGNIFICANT_DIGITS).expect(
                "the bounds satisfy the histogram's rules: low is 1, high is at least 2, and \
                 the precision is between 0 and 5 digits",
            );
        Self {
            latencies,
            fastest: None,
            slowest: None,
            probes: 0,
            lost: 0,
            error_replies: 0,
            late_sends: 0,
        }
    }

    /// Adds one sample.
    pub fn record(&mut self, sample: &Sample) {
        self.probes += 1;
        if sample.sent_late {
            self.late_sends += 1;
        }
        match sample.outcome {
            ProbeOutcome::Answered { latency } => self.record_latency(latency),
            ProbeOutcome::Lost => self.lost += 1,
            ProbeOutcome::ErrorReply => self.error_replies += 1,
        }
    }

    fn record_latency(&mut self, latency: Duration) {
        // A latency above the histogram's bound cannot occur, because such a
        // probe is lost. Saturating keeps the count right even if it did.
        self.latencies.saturating_record(nanoseconds(latency));
        self.fastest = match self.fastest {
            Some(fastest) => Some(fastest.min(latency)),
            None => Some(latency),
        };
        self.slowest = match self.slowest {
            Some(slowest) => Some(slowest.max(latency)),
            None => Some(latency),
        };
    }

    /// Number of probes that were scheduled, whatever became of them.
    pub fn probes(&self) -> u64 {
        self.probes
    }

    /// Number of probes that were answered in time and without an error.
    pub fn answered(&self) -> u64 {
        self.latencies.len()
    }

    /// Number of probes that were lost.
    pub fn lost(&self) -> u64 {
        self.lost
    }

    /// Number of probes that the server answered with a refusal or an error.
    pub fn error_replies(&self) -> u64 {
        self.error_replies
    }

    /// Number of probes that count as late sends; see
    /// [`Sample::sent_late`](crate::sample::Sample::sent_late).
    pub fn late_sends(&self) -> u64 {
        self.late_sends
    }

    /// The lowest latency of any answered probe, or `None` if none was
    /// answered.
    pub fn fastest(&self) -> Option<Duration> {
        self.fastest
    }

    /// The highest latency of any answered probe, or `None` if none was
    /// answered.
    pub fn slowest(&self) -> Option<Duration> {
        self.slowest
    }

    /// Returns the latency at the given percentile, between 0 and 100, of the
    /// answered probes, or `None` if none was answered.
    ///
    /// The percentile is found by the nearest-rank method: it is the smallest
    /// recorded latency such that at least `percentile` percent of the
    /// latencies are no larger. The result is therefore a latency that was
    /// really observed, to within the histogram's 0.1% precision, and never
    /// an average of two.
    pub fn percentile(&self, percentile: f64) -> Option<Duration> {
        let slowest = self.slowest?;
        let value = Duration::from_nanos(self.latencies.value_at_quantile(percentile / 100.0));
        // The histogram reports the upper edge of the bucket a value fell in,
        // which for the last bucket can lie just above the true maximum.
        Some(value.min(slowest))
    }

    /// Returns the median latency of the answered probes, or `None` if none
    /// was answered.
    pub fn median(&self) -> Option<Duration> {
        self.percentile(50.0)
    }

    /// Returns the 99.9th percentile, or `None` if fewer than
    /// [`MIN_SAMPLES_FOR_P999`] probes were answered.
    pub fn percentile_999(&self) -> Option<Duration> {
        if self.answered() < MIN_SAMPLES_FOR_P999 {
            return None;
        }
        self.percentile(99.9)
    }
}

/// Converts a duration to whole nanoseconds, saturating after 584 years.
fn nanoseconds(duration: Duration) -> u64 {
    u64::try_from(duration.as_nanos()).unwrap_or(u64::MAX)
}

/// Statistics of every kind of probe on one endpoint.
#[derive(Debug, Clone)]
pub struct EndpointStatistics {
    handshake: ProbeStatistics,
    null: ProbeStatistics,
    getattr: ProbeStatistics,
}

impl EndpointStatistics {
    fn new(timeout: Duration) -> Self {
        Self {
            handshake: ProbeStatistics::new(timeout),
            null: ProbeStatistics::new(timeout),
            getattr: ProbeStatistics::new(timeout),
        }
    }

    /// Returns the statistics of one kind of probe.
    pub fn probe(&self, kind: ProbeKind) -> &ProbeStatistics {
        match kind {
            ProbeKind::Handshake => &self.handshake,
            ProbeKind::Null => &self.null,
            ProbeKind::Getattr => &self.getattr,
        }
    }

    /// Returns the layers of this endpoint over the whole run, computed from
    /// the median of each kind of probe.
    pub fn layers(&self) -> Layers {
        Layers::from_medians(ProbeMedians {
            handshake: self.handshake.median(),
            null: self.null.median(),
            getattr: self.getattr.median(),
        })
    }

    fn probe_mut(&mut self, kind: ProbeKind) -> &mut ProbeStatistics {
        match kind {
            ProbeKind::Handshake => &mut self.handshake,
            ProbeKind::Null => &mut self.null,
            ProbeKind::Getattr => &mut self.getattr,
        }
    }
}

/// Statistics of a whole run: every kind of probe on every endpoint.
#[derive(Debug, Clone)]
pub struct RunStatistics {
    endpoints: Vec<EndpointStatistics>,
}

impl RunStatistics {
    /// Creates empty statistics for `endpoint_count` endpoints, whose probes
    /// are declared lost after `timeout`.
    pub fn new(endpoint_count: usize, timeout: Duration) -> Self {
        Self {
            endpoints: vec![EndpointStatistics::new(timeout); endpoint_count],
        }
    }

    /// Adds one sample to the statistics of its endpoint and probe kind.
    ///
    /// # Panics
    ///
    /// Panics if the sample names an endpoint beyond `endpoint_count`. Probing
    /// threads are created from the same endpoint list as these statistics,
    /// so that would be a bug.
    pub fn record(&mut self, sample: &Sample) {
        let endpoint = self
            .endpoints
            .get_mut(sample.endpoint.0)
            .expect("samples only come from threads started for a known endpoint");
        endpoint.probe_mut(sample.kind).record(sample);
    }

    /// Returns the statistics of one endpoint.
    ///
    /// # Panics
    ///
    /// Panics if `endpoint` is beyond the `endpoint_count` given to
    /// [`RunStatistics::new`], which would be a bug in the caller.
    pub fn endpoint(&self, endpoint: EndpointId) -> &EndpointStatistics {
        self.endpoints.get(endpoint.0).expect(
            "endpoint identifiers are indexes into the list these statistics were sized for",
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Builds medians from microseconds. `None` is a probe without answers.
    fn medians(handshake: Option<u64>, null: Option<u64>, getattr: Option<u64>) -> ProbeMedians {
        ProbeMedians {
            handshake: handshake.map(Duration::from_micros),
            null: null.map(Duration::from_micros),
            getattr: getattr.map(Duration::from_micros),
        }
    }

    /// Builds the expected layers from microseconds.
    fn layers(network: Option<u64>, rpc: Option<u64>, metadata: Option<u64>) -> Layers {
        Layers {
            network: network.map(Duration::from_micros),
            rpc: rpc.map(Duration::from_micros),
            metadata: metadata.map(Duration::from_micros),
        }
    }

    #[test]
    fn boundaries_are_the_medians_held_in_order() {
        // NULL at 900 lies above GETATTR at 700 and is lowered to it. The
        // handshake at 100 is below both and stays.
        let boundaries = Boundaries::from_medians(medians(Some(100), Some(900), Some(700)));
        assert_eq!(
            boundaries,
            Boundaries {
                network_top: Some(Duration::from_micros(100)),
                rpc_top: Some(Duration::from_micros(700)),
                metadata_top: Some(Duration::from_micros(700)),
            }
        );
    }

    #[test]
    fn the_top_boundary_is_the_deepest_probe_with_a_median() {
        let top = |medians: ProbeMedians| Boundaries::from_medians(medians).top();
        assert_eq!(
            top(medians(Some(100), Some(300), Some(700))),
            Some(Duration::from_micros(700))
        );
        assert_eq!(
            top(medians(Some(100), Some(300), None)),
            Some(Duration::from_micros(300))
        );
        assert_eq!(
            top(medians(Some(100), None, None)),
            Some(Duration::from_micros(100))
        );
        assert_eq!(top(medians(None, None, None)), None);
    }

    #[test]
    fn layers_are_the_steps_between_the_medians() {
        // Handshake 100, NULL 300, GETATTR 700: the steps are 100, 200, 400,
        // and they add up to the GETATTR median.
        assert_eq!(
            Layers::from_medians(medians(Some(100), Some(300), Some(700))),
            layers(Some(100), Some(200), Some(400))
        );
    }

    #[test]
    fn a_null_median_above_getattr_leaves_no_metadata_layer() {
        // NULL 900 is held down to GETATTR 700, so RPC is 700 - 100 and the
        // layers still add up to 700.
        assert_eq!(
            Layers::from_medians(medians(Some(100), Some(900), Some(700))),
            layers(Some(100), Some(600), Some(0))
        );
    }

    #[test]
    fn a_handshake_median_above_null_leaves_no_rpc_layer() {
        // The handshake's 500 is held down to NULL 300.
        assert_eq!(
            Layers::from_medians(medians(Some(500), Some(300), Some(700))),
            layers(Some(300), Some(0), Some(400))
        );
    }

    #[test]
    fn medians_in_reverse_order_put_everything_in_the_network_layer() {
        // Both shallower probes are held down to GETATTR 1000.
        assert_eq!(
            Layers::from_medians(medians(Some(2000), Some(1500), Some(1000))),
            layers(Some(1000), Some(0), Some(0))
        );
    }

    #[test]
    fn without_getattr_there_are_two_layers() {
        assert_eq!(
            Layers::from_medians(medians(Some(100), Some(300), None)),
            layers(Some(100), Some(200), None)
        );
        // The handshake's 500 is held down to NULL 300.
        assert_eq!(
            Layers::from_medians(medians(Some(500), Some(300), None)),
            layers(Some(300), Some(0), None)
        );
    }

    #[test]
    fn a_missing_handshake_median_leaves_network_and_rpc_unknown() {
        // Where the network ends and RPC begins is unknown, so neither has a
        // size. Metadata rests on NULL and GETATTR only.
        assert_eq!(
            Layers::from_medians(medians(None, Some(300), Some(700))),
            layers(None, None, Some(400))
        );
    }

    #[test]
    fn a_missing_null_median_leaves_rpc_and_metadata_unknown() {
        assert_eq!(
            Layers::from_medians(medians(Some(100), None, Some(700))),
            layers(Some(100), None, None)
        );
        // Even without NULL, the network layer cannot exceed the whole.
        assert_eq!(
            Layers::from_medians(medians(Some(900), None, Some(700))),
            layers(Some(700), None, None)
        );
    }

    #[test]
    fn no_medians_mean_no_layers() {
        assert_eq!(
            Layers::from_medians(medians(None, None, None)),
            layers(None, None, None)
        );
        assert_eq!(
            Layers::from_medians(medians(Some(100), None, None)),
            layers(Some(100), None, None)
        );
    }

    const TIMEOUT: Duration = Duration::from_secs(2);

    fn sample(kind: ProbeKind, outcome: ProbeOutcome) -> Sample {
        Sample {
            endpoint: EndpointId(0),
            kind,
            scheduled_at: Duration::ZERO,
            sent_late: false,
            outcome,
        }
    }

    /// A NULL probe that was answered after `latency`.
    fn answered(latency: Duration) -> Sample {
        sample(ProbeKind::Null, ProbeOutcome::Answered { latency })
    }

    fn millis(value: u64) -> Duration {
        Duration::from_millis(value)
    }

    /// Asserts that `actual` is within the histogram's 0.1% of `expected`.
    fn assert_close(actual: Option<Duration>, expected: Duration) {
        let actual = actual.expect("a latency was expected");
        let difference = actual.abs_diff(expected);
        assert!(
            difference <= expected / 1000,
            "{actual:?} is not within 0.1% of {expected:?}"
        );
    }

    #[test]
    fn empty_statistics_have_no_latencies() {
        let statistics = ProbeStatistics::new(TIMEOUT);
        assert_eq!(statistics.probes(), 0);
        assert_eq!(statistics.answered(), 0);
        assert_eq!(statistics.median(), None);
        assert_eq!(statistics.percentile(99.0), None);
        assert_eq!(statistics.fastest(), None);
        assert_eq!(statistics.slowest(), None);
    }

    #[test]
    fn the_median_is_the_nearest_rank_and_not_an_average() {
        // Sorted: 1, 2, 3, 4 ms. Half of four samples is two, so the median
        // is the second smallest, 2 ms, and not the average 2.5 ms.
        let mut statistics = ProbeStatistics::new(TIMEOUT);
        for milliseconds in [4, 1, 3, 2] {
            statistics.record(&answered(millis(milliseconds)));
        }
        assert_close(statistics.median(), Duration::from_millis(2));
    }

    #[test]
    fn percentiles_of_one_to_one_hundred_milliseconds() {
        let mut statistics = ProbeStatistics::new(TIMEOUT);
        for milliseconds in 1..=100 {
            statistics.record(&answered(millis(milliseconds)));
        }
        assert_close(statistics.median(), Duration::from_millis(50));
        assert_close(statistics.percentile(90.0), Duration::from_millis(90));
        assert_close(statistics.percentile(99.0), Duration::from_millis(99));
        assert_close(statistics.percentile(100.0), Duration::from_millis(100));
        assert_eq!(statistics.fastest(), Some(Duration::from_millis(1)));
        assert_eq!(statistics.slowest(), Some(Duration::from_millis(100)));
    }

    #[test]
    fn a_percentile_never_exceeds_the_exact_maximum() {
        let mut statistics = ProbeStatistics::new(TIMEOUT);
        // 1,234,567 ns falls inside a histogram bucket whose upper edge is
        // above it.
        let latency = Duration::from_nanos(1_234_567);
        statistics.record(&sample(ProbeKind::Null, ProbeOutcome::Answered { latency }));
        assert_eq!(statistics.percentile(100.0), Some(latency));
        assert_eq!(statistics.median(), Some(latency));
    }

    #[test]
    fn lost_probes_and_error_replies_are_counted_but_have_no_latency() {
        let mut statistics = ProbeStatistics::new(TIMEOUT);
        statistics.record(&answered(millis(10)));
        statistics.record(&sample(ProbeKind::Null, ProbeOutcome::Lost));
        statistics.record(&sample(ProbeKind::Null, ProbeOutcome::Lost));
        statistics.record(&sample(ProbeKind::Null, ProbeOutcome::ErrorReply));

        assert_eq!(statistics.probes(), 4);
        assert_eq!(statistics.answered(), 1);
        assert_eq!(statistics.lost(), 2);
        assert_eq!(statistics.error_replies(), 1);
        // Had the losses been recorded as zero, the median would be zero and
        // the fastest latency too.
        assert_close(statistics.median(), Duration::from_millis(10));
        assert_eq!(statistics.fastest(), Some(Duration::from_millis(10)));
    }

    #[test]
    fn statistics_with_only_lost_probes_report_no_latency() {
        let mut statistics = ProbeStatistics::new(TIMEOUT);
        statistics.record(&sample(ProbeKind::Null, ProbeOutcome::Lost));
        assert_eq!(statistics.lost(), 1);
        assert_eq!(statistics.median(), None);
    }

    #[test]
    fn late_sends_are_counted_whatever_the_outcome() {
        let mut statistics = ProbeStatistics::new(TIMEOUT);
        let mut late_answer = answered(millis(5));
        late_answer.sent_late = true;
        let mut late_loss = sample(ProbeKind::Null, ProbeOutcome::Lost);
        late_loss.sent_late = true;
        statistics.record(&late_answer);
        statistics.record(&late_loss);
        statistics.record(&answered(millis(5)));
        assert_eq!(statistics.late_sends(), 2);
    }

    #[test]
    fn the_999th_percentile_needs_ten_thousand_samples() {
        let mut statistics = ProbeStatistics::new(TIMEOUT);
        for _ in 0..9_999 {
            statistics.record(&answered(millis(1)));
        }
        assert_eq!(statistics.percentile_999(), None);

        // The ten-thousandth sample is slow. It is the slowest 0.01%, so the
        // 99.9th percentile is still 1 ms.
        statistics.record(&answered(millis(500)));
        assert_close(statistics.percentile_999(), Duration::from_millis(1));
    }

    #[test]
    fn a_latency_at_the_timeout_is_recorded() {
        let mut statistics = ProbeStatistics::new(TIMEOUT);
        statistics.record(&sample(
            ProbeKind::Null,
            ProbeOutcome::Answered { latency: TIMEOUT },
        ));
        assert_eq!(statistics.answered(), 1);
        assert_eq!(statistics.slowest(), Some(TIMEOUT));
    }

    #[test]
    fn run_statistics_keep_endpoints_and_probe_kinds_apart() {
        let mut statistics = RunStatistics::new(2, TIMEOUT);
        let mut getattr_on_second = sample(
            ProbeKind::Getattr,
            ProbeOutcome::Answered {
                latency: Duration::from_millis(7),
            },
        );
        getattr_on_second.endpoint = EndpointId(1);
        statistics.record(&answered(millis(3)));
        statistics.record(&getattr_on_second);

        let first = statistics.endpoint(EndpointId(0));
        let second = statistics.endpoint(EndpointId(1));
        assert_eq!(first.probe(ProbeKind::Null).answered(), 1);
        assert_eq!(first.probe(ProbeKind::Getattr).answered(), 0);
        assert_eq!(second.probe(ProbeKind::Null).answered(), 0);
        assert_close(
            second.probe(ProbeKind::Getattr).median(),
            Duration::from_millis(7),
        );
    }

    #[test]
    fn an_endpoint_computes_its_layers_from_the_medians_of_the_run() {
        let mut statistics = RunStatistics::new(1, TIMEOUT);
        let latencies = [
            (ProbeKind::Handshake, 1),
            (ProbeKind::Null, 3),
            (ProbeKind::Getattr, 7),
        ];
        for (kind, milliseconds) in latencies {
            let latency = Duration::from_millis(milliseconds);
            statistics.record(&sample(kind, ProbeOutcome::Answered { latency }));
        }
        // A lost probe has no latency and must not pull a median down.
        statistics.record(&sample(ProbeKind::Getattr, ProbeOutcome::Lost));

        let layers = statistics.endpoint(EndpointId(0)).layers();
        assert_close(layers.network, Duration::from_millis(1));
        assert_close(layers.rpc, Duration::from_millis(2));
        assert_close(layers.metadata, Duration::from_millis(4));
    }
}
