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

use std::time::{Duration, Instant};

/// One entry of the timetable.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Slot {
    /// Time since the start of the run at which the probe is due.
    pub offset: Duration,
    /// The same moment as a point on the monotonic clock.
    pub due: Instant,
}

/// A timetable of evenly spaced slots.
#[derive(Debug, Clone)]
pub struct Schedule {
    start: Instant,
    next_offset: Duration,
    interval: Duration,
    /// Slots still to be handed out, or `None` for a timetable without end.
    remaining: Option<u64>,
}

impl Schedule {
    /// Creates a timetable whose first slot is `first_offset` after `start`
    /// and whose slots are `interval` apart. With a `limit`, the timetable
    /// ends after that many slots.
    ///
    /// # Panics
    ///
    /// Panics if `interval` is zero, because every slot would then be due at
    /// once. The command-line parser rejects such an interval.
    pub fn new(
        start: Instant,
        first_offset: Duration,
        interval: Duration,
        limit: Option<u64>,
    ) -> Self {
        assert!(
            !interval.is_zero(),
            "the command-line parser only accepts a positive interval"
        );
        Self {
            start,
            next_offset: first_offset,
            interval,
            remaining: limit,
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

#[cfg(test)]
mod tests {
    use super::*;

    const INTERVAL: Duration = Duration::from_millis(100);

    #[test]
    fn slots_are_evenly_spaced_from_the_start() {
        let start = Instant::now();
        let mut schedule = Schedule::new(start, Duration::ZERO, INTERVAL, None);
        for index in 0..5u32 {
            let slot = schedule.take_next_slot().unwrap();
            assert_eq!(slot.offset, INTERVAL * index);
            assert_eq!(slot.due, start + INTERVAL * index);
        }
    }

    #[test]
    fn the_first_offset_shifts_every_slot() {
        let start = Instant::now();
        let mut schedule = Schedule::new(start, Duration::from_millis(50), INTERVAL, None);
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
        let mut schedule = Schedule::new(start, Duration::ZERO, INTERVAL, None);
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
        let mut schedule = Schedule::new(start, INTERVAL, INTERVAL, None);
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
        let mut schedule = Schedule::new(start, Duration::ZERO, INTERVAL, Some(2));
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
        let _ = Schedule::new(Instant::now(), Duration::ZERO, Duration::ZERO, None);
    }
}
