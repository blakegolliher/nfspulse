//! The mode that writes the run as JSON lines: one object for each second.
//!
//! Each line is one object, shown here folded and with one endpoint:
//!
//! ```text
//! {"second":12,"timestamp_ms":1798545612370,"endpoints":[
//!   {"target":"vip1","address":"10.0.0.1",
//!    "handshake":{"answered":1,"lost":0,"error_replies":0,"late_sends":0,
//!                 "min_ns":90412,"median_ns":90412,"max_ns":90412},
//!    "null":{...},
//!    "getattr":{...},
//!    "layers":{"network_ns":90412,"rpc_ns":51200,"metadata_ns":170000}}]}
//! ```
//!
//! The second is the unit because the layers are defined for a second: they
//! are differences between the medians of the probes scheduled in it, as in
//! the graph of the live display. A latency is a whole number of
//! nanoseconds, which is how it was measured. A value that was not measured
//! is `null`, never zero. In a run without `--export`, the keys `getattr`
//! and `metadata_ns` are left out.
//!
//! # When a line is written
//!
//! A line is final: once written it cannot be corrected. So the line of a
//! second is written when every probe scheduled in that second has reached
//! its outcome, and not after a fixed delay. Every scheduled probe produces
//! exactly one sample, and the timetables say how many probes a second has,
//! so [`IntervalLog`] knows when it has heard about all of them. On a
//! healthy run that is a moment after the second ends. A lost probe holds
//! its line back until its timeout has passed, and the lines after it wait
//! too, so that they stay in order.
//!
//! A run that is interrupted ends with the last complete second. The
//! seconds after it are still waiting for outcomes and are not written.
//!
//! # The wall clock
//!
//! `timestamp_ms` is the time at which the second began, in milliseconds
//! since the start of 1970 (UTC). It only labels the line, so that it can
//! be set beside other logs. No latency and no schedule is computed from
//! it: those come from the monotonic clock alone. The wall clock is read
//! once, when the run starts, and the time of each line is that reading
//! plus the time that has passed on the monotonic clock. A step of the
//! wall clock during the run therefore does not disturb the sequence.

use std::io;
use std::io::Write;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::Serialize;

use crate::endpoint::Endpoint;
use crate::event::Event;
use crate::history;
use crate::history::{History, ProbeSecond, Second};
use crate::monitor::EndpointTimetables;
use crate::options::Options;
use crate::run;
use crate::run::{Run, RunError};
use crate::sample::{ProbeKind, Sample};
use crate::statistics::Layers;

/// Probes every target named in `options` and writes one JSON object for
/// each second to standard output, until the run has sent all its probes
/// or the user interrupts it. Notes about single endpoints go to standard
/// error.
///
/// # Errors
///
/// Returns a [`RunError`] if the run cannot be started, see
/// [`run::start`], or if standard output cannot be written to.
pub fn run(options: &Options) -> Result<(), RunError> {
    let run = run::start(options)?;
    let deepest_probe = match options.export {
        Some(_) => ProbeKind::Getattr,
        None => ProbeKind::Null,
    };
    let mut log = IntervalLog::new(
        &run.endpoints,
        &run.timetables,
        deepest_probe,
        wall_clock_at(run.start),
    );
    let mut output = io::stdout().lock();
    match write_lines(&run, &mut log, &mut output) {
        Ok(()) => Ok(()),
        // The reader of the lines has gone away, as `head` does when it has
        // seen enough. That is an ordinary way for this mode to end.
        Err(error) if error.kind() == io::ErrorKind::BrokenPipe => Ok(()),
        Err(error) => Err(RunError::Output(error)),
    }
}

/// Returns the wall-clock time of a moment on the monotonic clock, as time
/// since the start of 1970 (UTC). Returns `None` if the wall clock is set
/// to a time before that.
fn wall_clock_at(moment: Instant) -> Option<Duration> {
    let now = Instant::now();
    let wall_clock_now = SystemTime::now().duration_since(UNIX_EPOCH).ok()?;
    if moment >= now {
        wall_clock_now.checked_add(moment.duration_since(now))
    } else {
        wall_clock_now.checked_sub(now.duration_since(moment))
    }
}

/// Receives events until every probing thread has finished or the user
/// interrupts, and writes the line of each second as it becomes complete.
fn write_lines(run: &Run, log: &mut IntervalLog, output: &mut impl Write) -> io::Result<()> {
    let mut running_threads = run.thread_count;
    while running_threads > 0 {
        // The interrupt handler keeps a sender for as long as the process
        // lives, so the channel cannot close while this loop waits.
        let Ok(event) = run.events.recv() else {
            break;
        };
        match event {
            Event::Sample(sample) => {
                log.record(&sample);
                for record in log.take_complete() {
                    write_record(output, &record)?;
                }
            }
            Event::Note { endpoint, text } => {
                eprintln!("{}: {text}", run.endpoints[endpoint.0].label());
            }
            // The notes already say in words what happened to a connection.
            Event::Link { .. } => {}
            Event::Finished { .. } => running_threads -= 1,
            Event::Interrupted => break,
        }
    }
    Ok(())
}

/// Writes one record as one line, and hands it on at once, so that a
/// program reading the lines sees each second when it is complete.
fn write_record(output: &mut impl Write, record: &IntervalRecord) -> io::Result<()> {
    let line = serde_json::to_string(record)
        .expect("a record holds only numbers and text, which always have a JSON form");
    writeln!(output, "{line}")?;
    output.flush()
}

/// What one endpoint contributes to the log.
#[derive(Debug, Clone)]
struct EndpointLog {
    target: String,
    address: String,
    timetables: EndpointTimetables,
    /// The samples of the seconds that have not been written yet.
    history: History,
}

/// Collects the samples of a run and turns each second into an
/// [`IntervalRecord`] once the second is complete.
///
/// This is plain computation, without a clock or an output, so it can be
/// tested with samples made by hand.
#[derive(Debug, Clone)]
pub struct IntervalLog {
    endpoints: Vec<EndpointLog>,
    /// GETATTR if the run probes an export, NULL otherwise.
    deepest_probe: ProbeKind,
    /// Number of the oldest second that has not been written.
    next_second: u64,
    /// The wall-clock time at the start of the run, as time since the
    /// start of 1970, or `None` if it is not known.
    wall_clock_start: Option<Duration>,
}

impl IntervalLog {
    /// Creates the log of a run. `timetables` holds the timetables of each
    /// endpoint in the order of `endpoints`. `deepest_probe` is GETATTR if
    /// the run probes an export and NULL otherwise.
    ///
    /// # Panics
    ///
    /// Panics if there is not one entry of `timetables` for each endpoint.
    pub fn new(
        endpoints: &[Endpoint],
        timetables: &[EndpointTimetables],
        deepest_probe: ProbeKind,
        wall_clock_start: Option<Duration>,
    ) -> Self {
        assert_eq!(
            endpoints.len(),
            timetables.len(),
            "every endpoint is started with timetables of its own"
        );
        let mut logs = Vec::with_capacity(endpoints.len());
        for (endpoint, timetables) in endpoints.iter().zip(timetables) {
            logs.push(EndpointLog {
                target: endpoint.name.clone(),
                address: endpoint.ip().to_string(),
                timetables: *timetables,
                history: History::new(deepest_probe),
            });
        }
        Self {
            endpoints: logs,
            deepest_probe,
            next_second: 0,
            wall_clock_start,
        }
    }

    /// Adds a sample to the second in which its probe was scheduled.
    ///
    /// # Panics
    ///
    /// Panics if the sample names an endpoint that this log was not created
    /// with. Probing threads are started from the same endpoint list, so
    /// that would be a bug.
    pub fn record(&mut self, sample: &Sample) {
        self.endpoints[sample.endpoint.0].history.record(sample);
    }

    /// Returns the records of the seconds that have become complete, oldest
    /// first, and forgets their samples. A second is only returned after
    /// every second before it.
    pub fn take_complete(&mut self) -> Vec<IntervalRecord> {
        let mut records = Vec::new();
        while self.is_complete(self.next_second) {
            records.push(self.record_of(self.next_second));
            self.next_second += 1;
            for endpoint in &mut self.endpoints {
                endpoint.history.discard_before(self.next_second);
            }
        }
        records
    }

    /// Returns true if every probe that was scheduled in the given second,
    /// on any endpoint, has reached its outcome.
    fn is_complete(&self, second: u64) -> bool {
        let begin = history::start_of_second(second);
        let end = history::start_of_second(second.saturating_add(1));
        let mut scheduled_in_all = 0;
        for endpoint in &self.endpoints {
            for kind in ProbeKind::ALL {
                let scheduled = endpoint.timetables.of(kind).slots_between(begin, end);
                let known = match endpoint.history.second(second) {
                    Some(samples) => samples.probe(kind).probes(),
                    None => 0,
                };
                if known < scheduled {
                    return false;
                }
                scheduled_in_all += scheduled;
            }
        }
        // A second without a scheduled probe lies after the end of a run
        // with `--count`. No sample will ever come for it, and there is
        // nothing to write about it.
        scheduled_in_all > 0
    }

    fn record_of(&self, second: u64) -> IntervalRecord {
        let has_export = self.deepest_probe == ProbeKind::Getattr;
        let nothing = Second::default();
        let mut endpoints = Vec::with_capacity(self.endpoints.len());
        for endpoint in &self.endpoints {
            let samples = endpoint.history.second(second).unwrap_or(&nothing);
            let layers = Layers::from_boundaries(samples.boundaries());
            endpoints.push(EndpointRecord {
                target: endpoint.target.clone(),
                address: endpoint.address.clone(),
                handshake: ProbeRecord::from_probe_second(samples.probe(ProbeKind::Handshake)),
                null: ProbeRecord::from_probe_second(samples.probe(ProbeKind::Null)),
                getattr: has_export
                    .then(|| ProbeRecord::from_probe_second(samples.probe(ProbeKind::Getattr))),
                layers: LayersRecord {
                    network_ns: nanoseconds(layers.network),
                    rpc_ns: nanoseconds(layers.rpc),
                    metadata_ns: has_export.then(|| nanoseconds(layers.metadata)),
                },
            });
        }
        let timestamp_ms = self.wall_clock_start.map(|start| {
            let begin = start.saturating_add(history::start_of_second(second));
            // Milliseconds since 1970 fit in 64 bits for the next 500
            // million years.
            u64::try_from(begin.as_millis()).unwrap_or(u64::MAX)
        });
        IntervalRecord {
            second,
            timestamp_ms,
            endpoints,
        }
    }
}

/// One line of the output: everything measured in one second of the run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct IntervalRecord {
    /// Number of the second, counted from zero at the start of the run. It
    /// holds the probes that were scheduled in it, whenever their answers
    /// arrived.
    pub second: u64,
    /// Wall-clock time at which the second began, in milliseconds since the
    /// start of 1970 (UTC), or `null` if the wall clock is set to a time
    /// before that.
    pub timestamp_ms: Option<u64>,
    /// One entry for each endpoint, in the order they are probed in.
    pub endpoints: Vec<EndpointRecord>,
}

/// What one endpoint measured in one second.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct EndpointRecord {
    /// The target as it was given on the command line.
    pub target: String,
    /// The address that was probed. A name with several addresses has one
    /// entry for each.
    pub address: String,
    /// The TCP handshakes.
    pub handshake: ProbeRecord,
    /// The NULL calls.
    pub null: ProbeRecord,
    /// The GETATTR calls. Left out of the line in a run without an export.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub getattr: Option<ProbeRecord>,
    /// The layers, estimated from the medians of this second.
    pub layers: LayersRecord,
}

/// The probes of one kind that were scheduled in one second.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct ProbeRecord {
    /// Number of probes answered within the timeout.
    pub answered: u64,
    /// Number of probes lost. They are in none of the latencies below.
    pub lost: u64,
    /// Number of probes the server answered with a refusal or an error.
    pub error_replies: u64,
    /// Number of probes sent more than a millisecond behind their
    /// schedule, which means the client itself was short of time.
    pub late_sends: u64,
    /// The lowest latency of the answered probes, in nanoseconds, or
    /// `null` if none was answered.
    pub min_ns: Option<u64>,
    /// The median latency of the answered probes, in nanoseconds.
    pub median_ns: Option<u64>,
    /// The highest latency of the answered probes, in nanoseconds.
    pub max_ns: Option<u64>,
}

impl ProbeRecord {
    fn from_probe_second(probe: &ProbeSecond) -> Self {
        let mut lowest: Option<Duration> = None;
        let mut highest: Option<Duration> = None;
        for &latency in probe.latencies() {
            if lowest.is_none_or(|lowest| latency < lowest) {
                lowest = Some(latency);
            }
            if highest.is_none_or(|highest| latency > highest) {
                highest = Some(latency);
            }
        }
        let known = probe.probes();
        Self {
            answered: known - probe.lost() - probe.error_replies(),
            lost: probe.lost(),
            error_replies: probe.error_replies(),
            late_sends: probe.late_sends(),
            min_ns: nanoseconds(lowest),
            median_ns: nanoseconds(probe.median()),
            max_ns: nanoseconds(highest),
        }
    }
}

/// The thickness of each layer in one second, in nanoseconds.
///
/// The layers are differences between medians of separate probes, so they
/// are estimates. A layer is `null` when a probe it rests on was not
/// answered in the second.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct LayersRecord {
    /// Time in the network: the median handshake.
    pub network_ns: Option<u64>,
    /// Time in the server's RPC layer: what the median NULL adds to that.
    pub rpc_ns: Option<u64>,
    /// Time in the server's metadata path: what the median GETATTR adds to
    /// the median NULL.
    ///
    /// The outer `None` is a run without an export, which has no such
    /// layer: the key is then left out. `Some(None)` is a second in which
    /// the layer is not known, written as `null`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub metadata_ns: Option<Option<u64>>,
}

/// Converts a latency to whole nanoseconds.
fn nanoseconds(latency: Option<Duration>) -> Option<u64> {
    // A latency is at most the timeout, a minute, which is far below the
    // 584 years that fit.
    latency.map(|latency| u64::try_from(latency.as_nanos()).unwrap_or(u64::MAX))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::endpoint;
    use crate::endpoint::EndpointId;
    use crate::sample::ProbeOutcome;
    use crate::schedule::Timetable;

    /// Timetables like those of a run with `--interval 250`: a handshake
    /// at 100 ms of each second, NULL at 0, 250, 500 and 750 ms, and
    /// GETATTR half an interval after each NULL. `limit` is the number of
    /// probes of each RPC type, and `handshake_limit` that of handshakes.
    fn timetables(
        limit: Option<u64>,
        handshake_limit: Option<u64>,
        has_export: bool,
    ) -> EndpointTimetables {
        let interval = Duration::from_millis(250);
        EndpointTimetables {
            handshake: Timetable {
                first_offset: Duration::from_millis(100),
                interval: Duration::from_secs(1),
                limit: handshake_limit,
            },
            null: Timetable {
                first_offset: Duration::ZERO,
                interval,
                limit,
            },
            getattr: Timetable {
                first_offset: interval / 2,
                interval,
                limit: if has_export { limit } else { Some(0) },
            },
        }
    }

    fn log_of(endpoint_count: usize, timetables: EndpointTimetables) -> IntervalLog {
        let mut targets = Vec::new();
        for last in 1..=endpoint_count {
            targets.push(format!("127.0.0.{last}"));
        }
        let endpoints = endpoint::resolve_targets(&targets).unwrap();
        let deepest_probe = if timetables.getattr.limit == Some(0) {
            ProbeKind::Null
        } else {
            ProbeKind::Getattr
        };
        IntervalLog::new(
            &endpoints,
            &vec![timetables; endpoint_count],
            deepest_probe,
            Some(Duration::from_millis(1_798_545_600_370)),
        )
    }

    fn sample(
        endpoint: usize,
        kind: ProbeKind,
        scheduled_ms: u64,
        outcome: ProbeOutcome,
    ) -> Sample {
        Sample {
            endpoint: EndpointId(endpoint),
            kind,
            scheduled_at: Duration::from_millis(scheduled_ms),
            sent_late: false,
            outcome,
        }
    }

    fn answered(micros: u64) -> ProbeOutcome {
        ProbeOutcome::Answered {
            latency: Duration::from_micros(micros),
        }
    }

    /// Records every probe of one second of one endpoint as answered: the
    /// handshake in 90 µs, each NULL in 140 µs and each GETATTR in 310 µs.
    fn record_healthy_second(log: &mut IntervalLog, endpoint: usize, second: u64) {
        let begin = second * 1000;
        log.record(&sample(
            endpoint,
            ProbeKind::Handshake,
            begin + 100,
            answered(90),
        ));
        for quarter in 0..4 {
            let null_at = begin + quarter * 250;
            log.record(&sample(endpoint, ProbeKind::Null, null_at, answered(140)));
            log.record(&sample(
                endpoint,
                ProbeKind::Getattr,
                null_at + 125,
                answered(310),
            ));
        }
    }

    #[test]
    fn a_second_is_written_when_its_last_probe_has_an_outcome() {
        let mut log = log_of(1, timetables(None, None, true));
        log.record(&sample(0, ProbeKind::Handshake, 100, answered(90)));
        for quarter in 0..4 {
            log.record(&sample(0, ProbeKind::Null, quarter * 250, answered(140)));
        }
        for quarter in 0..3 {
            let at = quarter * 250 + 125;
            log.record(&sample(0, ProbeKind::Getattr, at, answered(310)));
        }
        // The GETATTR probe scheduled at 875 ms is still on its way.
        assert_eq!(log.take_complete(), []);

        log.record(&sample(0, ProbeKind::Getattr, 875, answered(330)));
        let records = log.take_complete();
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].second, 0);
        // The record is handed out once.
        assert_eq!(log.take_complete(), []);
    }

    #[test]
    fn a_lost_probe_holds_back_its_second_and_the_seconds_after_it() {
        let mut log = log_of(1, timetables(None, None, true));
        // Second 0 is complete but for one NULL probe, whose answer has not
        // come. Seconds 1 and 2 are complete.
        log.record(&sample(0, ProbeKind::Handshake, 100, answered(90)));
        for quarter in 0..4 {
            if quarter != 2 {
                log.record(&sample(0, ProbeKind::Null, quarter * 250, answered(140)));
            }
            let at = quarter * 250 + 125;
            log.record(&sample(0, ProbeKind::Getattr, at, answered(310)));
        }
        record_healthy_second(&mut log, 0, 1);
        record_healthy_second(&mut log, 0, 2);
        assert_eq!(log.take_complete(), []);

        // Two seconds after it was sent, the probe is given up as lost.
        log.record(&sample(0, ProbeKind::Null, 500, ProbeOutcome::Lost));
        let records = log.take_complete();
        let mut seconds = Vec::new();
        for record in &records {
            seconds.push(record.second);
        }
        assert_eq!(seconds, [0, 1, 2]);
        assert_eq!(records[0].endpoints[0].null.answered, 3);
        assert_eq!(records[0].endpoints[0].null.lost, 1);
    }

    #[test]
    fn a_second_waits_for_every_endpoint() {
        let mut log = log_of(2, timetables(None, None, true));
        record_healthy_second(&mut log, 0, 0);
        assert_eq!(log.take_complete(), []);
        record_healthy_second(&mut log, 1, 0);
        let records = log.take_complete();
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].endpoints.len(), 2);
        assert_eq!(records[0].endpoints[0].address, "127.0.0.1");
        assert_eq!(records[0].endpoints[1].address, "127.0.0.2");
    }

    #[test]
    fn a_record_holds_the_counts_latencies_and_layers_of_its_second() {
        let mut log = log_of(1, timetables(None, None, true));
        log.record(&sample(0, ProbeKind::Handshake, 100, answered(90)));
        // NULL: 130, 150 and 170 µs, and one lost.
        log.record(&sample(0, ProbeKind::Null, 0, answered(150)));
        log.record(&sample(0, ProbeKind::Null, 250, answered(130)));
        log.record(&sample(0, ProbeKind::Null, 500, ProbeOutcome::Lost));
        log.record(&sample(0, ProbeKind::Null, 750, answered(170)));
        // GETATTR: 300, 310 and 2,000 µs, and one the server refused. The
        // one at 2,000 µs was sent late.
        log.record(&sample(0, ProbeKind::Getattr, 125, answered(310)));
        log.record(&sample(
            0,
            ProbeKind::Getattr,
            375,
            ProbeOutcome::ErrorReply,
        ));
        log.record(&Sample {
            sent_late: true,
            ..sample(0, ProbeKind::Getattr, 625, answered(2_000))
        });
        log.record(&sample(0, ProbeKind::Getattr, 875, answered(300)));

        let records = log.take_complete();
        assert_eq!(
            records,
            [IntervalRecord {
                second: 0,
                timestamp_ms: Some(1_798_545_600_370),
                endpoints: vec![EndpointRecord {
                    target: "127.0.0.1".to_string(),
                    address: "127.0.0.1".to_string(),
                    handshake: ProbeRecord {
                        answered: 1,
                        lost: 0,
                        error_replies: 0,
                        late_sends: 0,
                        min_ns: Some(90_000),
                        median_ns: Some(90_000),
                        max_ns: Some(90_000),
                    },
                    // The median of 130, 150 and 170 is 150.
                    null: ProbeRecord {
                        answered: 3,
                        lost: 1,
                        error_replies: 0,
                        late_sends: 0,
                        min_ns: Some(130_000),
                        median_ns: Some(150_000),
                        max_ns: Some(170_000),
                    },
                    // The median of 300, 310 and 2,000 is 310.
                    getattr: Some(ProbeRecord {
                        answered: 3,
                        lost: 0,
                        error_replies: 1,
                        late_sends: 1,
                        min_ns: Some(300_000),
                        median_ns: Some(310_000),
                        max_ns: Some(2_000_000),
                    }),
                    // 90, then 150 - 90, then 310 - 150.
                    layers: LayersRecord {
                        network_ns: Some(90_000),
                        rpc_ns: Some(60_000),
                        metadata_ns: Some(Some(160_000)),
                    },
                }],
            }]
        );
    }

    #[test]
    fn a_record_is_one_json_object_with_nanoseconds_and_nulls() {
        let mut log = log_of(1, timetables(None, None, true));
        // The handshake of this second was lost, so the network layer is
        // not known, and neither is how much of NULL is the RPC layer.
        log.record(&sample(0, ProbeKind::Handshake, 100, ProbeOutcome::Lost));
        for quarter in 0..4 {
            log.record(&sample(0, ProbeKind::Null, quarter * 250, answered(140)));
            let at = quarter * 250 + 125;
            log.record(&sample(0, ProbeKind::Getattr, at, answered(310)));
        }
        let records = log.take_complete();
        let line = serde_json::to_string(&records[0]).unwrap();
        assert_eq!(
            line,
            concat!(
                r#"{"second":0,"timestamp_ms":1798545600370,"endpoints":["#,
                r#"{"target":"127.0.0.1","address":"127.0.0.1","#,
                r#""handshake":{"answered":0,"lost":1,"error_replies":0,"late_sends":0,"#,
                r#""min_ns":null,"median_ns":null,"max_ns":null},"#,
                r#""null":{"answered":4,"lost":0,"error_replies":0,"late_sends":0,"#,
                r#""min_ns":140000,"median_ns":140000,"max_ns":140000},"#,
                r#""getattr":{"answered":4,"lost":0,"error_replies":0,"late_sends":0,"#,
                r#""min_ns":310000,"median_ns":310000,"max_ns":310000},"#,
                r#""layers":{"network_ns":null,"rpc_ns":null,"metadata_ns":170000}}]}"#,
            )
        );
    }

    #[test]
    fn without_an_export_a_record_has_no_getattr_and_no_metadata_layer() {
        let mut log = log_of(1, timetables(None, None, false));
        log.record(&sample(0, ProbeKind::Handshake, 100, answered(90)));
        for quarter in 0..4 {
            log.record(&sample(0, ProbeKind::Null, quarter * 250, answered(140)));
        }
        // No GETATTR probe is scheduled, so none is waited for.
        let records = log.take_complete();
        assert_eq!(records.len(), 1);
        let line = serde_json::to_string(&records[0]).unwrap();
        assert!(!line.contains("getattr"), "{line}");
        assert!(!line.contains("metadata_ns"), "{line}");
        assert!(
            line.ends_with(r#""layers":{"network_ns":90000,"rpc_ns":50000}}]}"#),
            "{line}"
        );
    }

    #[test]
    fn the_time_of_a_line_is_the_start_of_the_run_plus_its_second() {
        let mut log = log_of(1, timetables(None, None, true));
        for second in 0..3 {
            record_healthy_second(&mut log, 0, second);
        }
        let records = log.take_complete();
        assert_eq!(records[0].timestamp_ms, Some(1_798_545_600_370));
        assert_eq!(records[2].timestamp_ms, Some(1_798_545_602_370));
    }

    #[test]
    fn a_run_with_a_count_ends_with_its_last_second_and_is_written_whole() {
        // Six probes of each RPC type, 250 ms apart: four in second 0 and
        // two in second 1. Two handshakes cover that stretch.
        let mut log = log_of(1, timetables(Some(6), Some(2), true));
        record_healthy_second(&mut log, 0, 0);
        log.record(&sample(0, ProbeKind::Handshake, 1_100, answered(90)));
        for quarter in 0..2 {
            let null_at = 1_000 + quarter * 250;
            log.record(&sample(0, ProbeKind::Null, null_at, answered(140)));
            log.record(&sample(0, ProbeKind::Getattr, null_at + 125, answered(310)));
        }
        let records = log.take_complete();
        assert_eq!(records.len(), 2);
        assert_eq!(records[1].second, 1);
        assert_eq!(records[1].endpoints[0].null.answered, 2);
        // Nothing is scheduled after that, and nothing more is written.
        assert_eq!(log.take_complete(), []);
    }

    #[test]
    fn samples_may_arrive_in_any_order() {
        let mut log = log_of(1, timetables(None, None, true));
        // All of second 1 arrives before the last probe of second 0.
        record_healthy_second(&mut log, 0, 1);
        log.record(&sample(0, ProbeKind::Handshake, 100, answered(90)));
        for quarter in (0..4).rev() {
            let null_at = quarter * 250;
            log.record(&sample(0, ProbeKind::Getattr, null_at + 125, answered(310)));
            assert_eq!(log.take_complete(), []);
            log.record(&sample(0, ProbeKind::Null, null_at, answered(140)));
        }
        let records = log.take_complete();
        assert_eq!(records.len(), 2);
        assert_eq!(records[0].second, 0);
        assert_eq!(records[1].second, 1);
    }

    #[test]
    fn the_wall_clock_of_a_moment_follows_the_monotonic_clock() {
        let now = Instant::now();
        let earlier = wall_clock_at(now).unwrap();
        let later = wall_clock_at(now + Duration::from_secs(10)).unwrap();
        // The two readings are taken a moment apart, so allow a second.
        let difference = later.saturating_sub(earlier);
        assert!(
            difference >= Duration::from_secs(9) && difference <= Duration::from_secs(11),
            "{difference:?}"
        );
    }

    #[test]
    fn lines_are_written_one_object_to_a_line() {
        let mut log = log_of(1, timetables(None, None, false));
        for second in 0..2 {
            let begin = second * 1000;
            log.record(&sample(0, ProbeKind::Handshake, begin + 100, answered(90)));
            for quarter in 0..4 {
                let at = begin + quarter * 250;
                log.record(&sample(0, ProbeKind::Null, at, answered(140)));
            }
        }
        let mut output = Vec::new();
        for record in log.take_complete() {
            write_record(&mut output, &record).unwrap();
        }
        let text = String::from_utf8(output).unwrap();
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 2);
        assert!(text.ends_with('\n'));
        for (number, line) in lines.iter().enumerate() {
            let value: serde_json::Value = serde_json::from_str(line).unwrap();
            assert_eq!(value["second"], number);
            assert_eq!(value["endpoints"][0]["null"]["answered"], 4);
        }
    }
}
