//! The recent past of one endpoint, second by second.
//!
//! The summary at the end of a run covers the whole run. The live display
//! shows what is happening now, so it needs the samples of the last minute,
//! kept apart by the second they belong to. [`History`] holds them, and turns
//! each second into the [`Column`] that the graph draws for it. The JSON
//! lines are written second by second too, and keep the samples of the
//! seconds they have not written yet in a `History`.
//!
//! How far back a `History` reaches is up to its owner: it keeps every
//! second until it is told to discard it.
//!
//! The seconds of a run are numbered from zero: second `n` begins `n`
//! seconds after the start of the run. A sample belongs to the second in
//! which its probe was scheduled, not the second in which its outcome
//! became known. A reply that takes three seconds is a fact about the
//! moment the request was sent.
//!
//! Like [`statistics`](crate::statistics), everything here is plain
//! computation, without a clock or a terminal.

use std::collections::BTreeMap;
use std::ops::RangeInclusive;
use std::time::Duration;

use crate::sample::{DeepestProbe, ProbeKind, ProbeOutcome, Sample};
use crate::statistics::{Boundaries, Layers, ProbeMedians};

/// Number of seconds the live display covers at most. The display holds its
/// histories to that itself, with [`History::discard_before`].
pub const WINDOW_SECONDS: u64 = 60;

/// The percentile that is the median.
const MEDIAN_PERCENT: usize = 50;

/// The high percentile that the display shows beside the median, as `p99`.
const PERCENTILE_99: usize = 99;

/// The outcomes of the probes of one kind that were scheduled in one second.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ProbeSecond {
    /// Latency of every probe that was answered, in the order the answers
    /// arrived.
    latencies: Vec<Duration>,
    /// Number of probes that were lost.
    lost: u64,
    /// Number of probes that the server answered with a refusal or an error.
    error_replies: u64,
    /// Number of probes, whatever became of them, that count as late sends.
    late_sends: u64,
}

impl ProbeSecond {
    fn record(&mut self, sample: &Sample) {
        match sample.outcome {
            ProbeOutcome::Answered { latency } => self.latencies.push(latency),
            ProbeOutcome::Lost => self.lost += 1,
            ProbeOutcome::ErrorReply => self.error_replies += 1,
        }
        if sample.sent_late {
            self.late_sends += 1;
        }
    }

    /// Returns the latency of every probe that was answered, in the order
    /// the answers arrived.
    pub fn latencies(&self) -> &[Duration] {
        &self.latencies
    }

    /// Returns the number of probes that were answered.
    pub fn answered(&self) -> u64 {
        count(self.latencies.len())
    }

    /// Returns the number of probes that were lost.
    pub fn lost(&self) -> u64 {
        self.lost
    }

    /// Returns the number of probes that the server answered with a refusal
    /// or an error.
    pub fn error_replies(&self) -> u64 {
        self.error_replies
    }

    /// Returns the number of probes that were sent late.
    pub fn late_sends(&self) -> u64 {
        self.late_sends
    }

    /// Returns the number of probes whose outcome is known.
    pub fn probes(&self) -> u64 {
        self.answered() + self.lost + self.error_replies
    }

    /// Returns the lowest latency of the answered probes, or `None` if none
    /// was answered.
    pub fn fastest(&self) -> Option<Duration> {
        self.latencies.iter().min().copied()
    }

    /// Returns the median latency of the answered probes, or `None` if none
    /// was answered.
    pub fn median(&self) -> Option<Duration> {
        let mut sorted = self.latencies.clone();
        sorted.sort_unstable();
        nearest_rank(&sorted, MEDIAN_PERCENT)
    }

    /// Returns the highest latency of the answered probes, or `None` if
    /// none was answered.
    pub fn slowest(&self) -> Option<Duration> {
        self.latencies.iter().max().copied()
    }

    /// Returns true if at least one probe has an outcome and none of them
    /// was answered.
    pub fn is_unanswered(&self) -> bool {
        self.latencies.is_empty() && self.probes() > 0
    }
}

/// Everything known about one second of one endpoint.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Second {
    handshake: ProbeSecond,
    null: ProbeSecond,
    getattr: ProbeSecond,
}

impl Second {
    /// Returns the outcomes of one kind of probe.
    pub fn probe(&self, kind: ProbeKind) -> &ProbeSecond {
        match kind {
            ProbeKind::Handshake => &self.handshake,
            ProbeKind::Null => &self.null,
            ProbeKind::Getattr => &self.getattr,
        }
    }

    fn probe_mut(&mut self, kind: ProbeKind) -> &mut ProbeSecond {
        match kind {
            ProbeKind::Handshake => &mut self.handshake,
            ProbeKind::Null => &mut self.null,
            ProbeKind::Getattr => &mut self.getattr,
        }
    }

    /// Returns the edges between the layers in this second, from the median
    /// of each kind of probe.
    pub fn boundaries(&self) -> Boundaries {
        Boundaries::from_medians(ProbeMedians {
            handshake: self.handshake.median(),
            null: self.null.median(),
            getattr: self.getattr.median(),
        })
    }

    /// Returns the layers of this second: how much latency lies between
    /// each pair of neighboring edges of [`Second::boundaries`].
    pub fn layers(&self) -> Layers {
        Layers::from_boundaries(self.boundaries())
    }
}

/// What a stretch of a column stands for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Band {
    /// Time in the network.
    Network,
    /// Time in the server's RPC layer.
    Rpc,
    /// Time in the server's metadata path.
    Metadata,
    /// Time that was measured but cannot be given to one layer, because the
    /// probe that would mark the edge between two layers has no median in
    /// this second. A single lost handshake is enough: the NULL probes then
    /// still say how long network and RPC layer took together, but not how
    /// much of it was network.
    Unknown,
}

impl Band {
    /// Returns the name of the band, as the legend of the display shows it.
    pub fn name(self) -> &'static str {
        match self {
            Band::Network => "network",
            Band::Rpc => "rpc",
            Band::Metadata => "metadata",
            Band::Unknown => "unknown",
        }
    }

    /// Returns the name of the band in fewer letters, for the places of the
    /// display that are short of room.
    pub fn short_name(self) -> &'static str {
        match self {
            Band::Network => "net",
            Band::Rpc => "rpc",
            Band::Metadata => "meta",
            Band::Unknown => "unknown",
        }
    }
}

/// One band of a column: what it stands for and how much latency it covers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Segment {
    /// What the band stands for.
    pub band: Band,
    /// The latency the band covers.
    pub thickness: Duration,
}

/// What the graph shows for one second of one endpoint.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Column {
    /// The bands of the column, from the bottom up. Empty if no probe was
    /// answered in this second.
    pub segments: Vec<Segment>,
    /// True if the deepest probe of the run was sent in this second and not
    /// one of them was answered. The column's full height is that probe's
    /// median, so the height of such a column is not known. Whatever the
    /// shallower probes measured is still in `segments`, but the column must
    /// not pass for a fast second.
    pub is_unanswered: bool,
}

impl Column {
    /// Builds the column of a second of a run with the given deepest probe.
    pub fn from_second(second: &Second, deepest_probe: DeepestProbe) -> Self {
        Self {
            segments: segments_between(second.boundaries()),
            is_unanswered: second.probe(deepest_probe.kind()).is_unanswered(),
        }
    }

    /// Returns the height of the column: the sum of its bands.
    pub fn height(&self) -> Duration {
        let mut height = Duration::ZERO;
        for segment in &self.segments {
            height += segment.thickness;
        }
        height
    }

    /// Returns the band that makes up the most of the column's latency, or
    /// `None` for a column without a latency. Of two bands of the same
    /// thickness it is the lower one.
    ///
    /// Where the graph has room for one band only, this is the one it shows.
    pub fn thickest_band(&self) -> Option<Band> {
        let mut thickest = self.segments.first()?;
        for segment in &self.segments {
            if segment.thickness > thickest.thickness {
                thickest = segment;
            }
        }
        Some(thickest.band)
    }

    /// Returns true if nothing at all is known about the second, which the
    /// graph shows as a blank column.
    pub fn is_blank(&self) -> bool {
        self.segments.is_empty() && !self.is_unanswered
    }
}

/// Turns the edges between layers into the bands of a column.
///
/// A band gets its layer's name only if the edge below it is known too.
/// Above an unknown edge, the stretch up to the next known edge covers two
/// layers whose shares cannot be told apart, and becomes one
/// [`Band::Unknown`]. Giving it to either layer would draw a measurement
/// that was not made.
///
/// A band without thickness is left out. That is a layer whose two edges
/// are the same latency, so there is nothing of it to draw.
fn segments_between(boundaries: Boundaries) -> Vec<Segment> {
    let upper_edges = [
        (Band::Network, boundaries.network_top),
        (Band::Rpc, boundaries.rpc_top),
        (Band::Metadata, boundaries.metadata_top),
    ];
    let mut segments = Vec::new();
    // The highest edge passed so far, which the next band stands on.
    let mut floor = Duration::ZERO;
    // Whether `floor` is the lower edge of the layer whose turn it is. Zero
    // latency is the lower edge of the network layer, and it is always
    // known.
    let mut edge_below_is_known = true;
    for (layer, top) in upper_edges {
        let Some(top) = top else {
            edge_below_is_known = false;
            continue;
        };
        let thickness = top.saturating_sub(floor);
        if !thickness.is_zero() {
            segments.push(Segment {
                band: if edge_below_is_known {
                    layer
                } else {
                    Band::Unknown
                },
                thickness,
            });
        }
        floor = top;
        edge_below_is_known = true;
    }
    segments
}

/// Numbers that describe a stretch of several seconds of one endpoint, for
/// the title and the foot of its panel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WindowSummary {
    /// Median latency of the deepest probe.
    pub median: Option<Duration>,
    /// 99th percentile of the latency of the deepest probe.
    pub percentile_99: Option<Duration>,
    /// The layers, from the median of each kind of probe over the stretch.
    pub layers: Layers,
    /// Number of probes of any kind whose outcome is known.
    pub probes: u64,
    /// Number of those probes that were lost.
    pub lost: u64,
    /// Number of those probes that the server answered with an error.
    pub error_replies: u64,
}

impl WindowSummary {
    /// Returns the share of the probes that were lost, in percent, or `None`
    /// if no probe has an outcome yet.
    pub fn loss_percent(&self) -> Option<f64> {
        if self.probes == 0 {
            return None;
        }
        // Counts of probes in a minute are far below the 2^53 up to which a
        // floating-point number holds whole numbers exactly.
        Some(self.lost as f64 * 100.0 / self.probes as f64)
    }
}

/// The samples of one endpoint, kept apart by the second in which their
/// probes were scheduled.
///
/// A history has no limit of its own: it keeps every second until its owner
/// calls [`History::discard_before`]. The live display discards the seconds
/// it has no use for, which holds it to about [`WINDOW_SECONDS`] seconds.
/// The JSON lines discard each second once it is written.
#[derive(Debug, Clone)]
pub struct History {
    deepest_probe: DeepestProbe,
    /// The seconds that have at least one sample, by their number: second
    /// `n` begins `n` seconds after the start of the run.
    seconds: BTreeMap<u64, Second>,
    /// Number of the oldest second still kept. The owner has discarded the
    /// seconds before it, so a sample that arrives for one of them is not
    /// stored.
    oldest_kept: u64,
}

impl History {
    /// Creates an empty history for a run with the given deepest probe.
    pub fn new(deepest_probe: DeepestProbe) -> Self {
        Self {
            deepest_probe,
            seconds: BTreeMap::new(),
            oldest_kept: 0,
        }
    }

    /// Adds a sample to the second in which its probe was scheduled.
    ///
    /// A sample for a second that [`History::discard_before`] has already
    /// dropped is ignored. In the live display that can only happen to a
    /// probe whose outcome took longer to arrive than the window is long,
    /// and its second has left the display by then. The statistics of the
    /// whole run still count it.
    pub fn record(&mut self, sample: &Sample) {
        let number = second_of(sample.scheduled_at);
        if number < self.oldest_kept {
            return;
        }
        self.seconds
            .entry(number)
            .or_default()
            .probe_mut(sample.kind)
            .record(sample);
    }

    /// Returns the probe that reaches furthest into the server in this run.
    pub fn deepest_probe(&self) -> DeepestProbe {
        self.deepest_probe
    }

    /// Returns everything known about the second with the given number, or
    /// `None` if no probe scheduled in it has an outcome yet.
    pub fn second(&self, number: u64) -> Option<&Second> {
        self.seconds.get(&number)
    }

    /// Forgets every second before the one with the given number.
    pub fn discard_before(&mut self, number: u64) {
        if number <= self.oldest_kept {
            return;
        }
        self.oldest_kept = number;
        self.seconds = self.seconds.split_off(&number);
    }

    /// Returns the layers of the second with the given number, computed
    /// from the medians of that second alone. A second without samples has
    /// no layers.
    pub fn layers_of(&self, number: u64) -> Layers {
        match self.seconds.get(&number) {
            Some(second) => second.layers(),
            None => Layers {
                network: None,
                rpc: None,
                metadata: None,
            },
        }
    }

    /// Returns one column for every second of `seconds`, oldest first.
    pub fn columns(&self, seconds: RangeInclusive<u64>) -> Vec<Column> {
        let mut columns = Vec::new();
        for number in seconds {
            let column = match self.seconds.get(&number) {
                Some(second) => Column::from_second(second, self.deepest_probe),
                None => Column::default(),
            };
            columns.push(column);
        }
        columns
    }

    /// Summarizes the given seconds in a few numbers.
    ///
    /// The percentiles come from the raw latencies of those seconds, sorted,
    /// so they are exact.
    pub fn summarize(&self, seconds: RangeInclusive<u64>) -> WindowSummary {
        let handshake_latencies = self.sorted_latencies(&seconds, ProbeKind::Handshake);
        let null_latencies = self.sorted_latencies(&seconds, ProbeKind::Null);
        let getattr_latencies = self.sorted_latencies(&seconds, ProbeKind::Getattr);
        let deepest_latencies = match self.deepest_probe {
            DeepestProbe::Null => &null_latencies,
            DeepestProbe::Getattr => &getattr_latencies,
        };

        let mut probes = 0;
        let mut lost = 0;
        let mut error_replies = 0;
        for second in self.recorded_seconds(&seconds) {
            for kind in ProbeKind::ALL {
                let probe = second.probe(kind);
                probes += probe.probes();
                lost += probe.lost();
                error_replies += probe.error_replies();
            }
        }

        WindowSummary {
            median: nearest_rank(deepest_latencies, MEDIAN_PERCENT),
            percentile_99: nearest_rank(deepest_latencies, PERCENTILE_99),
            layers: Layers::from_medians(ProbeMedians {
                handshake: nearest_rank(&handshake_latencies, MEDIAN_PERCENT),
                null: nearest_rank(&null_latencies, MEDIAN_PERCENT),
                getattr: nearest_rank(&getattr_latencies, MEDIAN_PERCENT),
            }),
            probes,
            lost,
            error_replies,
        }
    }

    /// Returns the latency of every answered probe of one kind in the given
    /// seconds, in ascending order.
    fn sorted_latencies(&self, seconds: &RangeInclusive<u64>, kind: ProbeKind) -> Vec<Duration> {
        let mut latencies = Vec::new();
        for second in self.recorded_seconds(seconds) {
            latencies.extend_from_slice(second.probe(kind).latencies());
        }
        latencies.sort_unstable();
        latencies
    }

    /// Returns the seconds on record whose numbers lie in `numbers`, oldest
    /// first.
    fn recorded_seconds(&self, numbers: &RangeInclusive<u64>) -> Vec<&Second> {
        // A range that ends before it begins holds no second. The map would
        // panic if it were asked for one.
        if numbers.is_empty() {
            return Vec::new();
        }
        let mut seconds = Vec::new();
        for (_, second) in self.seconds.range(numbers.clone()) {
            seconds.push(second);
        }
        seconds
    }
}

/// Returns the time since the start of the run at which the second with the
/// given number begins.
pub fn start_of_second(number: u64) -> Duration {
    Duration::from_secs(number)
}

/// Returns the number of the second that `since_start` falls in.
pub fn second_of(since_start: Duration) -> u64 {
    since_start.as_secs()
}

/// Returns the given percentile of latencies sorted in ascending order, or
/// `None` if there are none.
///
/// This is the nearest-rank method, the same one the summary uses: the
/// result is the smallest latency such that at least `percent` percent of
/// the latencies are no larger. It is always a latency that was observed,
/// never an average of two.
fn nearest_rank(sorted: &[Duration], percent: usize) -> Option<Duration> {
    if sorted.is_empty() {
        return None;
    }
    // Ranks count the latencies from 1 at the smallest. The rank of the
    // result is `percent` percent of their number, rounded up to a whole
    // latency: half of ten latencies is the fifth, and 99% of ten is 9.9,
    // which only the tenth reaches. A share of less than one latency is
    // reached by the first.
    let rank = (sorted.len() * percent).div_ceil(100).max(1);
    sorted.get(rank - 1).copied()
}

/// Converts a length to the type the counters use.
fn count(length: usize) -> u64 {
    u64::try_from(length).unwrap_or(u64::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::endpoint::EndpointId;

    /// Builds a sample scheduled `scheduled_ms` after the start of the run.
    fn sample(kind: ProbeKind, scheduled_ms: u64, outcome: ProbeOutcome) -> Sample {
        Sample {
            endpoint: EndpointId(0),
            kind,
            scheduled_at: Duration::from_millis(scheduled_ms),
            sent_late: false,
            outcome,
        }
    }

    fn answered(latency: Duration) -> ProbeOutcome {
        ProbeOutcome::Answered { latency }
    }

    fn micros(value: u64) -> Duration {
        Duration::from_micros(value)
    }

    fn segment(band: Band, thickness_micros: u64) -> Segment {
        Segment {
            band,
            thickness: micros(thickness_micros),
        }
    }

    /// A history with one second of all three probes: handshake 100, NULL
    /// 300 and GETATTR 700 microseconds.
    fn one_healthy_second() -> History {
        let mut history = History::new(DeepestProbe::Getattr);
        history.record(&sample(ProbeKind::Handshake, 10, answered(micros(100))));
        history.record(&sample(ProbeKind::Null, 20, answered(micros(300))));
        history.record(&sample(ProbeKind::Getattr, 70, answered(micros(700))));
        history
    }

    #[test]
    fn the_nearest_rank_percentile_is_an_observed_latency() {
        let sorted: Vec<Duration> = (1..=10).map(micros).collect();
        // Half of ten latencies is five, so the median is the fifth.
        assert_eq!(nearest_rank(&sorted, 50), Some(micros(5)));
        // 99% of ten is 9.9, and only all ten latencies reach that.
        assert_eq!(nearest_rank(&sorted, 99), Some(micros(10)));
        assert_eq!(nearest_rank(&sorted[..1], 50), Some(micros(1)));
        // With two latencies the median is the lower one, not their average.
        assert_eq!(nearest_rank(&sorted[..2], 50), Some(micros(1)));
        assert_eq!(nearest_rank(&[], 50), None);
    }

    #[test]
    fn a_sample_belongs_to_the_second_it_was_scheduled_in() {
        let mut history = History::new(DeepestProbe::Null);
        history.record(&sample(ProbeKind::Null, 999, answered(micros(100))));
        history.record(&sample(ProbeKind::Null, 1000, answered(micros(500))));
        history.record(&sample(ProbeKind::Null, 1999, answered(micros(700))));

        let columns = history.columns(0..=2);
        assert_eq!(columns[0].height(), micros(100));
        // The median of 500 and 700 is the lower of the two.
        assert_eq!(columns[1].height(), micros(500));
        assert!(columns[2].is_blank());
    }

    #[test]
    fn a_healthy_second_is_three_bands_that_add_up_to_getattr() {
        let columns = one_healthy_second().columns(0..=0);
        assert_eq!(
            columns[0].segments,
            [
                segment(Band::Network, 100),
                segment(Band::Rpc, 200),
                segment(Band::Metadata, 400),
            ]
        );
        assert_eq!(columns[0].height(), micros(700));
        assert!(!columns[0].is_unanswered);
        assert!(!columns[0].is_blank());
    }

    #[test]
    fn without_an_export_a_second_has_two_bands() {
        let mut history = History::new(DeepestProbe::Null);
        history.record(&sample(ProbeKind::Handshake, 0, answered(micros(100))));
        history.record(&sample(ProbeKind::Null, 0, answered(micros(300))));
        let columns = history.columns(0..=0);
        assert_eq!(
            columns[0].segments,
            [segment(Band::Network, 100), segment(Band::Rpc, 200)]
        );
        assert!(!columns[0].is_unanswered);
    }

    #[test]
    fn a_second_without_a_handshake_does_not_guess_the_network_share() {
        let mut history = History::new(DeepestProbe::Getattr);
        history.record(&sample(ProbeKind::Handshake, 0, ProbeOutcome::Lost));
        history.record(&sample(ProbeKind::Null, 0, answered(micros(300))));
        history.record(&sample(ProbeKind::Getattr, 50, answered(micros(700))));
        let columns = history.columns(0..=0);
        // Network and RPC layer together took 300, in unknown shares.
        assert_eq!(
            columns[0].segments,
            [segment(Band::Unknown, 300), segment(Band::Metadata, 400)]
        );
        assert!(!columns[0].is_unanswered);
    }

    #[test]
    fn a_second_without_null_does_not_guess_the_rpc_share() {
        let mut history = History::new(DeepestProbe::Getattr);
        history.record(&sample(ProbeKind::Handshake, 0, answered(micros(100))));
        history.record(&sample(ProbeKind::Null, 0, ProbeOutcome::Lost));
        history.record(&sample(ProbeKind::Getattr, 50, answered(micros(700))));
        let columns = history.columns(0..=0);
        // RPC layer and metadata path together took 600, in unknown shares.
        assert_eq!(
            columns[0].segments,
            [segment(Band::Network, 100), segment(Band::Unknown, 600)]
        );
    }

    #[test]
    fn a_second_with_every_probe_lost_has_no_bands_and_is_not_blank() {
        let mut history = History::new(DeepestProbe::Getattr);
        history.record(&sample(ProbeKind::Handshake, 0, ProbeOutcome::Lost));
        history.record(&sample(ProbeKind::Null, 0, ProbeOutcome::Lost));
        history.record(&sample(ProbeKind::Getattr, 50, ProbeOutcome::Lost));
        let columns = history.columns(0..=1);
        assert!(columns[0].segments.is_empty());
        assert!(columns[0].is_unanswered);
        assert!(!columns[0].is_blank());
        assert_eq!(columns[0].height(), Duration::ZERO);
        // The next second has no samples at all, which is a different thing.
        assert!(columns[1].is_blank());
        assert!(!columns[1].is_unanswered);
    }

    #[test]
    fn a_dead_rpc_service_behind_a_live_kernel_is_marked_unanswered() {
        // The server's kernel still completes handshakes, but its NFS
        // service answers nothing. The second must not look like a fast one
        // just because the handshake was quick.
        let mut history = History::new(DeepestProbe::Getattr);
        history.record(&sample(ProbeKind::Handshake, 0, answered(micros(100))));
        history.record(&sample(ProbeKind::Null, 0, ProbeOutcome::Lost));
        history.record(&sample(ProbeKind::Getattr, 50, ProbeOutcome::Lost));
        let columns = history.columns(0..=0);
        assert_eq!(columns[0].segments, [segment(Band::Network, 100)]);
        assert!(columns[0].is_unanswered);
    }

    #[test]
    fn error_replies_leave_the_deepest_probe_unanswered() {
        let mut history = History::new(DeepestProbe::Getattr);
        history.record(&sample(ProbeKind::Null, 0, answered(micros(300))));
        history.record(&sample(ProbeKind::Getattr, 50, ProbeOutcome::ErrorReply));
        let columns = history.columns(0..=0);
        assert!(columns[0].is_unanswered);
        assert_eq!(columns[0].segments, [segment(Band::Unknown, 300)]);
    }

    #[test]
    fn a_second_whose_deepest_probe_has_no_outcome_yet_is_not_unanswered() {
        // Early in a second, NULL has been answered and GETATTR is still on
        // its way. Nothing has failed.
        let mut history = History::new(DeepestProbe::Getattr);
        history.record(&sample(ProbeKind::Handshake, 0, answered(micros(100))));
        history.record(&sample(ProbeKind::Null, 0, answered(micros(300))));
        let columns = history.columns(0..=0);
        assert!(!columns[0].is_unanswered);
        assert_eq!(columns[0].height(), micros(300));
    }

    #[test]
    fn medians_out_of_order_never_make_a_negative_band() {
        // Noise put the handshake above NULL. The network band is held to
        // the NULL median and the RPC band has no thickness left.
        let mut history = History::new(DeepestProbe::Getattr);
        history.record(&sample(ProbeKind::Handshake, 0, answered(micros(500))));
        history.record(&sample(ProbeKind::Null, 0, answered(micros(300))));
        history.record(&sample(ProbeKind::Getattr, 50, answered(micros(700))));
        let columns = history.columns(0..=0);
        assert_eq!(
            columns[0].segments,
            [segment(Band::Network, 300), segment(Band::Metadata, 400)]
        );
        assert_eq!(columns[0].height(), micros(700));
    }

    #[test]
    fn the_thickest_band_of_a_column_is_the_one_that_is_most_of_its_latency() {
        let column = Column {
            segments: vec![
                segment(Band::Network, 100),
                segment(Band::Rpc, 400),
                segment(Band::Metadata, 200),
            ],
            is_unanswered: false,
        };
        assert_eq!(column.thickest_band(), Some(Band::Rpc));

        // Of two bands that are equally thick it is the lower one.
        let even = Column {
            segments: vec![segment(Band::Network, 300), segment(Band::Rpc, 300)],
            is_unanswered: false,
        };
        assert_eq!(even.thickest_band(), Some(Band::Network));

        assert_eq!(Column::default().thickest_band(), None);
    }

    #[test]
    fn the_layers_of_one_second_come_from_that_second_alone() {
        let mut history = one_healthy_second();
        history.record(&sample(ProbeKind::Handshake, 1_000, answered(micros(90))));
        history.record(&sample(ProbeKind::Null, 1_000, answered(micros(920))));
        history.record(&sample(ProbeKind::Getattr, 1_000, answered(micros(1_100))));

        let slow_second = history.layers_of(1);
        assert_eq!(slow_second.network, Some(micros(90)));
        assert_eq!(slow_second.rpc, Some(micros(830)));
        assert_eq!(slow_second.metadata, Some(micros(180)));

        let no_second = history.layers_of(7);
        assert_eq!(no_second.network, None);
        assert_eq!(no_second.rpc, None);
        assert_eq!(no_second.metadata, None);
    }

    #[test]
    fn the_summary_takes_percentiles_from_the_raw_samples_of_the_window() {
        let mut history = History::new(DeepestProbe::Null);
        // 100 NULL probes over ten seconds with latencies 1 to 100 ms, in an
        // order that is not sorted.
        for index in 0..100u64 {
            let latency_ms = (index * 37) % 100 + 1;
            history.record(&sample(
                ProbeKind::Null,
                index * 100,
                answered(Duration::from_millis(latency_ms)),
            ));
        }
        let summary = history.summarize(0..=9);
        assert_eq!(summary.median, Some(Duration::from_millis(50)));
        assert_eq!(summary.percentile_99, Some(Duration::from_millis(99)));
        assert_eq!(summary.probes, 100);
        assert_eq!(summary.lost, 0);
        assert_eq!(summary.loss_percent(), Some(0.0));
    }

    #[test]
    fn the_summary_covers_only_the_seconds_asked_for() {
        let mut history = History::new(DeepestProbe::Null);
        history.record(&sample(ProbeKind::Null, 500, answered(micros(100))));
        history.record(&sample(ProbeKind::Null, 1500, answered(micros(900))));
        history.record(&sample(ProbeKind::Null, 2500, ProbeOutcome::Lost));

        let first_second = history.summarize(0..=0);
        assert_eq!(first_second.median, Some(micros(100)));
        assert_eq!(first_second.probes, 1);

        let all = history.summarize(0..=2);
        assert_eq!(all.probes, 3);
        assert_eq!(all.lost, 1);
        // One of three probes is 33.3%.
        let loss = all.loss_percent().unwrap();
        assert!((loss - 100.0 / 3.0).abs() < 1e-9, "{loss}");
    }

    #[test]
    fn the_summary_of_a_range_that_ends_before_it_begins_is_empty() {
        let mut history = History::new(DeepestProbe::Null);
        history.record(&sample(ProbeKind::Null, 500, answered(micros(100))));

        let first = 1;
        let last = 0;
        let summary = history.summarize(first..=last);
        assert_eq!(summary.probes, 0);
        assert_eq!(summary.median, None);
    }

    #[test]
    fn the_summary_computes_layers_from_the_medians_of_the_window() {
        let summary = one_healthy_second().summarize(0..=0);
        assert_eq!(summary.median, Some(micros(700)));
        assert_eq!(
            summary.layers,
            Layers {
                network: Some(micros(100)),
                rpc: Some(micros(200)),
                metadata: Some(micros(400)),
            }
        );
    }

    #[test]
    fn the_summary_counts_losses_and_errors_of_every_kind_of_probe() {
        let mut history = History::new(DeepestProbe::Getattr);
        history.record(&sample(ProbeKind::Handshake, 0, ProbeOutcome::Lost));
        history.record(&sample(ProbeKind::Null, 0, answered(micros(300))));
        history.record(&sample(ProbeKind::Getattr, 50, ProbeOutcome::ErrorReply));
        history.record(&sample(ProbeKind::Getattr, 150, ProbeOutcome::Lost));
        let summary = history.summarize(0..=0);
        assert_eq!(summary.probes, 4);
        assert_eq!(summary.lost, 2);
        assert_eq!(summary.error_replies, 1);
        assert_eq!(summary.loss_percent(), Some(50.0));
        // GETATTR was never answered, so there is no latency to report.
        assert_eq!(summary.median, None);
        assert_eq!(summary.percentile_99, None);
    }

    #[test]
    fn an_empty_window_has_no_numbers() {
        let summary = History::new(DeepestProbe::Getattr).summarize(0..=59);
        assert_eq!(summary.median, None);
        assert_eq!(summary.loss_percent(), None);
        assert_eq!(
            summary.layers,
            Layers {
                network: None,
                rpc: None,
                metadata: None,
            }
        );
    }

    #[test]
    fn discarded_seconds_are_gone_and_stay_gone() {
        let mut history = History::new(DeepestProbe::Null);
        history.record(&sample(ProbeKind::Null, 500, answered(micros(100))));
        history.record(&sample(ProbeKind::Null, 1500, answered(micros(200))));
        history.discard_before(1);
        // A late outcome for the discarded second is not stored again.
        history.record(&sample(ProbeKind::Null, 900, ProbeOutcome::Lost));

        let columns = history.columns(0..=1);
        assert!(columns[0].is_blank());
        assert_eq!(columns[1].height(), micros(200));
        assert_eq!(history.summarize(0..=1).probes, 1);
    }

    #[test]
    fn samples_may_arrive_in_any_order() {
        // A lost probe is reported a timeout after it was sent, long after
        // the answers to later probes.
        let mut history = History::new(DeepestProbe::Null);
        history.record(&sample(ProbeKind::Null, 2500, answered(micros(200))));
        history.record(&sample(ProbeKind::Null, 500, ProbeOutcome::Lost));
        let columns = history.columns(0..=2);
        assert!(columns[0].is_unanswered);
        assert!(columns[1].is_blank());
        assert_eq!(columns[2].height(), micros(200));
    }

    #[test]
    fn seconds_are_counted_from_the_start_of_the_run() {
        assert_eq!(second_of(Duration::ZERO), 0);
        assert_eq!(second_of(Duration::from_millis(999)), 0);
        assert_eq!(second_of(Duration::from_secs(1)), 1);
        assert_eq!(second_of(Duration::from_millis(61_500)), 61);
    }

    #[test]
    fn a_second_keeps_every_latency_and_counts_what_has_none() {
        let mut history = History::new(DeepestProbe::Null);
        history.record(&sample(ProbeKind::Null, 1_000, answered(micros(200))));
        history.record(&sample(ProbeKind::Null, 1_100, ProbeOutcome::Lost));
        history.record(&sample(ProbeKind::Null, 1_200, answered(micros(150))));
        history.record(&sample(ProbeKind::Null, 1_300, ProbeOutcome::ErrorReply));
        history.record(&sample(ProbeKind::Null, 1_400, ProbeOutcome::Lost));

        let second = history.second(1).expect("second 1 has samples");
        let null = second.probe(ProbeKind::Null);
        assert_eq!(null.latencies(), [micros(200), micros(150)]);
        assert_eq!(null.lost(), 2);
        assert_eq!(null.error_replies(), 1);
        assert_eq!(null.probes(), 5);
        assert_eq!(second.probe(ProbeKind::Handshake).probes(), 0);
        assert!(history.second(0).is_none());
        assert_eq!(history.deepest_probe(), DeepestProbe::Null);
    }

    #[test]
    fn a_second_knows_how_many_probes_were_answered_and_how_fast() {
        let mut history = History::new(DeepestProbe::Null);
        history.record(&sample(ProbeKind::Null, 0, answered(micros(200))));
        history.record(&sample(ProbeKind::Null, 100, ProbeOutcome::Lost));
        history.record(&sample(ProbeKind::Null, 200, answered(micros(150))));
        history.record(&sample(ProbeKind::Null, 300, answered(micros(900))));

        let second = history.second(0).expect("second 0 has samples");
        let null = second.probe(ProbeKind::Null);
        assert_eq!(null.answered(), 3);
        assert_eq!(null.fastest(), Some(micros(150)));
        assert_eq!(null.slowest(), Some(micros(900)));

        // No handshake has an outcome in this second.
        let handshake = second.probe(ProbeKind::Handshake);
        assert_eq!(handshake.answered(), 0);
        assert_eq!(handshake.fastest(), None);
        assert_eq!(handshake.slowest(), None);
    }

    #[test]
    fn late_sends_are_counted_whatever_became_of_the_probe() {
        let mut history = History::new(DeepestProbe::Null);
        let late = |scheduled_ms: u64, outcome: ProbeOutcome| Sample {
            sent_late: true,
            ..sample(ProbeKind::Null, scheduled_ms, outcome)
        };
        history.record(&late(2_000, answered(micros(200))));
        history.record(&late(2_100, ProbeOutcome::Lost));
        history.record(&sample(ProbeKind::Null, 2_200, answered(micros(210))));

        let second = history.second(2).expect("second 2 has samples");
        assert_eq!(second.probe(ProbeKind::Null).late_sends(), 2);
        assert_eq!(second.probe(ProbeKind::Null).probes(), 3);
    }
}
