//! The fixed timetable on which probes are sent.
//!
//! Every probe time is computed from the start of the run: slot `n` is due at
//! `start + first_offset + n * interval`, whatever happened to the probes
//! before it. A probe is never postponed because an earlier reply is slow.
//!
//! This matters because of a measurement trap called coordinated omission. A
//! prober that waits for each reply before sending the next probe sends
//! almost nothing while the server is stalled, so a stall that would have
//! delayed a hundred requests shows up as one slow sample among many fast
//! ones. Sending on a fixed timetable makes every probe that falls into the
//! stall see it.
//!
//! The timetable does not bend for the client either. A client that falls
//! behind sends its overdue probes at once and counts them as late sends.
//! Only a probe that is further behind than the timeout is given up without
//! being sent, as [`is_too_late_to_send`](crate::sample::is_too_late_to_send)
//! explains.
//!
//! A [`Timetable`] holds the numbers that define the slots of one kind of
//! probe. A [`Schedule`] hands those slots out one by one as they come due,
//! each as a [`Slot`].
//!
//! # Why endpoints do not probe at the same moment
//!
//! If every endpoint used the same timetable, all their probes would be due
//! at the same instant, and the client would have to wake one thread per
//! probe at once. The threads then queue for the client's processors, which
//! adds the client's own delay to the latencies. Measured against a real
//! server with six endpoints on a machine with two processors, 6% of the
//! NULL probes went out late, and the handshake, which shared its instant
//! with a NULL probe on every endpoint, read 0.07 ms too high at the median
//! and 0.4 ms too high at the 90th percentile. That was enough to push the
//! network layer up and squeeze the RPC layer to nothing.
//!
//! [`stagger`] therefore gives every endpoint its own place within the
//! interval, so that no two probes are due together.

use std::time::{Duration, Instant};

/// The numbers that define a timetable: where it begins, how far apart its
/// slots are, and how many there are.
///
/// A [`Schedule`] hands out the slots of a timetable as time passes. A
/// `Timetable` answers questions about the slots without using any up. The
/// main thread asks it how many probes are due in a second, and so knows
/// when it has heard the outcome of every one of them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Timetable {
    /// Time from the start of the run to the first slot.
    pub first_offset: Duration,
    /// Time between two slots.
    pub interval: Duration,
    /// Number of slots, or `None` for a timetable without end.
    pub limit: Option<u64>,
}

impl Timetable {
    /// Returns how many slots are due earlier than `elapsed` after the
    /// start of the run. A slot due exactly then is not counted.
    ///
    /// # Panics
    ///
    /// Panics if the interval is zero, as [`Schedule::new`] does.
    pub fn slots_before(&self, elapsed: Duration) -> u64 {
        assert!(
            !self.interval.is_zero(),
            "the command-line parser only accepts a positive interval"
        );
        let Some(since_first_slot) = elapsed.checked_sub(self.first_offset) else {
            return 0;
        };
        // Slot `n` is due `n` intervals after the first. It is earlier than
        // `elapsed` if `n * interval < since_first_slot`, which holds for
        // the first `ceil(since_first_slot / interval)` values of `n`.
        let slots = since_first_slot
            .as_nanos()
            .div_ceil(self.interval.as_nanos());
        let slots = u64::try_from(slots).unwrap_or(u64::MAX);
        match self.limit {
            Some(limit) => slots.min(limit),
            None => slots,
        }
    }

    /// Returns how many slots are due from `begin` after the start of the
    /// run up to, but not including, `end`.
    ///
    /// # Panics
    ///
    /// Panics if the interval is zero, as [`Schedule::new`] does.
    pub fn slots_between(&self, begin: Duration, end: Duration) -> u64 {
        self.slots_before(end)
            .saturating_sub(self.slots_before(begin))
    }
}

/// One entry of a timetable: the moment at which one probe is due.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Slot {
    /// Time since the start of the run at which the probe is due. The
    /// probe's [`Sample`](crate::sample::Sample) carries this value as its
    /// `scheduled_at`.
    pub offset: Duration,
    /// The same moment as a point on the monotonic clock.
    pub due: Instant,
}

/// Hands out the slots of one [`Timetable`] one by one, as they come due in
/// a run. A probing thread keeps one for each kind of probe it sends.
#[derive(Debug, Clone)]
pub struct Schedule {
    /// Start of the run. The offsets of the slots count from here.
    start: Instant,
    /// Offset of the next slot to hand out.
    next_offset: Duration,
    /// Time between two slots.
    interval: Duration,
    /// Slots still to be handed out, or `None` for a timetable without end.
    remaining: Option<u64>,
}

impl Schedule {
    /// Creates a schedule that hands out the slots of `timetable` in a run
    /// that starts at `start`.
    ///
    /// # Panics
    ///
    /// Panics if the timetable's interval is zero, because every slot would
    /// then be due at once. The command-line parser rejects such an
    /// interval.
    pub fn new(timetable: Timetable, start: Instant) -> Self {
        assert!(
            !timetable.interval.is_zero(),
            "the command-line parser only accepts a positive interval"
        );
        Self {
            start,
            next_offset: timetable.first_offset,
            interval: timetable.interval,
            remaining: timetable.limit,
        }
    }

    /// Returns the next slot without consuming it, or `None` if the
    /// timetable has ended.
    pub fn next_slot(&self) -> Option<Slot> {
        if self.remaining == Some(0) {
            return None;
        }
        Some(Slot {
            offset: self.next_offset,
            due: self.start + self.next_offset,
        })
    }

    /// Consumes and returns the next slot, or returns `None` if the timetable
    /// has ended.
    pub fn take_next_slot(&mut self) -> Option<Slot> {
        let slot = self.next_slot()?;
        // Adding the interval to the previous slot's time gives exactly
        // `first_offset + n * interval`, because durations are whole
        // nanoseconds. No rounding error builds up over a long run.
        self.next_offset += self.interval;
        if let Some(remaining) = &mut self.remaining {
            *remaining -= 1;
        }
        Some(slot)
    }

    /// Consumes and returns the next slot if it is due at `now`. Returns
    /// `None` if it lies in the future or the timetable has ended.
    pub fn take_due_slot(&mut self, now: Instant) -> Option<Slot> {
        let slot = self.next_slot()?;
        if slot.due > now {
            return None;
        }
        self.take_next_slot()
    }

    /// Returns true once every slot has been handed out.
    pub fn is_finished(&self) -> bool {
        self.remaining == Some(0)
    }
}

/// Where one endpoint's timetables begin, as offsets from the start of the
/// run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EndpointOffsets {
    /// Offset of the endpoint's first NULL probe. Its first GETATTR probe
    /// follows half an interval later.
    pub rpc: Duration,
    /// Offset of the endpoint's first handshake.
    pub handshake: Duration,
}

/// Returns where the timetables of one endpoint begin, so that its probes
/// are due at different moments than those of every other endpoint.
///
/// `position` is the endpoint's place among the `endpoint_count` endpoints
/// of the run, counted from zero, and `interval` is the time between probes
/// of one RPC type.
///
/// The interval is cut into two equal parts for each endpoint. With three
/// endpoints `a`, `b` and `c` it looks like this, where `N` is a NULL probe,
/// `G` a GETATTR probe and `h` a handshake:
///
/// ```text
/// |Na  h  |Nb  h  |Nc  h  |Ga     |Gb     |Gc     |
/// 0                       half                    interval
/// ```
///
/// Each endpoint's GETATTR probe is still half an interval after its NULL
/// probe. Its handshake is due in the middle of the part that begins with
/// its NULL probe, as far as it can be from the probes before and after.
///
/// A handshake is due once a second, whatever the interval. If a whole
/// number of intervals fits in a second, as with the default interval, every
/// handshake keeps this place. Otherwise the handshakes drift through the
/// interval, and now and then one is due close to an RPC probe.
///
/// # Panics
///
/// Panics if `endpoint_count` is zero. A run always has an endpoint, because
/// the command line requires a target.
pub fn stagger(position: usize, endpoint_count: usize, interval: Duration) -> EndpointOffsets {
    assert!(endpoint_count > 0, "a run has at least one endpoint");
    // A run with more endpoints than fit in 32 bits cannot exist, because
    // each endpoint has two threads. The fallback only keeps the arithmetic
    // defined.
    let position = u32::try_from(position).unwrap_or(u32::MAX);
    let endpoint_count = u32::try_from(endpoint_count).unwrap_or(u32::MAX);

    let part = interval / 2 / endpoint_count;
    let rpc = part * position;
    EndpointOffsets {
        rpc,
        handshake: rpc + part / 2,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const INTERVAL: Duration = Duration::from_millis(100);

    fn milliseconds(value: f64) -> Duration {
        Duration::from_secs_f64(value / 1000.0)
    }

    fn timetable(first_offset_ms: u64, interval_ms: u64, limit: Option<u64>) -> Timetable {
        Timetable {
            first_offset: Duration::from_millis(first_offset_ms),
            interval: Duration::from_millis(interval_ms),
            limit,
        }
    }

    /// Returns a timetable whose slots are `INTERVAL` apart.
    fn every_interval(first_offset: Duration, limit: Option<u64>) -> Timetable {
        Timetable {
            first_offset,
            interval: INTERVAL,
            limit,
        }
    }

    #[test]
    fn a_timetable_counts_the_slots_due_in_a_stretch_of_time() {
        // Slots at 30, 130, 230, ... ms.
        let null = timetable(30, 100, None);
        let second = |number: u64| {
            null.slots_between(Duration::from_secs(number), Duration::from_secs(number + 1))
        };
        assert_eq!(second(0), 10);
        assert_eq!(second(1), 10);
        assert_eq!(second(7), 10);
        // The slots due earlier than 230 ms are those at 30 and 130 ms.
        assert_eq!(null.slots_before(Duration::from_millis(230)), 2);
        assert_eq!(null.slots_before(Duration::from_millis(231)), 3);
        assert_eq!(null.slots_before(Duration::from_millis(30)), 0);
        assert_eq!(null.slots_before(Duration::ZERO), 0);
    }

    #[test]
    fn a_slot_on_the_boundary_belongs_to_the_stretch_that_begins_there() {
        // Slots at 0, 250, 500, 750, 1000, ... ms. The one at 1000 ms is
        // in the second second.
        let quarter_seconds = timetable(0, 250, None);
        assert_eq!(
            quarter_seconds.slots_between(Duration::ZERO, Duration::from_secs(1)),
            4
        );
        assert_eq!(
            quarter_seconds.slots_between(Duration::from_secs(1), Duration::from_secs(2)),
            4
        );
    }

    #[test]
    fn a_timetable_with_a_limit_has_no_slots_after_its_last() {
        // 25 slots, 100 ms apart from 30 ms on: the last is due at 2430 ms.
        let limited = timetable(30, 100, Some(25));
        let second = |number: u64| {
            limited.slots_between(Duration::from_secs(number), Duration::from_secs(number + 1))
        };
        assert_eq!(second(0), 10);
        assert_eq!(second(1), 10);
        assert_eq!(second(2), 5);
        assert_eq!(second(3), 0);
    }

    #[test]
    fn an_interval_that_does_not_divide_a_second_gives_seconds_of_different_counts() {
        // Slots at 0, 300, 600, 900, 1200, 1500, 1800, 2100, ... ms.
        let uneven = timetable(0, 300, None);
        let second = |number: u64| {
            uneven.slots_between(Duration::from_secs(number), Duration::from_secs(number + 1))
        };
        assert_eq!([second(0), second(1), second(2)], [4, 3, 3]);
    }

    #[test]
    fn a_timetable_hands_out_the_slots_it_counts() {
        let start = Instant::now();
        let limited = timetable(30, 400, Some(4));
        let mut schedule = Schedule::new(limited, start);
        let mut offsets = Vec::new();
        while let Some(slot) = schedule.take_next_slot() {
            offsets.push(slot.offset);
        }
        // Slots at 30, 430, 830 and 1230 ms: three in the first second.
        assert_eq!(offsets.len(), 4);
        assert_eq!(offsets[3], Duration::from_millis(1230));
        assert_eq!(
            limited.slots_between(Duration::ZERO, Duration::from_secs(1)),
            3
        );
        assert_eq!(
            limited.slots_between(Duration::from_secs(1), Duration::from_secs(2)),
            1
        );
    }

    #[test]
    fn slots_are_evenly_spaced_from_the_start() {
        let start = Instant::now();
        let mut schedule = Schedule::new(every_interval(Duration::ZERO, None), start);
        for index in 0..5u32 {
            let slot = schedule.take_next_slot().unwrap();
            assert_eq!(slot.offset, INTERVAL * index);
            assert_eq!(slot.due, start + INTERVAL * index);
        }
    }

    #[test]
    fn the_first_offset_shifts_every_slot() {
        let start = Instant::now();
        let mut schedule = Schedule::new(every_interval(Duration::from_millis(50), None), start);
        assert_eq!(
            schedule.take_next_slot().unwrap().offset,
            Duration::from_millis(50)
        );
        assert_eq!(
            schedule.take_next_slot().unwrap().offset,
            Duration::from_millis(150)
        );
    }

    #[test]
    fn slot_times_do_not_depend_on_when_they_are_taken() {
        // The clock reads far later than the first slots, as it would after a
        // long stall. Every missed slot still keeps its own scheduled time,
        // and the timetable does not shift to start again from "now".
        let start = Instant::now();
        let mut schedule = Schedule::new(every_interval(Duration::ZERO, None), start);
        let now = start + Duration::from_millis(250);

        let mut offsets = Vec::new();
        while let Some(slot) = schedule.take_due_slot(now) {
            offsets.push(slot.offset);
        }
        let expected = [
            Duration::ZERO,
            Duration::from_millis(100),
            Duration::from_millis(200),
        ];
        assert_eq!(offsets, expected);
        assert_eq!(
            schedule.next_slot().unwrap().offset,
            Duration::from_millis(300)
        );
    }

    #[test]
    fn a_slot_is_due_exactly_at_its_time_and_not_before() {
        let start = Instant::now();
        let mut schedule = Schedule::new(every_interval(INTERVAL, None), start);
        assert_eq!(
            schedule.take_due_slot(start + Duration::from_millis(99)),
            None
        );
        assert!(
            schedule
                .take_due_slot(start + Duration::from_millis(100))
                .is_some()
        );
    }

    #[test]
    fn a_limit_ends_the_timetable() {
        let start = Instant::now();
        let mut schedule = Schedule::new(every_interval(Duration::ZERO, Some(2)), start);
        assert!(!schedule.is_finished());
        assert!(schedule.take_next_slot().is_some());
        assert!(schedule.take_next_slot().is_some());
        assert!(schedule.is_finished());
        assert_eq!(schedule.take_next_slot(), None);
        assert_eq!(schedule.next_slot(), None);
        assert_eq!(
            schedule.take_due_slot(start + Duration::from_secs(60)),
            None
        );
    }

    #[test]
    #[should_panic(expected = "positive interval")]
    fn a_zero_interval_is_a_bug_in_the_caller() {
        let _ = Schedule::new(timetable(0, 0, None), Instant::now());
    }

    #[test]
    fn a_single_endpoint_puts_its_handshake_between_null_and_getattr() {
        // One endpoint has the whole half interval, 50 ms, to itself. NULL is
        // due at 0 and GETATTR at 50, so the middle is 25.
        assert_eq!(
            stagger(0, 1, INTERVAL),
            EndpointOffsets {
                rpc: Duration::ZERO,
                handshake: milliseconds(25.0),
            }
        );
    }

    #[test]
    fn four_endpoints_share_the_interval_in_equal_parts() {
        // Half of 100 ms cut in four is 12.5 ms for each endpoint, and each
        // handshake is 6.25 ms into its endpoint's part.
        let offsets: Vec<EndpointOffsets> = (0..4)
            .map(|position| stagger(position, 4, INTERVAL))
            .collect();
        let expected = [(0.0, 6.25), (12.5, 18.75), (25.0, 31.25), (37.5, 43.75)];
        for (offsets, (rpc, handshake)) in offsets.iter().zip(expected) {
            assert_eq!(offsets.rpc, milliseconds(rpc));
            assert_eq!(offsets.handshake, milliseconds(handshake));
        }
    }

    #[test]
    fn no_two_probes_of_a_run_are_due_together() {
        // An awkward endpoint count and interval, so that the parts are not
        // whole microseconds.
        let endpoint_count = 7;
        let interval = Duration::from_millis(30);
        let mut due_times = Vec::new();
        for position in 0..endpoint_count {
            let offsets = stagger(position, endpoint_count, interval);
            due_times.push(offsets.rpc);
            due_times.push(offsets.rpc + interval / 2);
            due_times.push(offsets.handshake);
        }
        // Every probe has its place within the first interval.
        assert!(due_times.iter().all(|&due| due < interval));

        due_times.sort_unstable();
        let smallest_gap = due_times
            .windows(2)
            .map(|pair| pair[1] - pair[0])
            .min()
            .unwrap();
        // The parts are 30 ms / 14, and a handshake sits in the middle of
        // one, so neighbours are a quarter of 30 ms / 7 apart, give or take
        // the nanosecond lost to rounding.
        let expected_gap = interval / 28;
        assert!(
            smallest_gap + Duration::from_nanos(2) >= expected_gap,
            "{smallest_gap:?}"
        );
    }
}
