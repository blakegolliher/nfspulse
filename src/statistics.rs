//! Statistics over the samples of a run.
//!
//! Everything here is plain computation over [`Sample`] values. Nothing
//! touches a clock, a socket, or the terminal, so every number can be checked
//! in a unit test with a handful of hand-written samples.
//!
//! Latency statistics cover answered probes only. Lost probes and error
//! replies are counted next to them and never enter a latency figure, because
//! a lost probe has no latency: recording it as zero would make an outage
//! look fast, and recording it as the timeout would invent a measurement.

use std::time::Duration;

use hdrhistogram::Histogram;

use crate::endpoint::EndpointId;
use crate::sample::{ProbeKind, ProbeOutcome, Sample};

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
        self.fastest = Some(self.fastest.map_or(latency, |fastest| fastest.min(latency)));
        self.slowest = Some(self.slowest.map_or(latency, |slowest| slowest.max(latency)));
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

    /// Number of probes that were sent late; see
    /// [`LATE_SEND_THRESHOLD`](crate::sample::LATE_SEND_THRESHOLD).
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

    fn answered(milliseconds: u64) -> Sample {
        sample(
            ProbeKind::Null,
            ProbeOutcome::Answered {
                latency: Duration::from_millis(milliseconds),
            },
        )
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
            statistics.record(&answered(milliseconds));
        }
        assert_close(statistics.median(), Duration::from_millis(2));
    }

    #[test]
    fn percentiles_of_one_to_one_hundred_milliseconds() {
        let mut statistics = ProbeStatistics::new(TIMEOUT);
        for milliseconds in 1..=100 {
            statistics.record(&answered(milliseconds));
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
        statistics.record(&answered(10));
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
        let mut late_answer = answered(5);
        late_answer.sent_late = true;
        let mut late_loss = sample(ProbeKind::Null, ProbeOutcome::Lost);
        late_loss.sent_late = true;
        statistics.record(&late_answer);
        statistics.record(&late_loss);
        statistics.record(&answered(5));
        assert_eq!(statistics.late_sends(), 2);
    }

    #[test]
    fn the_999th_percentile_needs_ten_thousand_samples() {
        let mut statistics = ProbeStatistics::new(TIMEOUT);
        for _ in 0..9_999 {
            statistics.record(&answered(1));
        }
        assert_eq!(statistics.percentile_999(), None);

        // The ten-thousandth sample is slow. It is the slowest 0.01%, so the
        // 99.9th percentile is still 1 ms.
        statistics.record(&answered(500));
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
        statistics.record(&answered(3));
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
}
