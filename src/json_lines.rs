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
//! so [`SecondLog`] knows when it has heard about all of them. On a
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
use crate::history;
use crate::history::{History, ProbeSecond, Second};
use crate::options::Options;
use crate::probing::EndpointTimetables;
use crate::run;
use crate::run::{Run, RunError};
use crate::sample::{DeepestProbe, ProbeKind, Sample};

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
    let mut started = run::start(options)?;
    let mut log = SecondLog::new(
        &started.endpoints,
        &started.timetables,
        options.deepest_probe(),
        wall_clock_at(started.start),
    );
    let mut output = io::stdout().lock();
    match write_lines(&mut started, &mut log, &mut output) {
        Ok(()) => Ok(()),
        // The reader of the lines has gone away, as `head` does when it has
        // seen enough. That is an ordinary way for this mode to end.
        Err(error) if error.kind() == io::ErrorKind::BrokenPipe => Ok(()),
        Err(error) => Err(RunError::Output(error)),
    }
}

/// Returns the wall-clock time of a moment on the monotonic clock, or `None`
/// if the wall clock of this system cannot hold that time.
fn wall_clock_at(moment: Instant) -> Option<SystemTime> {
    let now = Instant::now();
    let wall_clock_now = SystemTime::now();
    if moment >= now {
        wall_clock_now.checked_add(moment.duration_since(now))
    } else {
        wall_clock_now.checked_sub(now.duration_since(moment))
    }
}

/// Takes in the samples of the run until it is over, and writes the line of
/// each second as it becomes complete.
fn write_lines(started: &mut Run, log: &mut SecondLog, output: &mut impl Write) -> io::Result<()> {
    while let Some(sample) = started.next_sample() {
        log.record(&sample);
        for line in log.take_complete() {
            write_line(output, &line)?;
        }
    }
    Ok(())
}

/// Writes one line and hands it on at once, so that a program reading the
/// lines sees each second when it is complete.
fn write_line(output: &mut impl Write, line: &SecondLine) -> io::Result<()> {
    let json = serde_json::to_string(line)
        .expect("a line holds only numbers and text, which always have a JSON form");
    writeln!(output, "{json}")?;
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

impl EndpointLog {
    /// Returns what the endpoint measured in the second with the given
    /// number.
    fn figures_of(&self, number: u64) -> EndpointFigures {
        // An endpoint without a sample in the second is written like one
        // whose second is empty: with counts of zero and no latency.
        let empty_second = Second::default();
        let second = self.history.second(number).unwrap_or(&empty_second);
        let layers = second.layers();

        // Only a run with an export has GETATTR probes and a metadata
        // layer. Any other run leaves both keys out of its lines.
        let getattr = match self.history.deepest_probe() {
            DeepestProbe::Getattr => {
                let probe = second.probe(ProbeKind::Getattr);
                Some(ProbeFigures::from_probe_second(probe))
            }
            DeepestProbe::Null => None,
        };
        let metadata_ns = match self.history.deepest_probe() {
            DeepestProbe::Getattr => Some(nanoseconds(layers.metadata)),
            DeepestProbe::Null => None,
        };

        EndpointFigures {
            target: self.target.clone(),
            address: self.address.clone(),
            handshake: ProbeFigures::from_probe_second(second.probe(ProbeKind::Handshake)),
            null: ProbeFigures::from_probe_second(second.probe(ProbeKind::Null)),
            getattr,
            layers: LayerFigures {
                network_ns: nanoseconds(layers.network),
                rpc_ns: nanoseconds(layers.rpc),
                metadata_ns,
            },
        }
    }
}

/// Collects the samples of a run and turns each second into a
/// [`SecondLine`] once the second is complete.
///
/// This is plain computation, without a clock or an output, so it can be
/// tested with samples made by hand.
#[derive(Debug, Clone)]
pub struct SecondLog {
    endpoints: Vec<EndpointLog>,
    /// Number of the oldest second that has not been written.
    next_second: u64,
    /// The wall-clock time at the start of the run, or `None` if it is not
    /// known.
    wall_clock_start: Option<SystemTime>,
}

impl SecondLog {
    /// Creates the log of a run. `timetables` holds the timetables of each
    /// endpoint in the order of `endpoints`. `wall_clock_start` is the
    /// wall-clock time at the start of the run, or `None` if it is not
    /// known.
    ///
    /// # Panics
    ///
    /// Panics if there is not one entry of `timetables` for each endpoint.
    pub fn new(
        endpoints: &[Endpoint],
        timetables: &[EndpointTimetables],
        deepest_probe: DeepestProbe,
        wall_clock_start: Option<SystemTime>,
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

    /// Returns the lines of the seconds that have become complete, oldest
    /// first, and forgets their samples. A second is only returned after
    /// every second before it.
    pub fn take_complete(&mut self) -> Vec<SecondLine> {
        let mut lines = Vec::new();
        while self.is_complete(self.next_second) {
            lines.push(self.line_of(self.next_second));
            self.next_second += 1;
            for endpoint in &mut self.endpoints {
                endpoint.history.discard_before(self.next_second);
            }
        }
        lines
    }

    /// Returns true if the line of the second with the given number can be
    /// written: at least one probe was scheduled in the second, and every
    /// probe that was scheduled in it, on any endpoint, has reached its
    /// outcome.
    ///
    /// A second without a scheduled probe lies after the end of a run with
    /// `--count`. No sample will ever come for it and there is nothing to
    /// write about it, so it is never complete. That is what ends the loop
    /// of [`SecondLog::take_complete`] after the last second of such a run.
    fn is_complete(&self, number: u64) -> bool {
        let begin = history::start_of_second(number);
        let end = history::start_of_second(number.saturating_add(1));
        let mut scheduled_in_all = 0;
        for endpoint in &self.endpoints {
            for kind in ProbeKind::ALL {
                let scheduled = endpoint.timetables.of(kind).slots_between(begin, end);
                let known = match endpoint.history.second(number) {
                    Some(second) => second.probe(kind).probes(),
                    None => 0,
                };
                if known < scheduled {
                    return false;
                }
                scheduled_in_all += scheduled;
            }
        }
        scheduled_in_all > 0
    }

    /// Returns the line of the second with the given number.
    fn line_of(&self, number: u64) -> SecondLine {
        let mut endpoints = Vec::with_capacity(self.endpoints.len());
        for endpoint in &self.endpoints {
            endpoints.push(endpoint.figures_of(number));
        }
        SecondLine {
            second: number,
            timestamp_ms: self.timestamp_ms(number),
            endpoints,
        }
    }

    /// Returns the wall-clock time at which the second with the given
    /// number began, in milliseconds since the start of 1970 (UTC). Returns
    /// `None` if the wall-clock time of the start of the run is not known,
    /// or if the wall clock was set to a time before 1970 then.
    fn timestamp_ms(&self, number: u64) -> Option<u64> {
        let start = self.wall_clock_start?.duration_since(UNIX_EPOCH).ok()?;
        let begin = start.saturating_add(history::start_of_second(number));
        // Milliseconds since 1970 fit in 64 bits for the next 500 million
        // years.
        Some(u64::try_from(begin.as_millis()).unwrap_or(u64::MAX))
    }
}

/// One line of the output: everything measured in one second of the run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SecondLine {
    /// Number of the second, counted from zero at the start of the run. It
    /// holds the probes that were scheduled in it, whenever their answers
    /// arrived.
    pub second: u64,
    /// Wall-clock time at which the second began, in milliseconds since the
    /// start of 1970 (UTC), or `null` if the wall clock is set to a time
    /// before that.
    pub timestamp_ms: Option<u64>,
    /// One entry for each endpoint, in the order they are probed in.
    pub endpoints: Vec<EndpointFigures>,
}

/// What one endpoint measured in one second.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct EndpointFigures {
    /// The target as it was given on the command line.
    pub target: String,
    /// The address that was probed. A name with several addresses has one
    /// entry for each.
    pub address: String,
    /// The TCP handshakes.
    pub handshake: ProbeFigures,
    /// The NULL calls.
    pub null: ProbeFigures,
    /// The GETATTR calls. Left out of the line in a run without an export.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub getattr: Option<ProbeFigures>,
    /// The layers, estimated from the medians of this second.
    pub layers: LayerFigures,
}

/// The probes of one kind that were scheduled in one second.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct ProbeFigures {
    /// Number of probes answered within the timeout.
    pub answered: u64,
    /// Number of probes lost. They are in none of the latencies below.
    pub lost: u64,
    /// Number of probes the server answered with a refusal or an error.
    pub error_replies: u64,
    /// Number of probes sent more than a millisecond behind their
    /// schedule, which means the client itself was short of time. The
    /// millisecond is
    /// [`LATE_SEND_THRESHOLD`](crate::sample::LATE_SEND_THRESHOLD).
    pub late_sends: u64,
    /// The lowest latency of the answered probes, in nanoseconds, or
    /// `null` if none was answered.
    pub min_ns: Option<u64>,
    /// The median latency of the answered probes, in nanoseconds.
    pub median_ns: Option<u64>,
    /// The highest latency of the answered probes, in nanoseconds.
    pub max_ns: Option<u64>,
}

impl ProbeFigures {
    /// Puts the outcomes of the probes of one kind in one second into the
    /// form they have in a line.
    fn from_probe_second(probe: &ProbeSecond) -> Self {
        Self {
            answered: probe.answered(),
            lost: probe.lost(),
            error_replies: probe.error_replies(),
            late_sends: probe.late_sends(),
            min_ns: nanoseconds(probe.fastest()),
            median_ns: nanoseconds(probe.median()),
            max_ns: nanoseconds(probe.slowest()),
        }
    }
}

/// The thickness of each layer in one second, in nanoseconds.
///
/// The layers are differences between medians of separate probes, so they
/// are estimates. A layer is `null` when a probe it rests on was not
/// answered in the second.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct LayerFigures {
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

    /// Timetables like those of a run with `--interval 250` and an export,
    /// and without `--count`: a handshake at 100 ms of each second, NULL at
    /// 0, 250, 500 and 750 ms, and GETATTR half an interval after each
    /// NULL.
    fn timetables_with_export() -> EndpointTimetables {
        let interval = Duration::from_millis(250);
        EndpointTimetables {
            handshake: Timetable {
                first_offset: Duration::from_millis(100),
                interval: Duration::from_secs(1),
                limit: None,
            },
            null: Timetable {
                first_offset: Duration::ZERO,
                interval,
                limit: None,
            },
            getattr: Timetable {
                first_offset: interval / 2,
                interval,
                limit: None,
            },
        }
    }

    /// The same timetables for a run without an export, in which no GETATTR
    /// probe is ever due.
    fn timetables_without_export() -> EndpointTimetables {
        let mut timetables = timetables_with_export();
        timetables.getattr.limit = Some(0);
        timetables
    }

    /// Returns the log of a run with an export against the given number of
    /// endpoints.
    fn log_with_export(endpoint_count: usize) -> SecondLog {
        log_of(
            endpoint_count,
            timetables_with_export(),
            DeepestProbe::Getattr,
        )
    }

    /// Returns the log of a run without an export against the given number
    /// of endpoints.
    fn log_without_export(endpoint_count: usize) -> SecondLog {
        log_of(
            endpoint_count,
            timetables_without_export(),
            DeepestProbe::Null,
        )
    }

    /// Returns the log of a run against the addresses 127.0.0.1, 127.0.0.2
    /// and so on, each with the given timetables. The run starts at a
    /// wall-clock time of 1,798,545,600,370 ms since 1970.
    fn log_of(
        endpoint_count: usize,
        timetables: EndpointTimetables,
        deepest_probe: DeepestProbe,
    ) -> SecondLog {
        let mut targets = Vec::new();
        for last in 1..=endpoint_count {
            targets.push(format!("127.0.0.{last}"));
        }
        let endpoints = endpoint::resolve_targets(&targets).unwrap();
        SecondLog::new(
            &endpoints,
            &vec![timetables; endpoint_count],
            deepest_probe,
            Some(UNIX_EPOCH + Duration::from_millis(1_798_545_600_370)),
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

    fn answered(latency: Duration) -> ProbeOutcome {
        ProbeOutcome::Answered { latency }
    }

    fn micros(value: u64) -> Duration {
        Duration::from_micros(value)
    }

    /// Records every probe of one second of one endpoint as answered: the
    /// handshake in 90 µs, each NULL in 140 µs and each GETATTR in 310 µs.
    fn record_healthy_second(log: &mut SecondLog, endpoint: usize, number: u64) {
        let begin = number * 1000;
        log.record(&sample(
            endpoint,
            ProbeKind::Handshake,
            begin + 100,
            answered(micros(90)),
        ));
        for quarter in 0..4 {
            let null_at = begin + quarter * 250;
            log.record(&sample(
                endpoint,
                ProbeKind::Null,
                null_at,
                answered(micros(140)),
            ));
            log.record(&sample(
                endpoint,
                ProbeKind::Getattr,
                null_at + 125,
                answered(micros(310)),
            ));
        }
    }

    #[test]
    fn a_second_is_written_when_its_last_probe_has_an_outcome() {
        let mut log = log_with_export(1);
        log.record(&sample(0, ProbeKind::Handshake, 100, answered(micros(90))));
        for quarter in 0..4 {
            let at = quarter * 250;
            log.record(&sample(0, ProbeKind::Null, at, answered(micros(140))));
        }
        for quarter in 0..3 {
            let at = quarter * 250 + 125;
            log.record(&sample(0, ProbeKind::Getattr, at, answered(micros(310))));
        }
        // The GETATTR probe scheduled at 875 ms is still on its way.
        assert_eq!(log.take_complete(), []);

        log.record(&sample(0, ProbeKind::Getattr, 875, answered(micros(330))));
        let lines = log.take_complete();
        assert_eq!(lines.len(), 1);
        assert_eq!(lines[0].second, 0);
        // The line is handed out once.
        assert_eq!(log.take_complete(), []);
    }

    #[test]
    fn a_lost_probe_holds_back_its_second_and_the_seconds_after_it() {
        let mut log = log_with_export(1);
        // Second 0 is complete but for one NULL probe, whose answer has not
        // come. Seconds 1 and 2 are complete.
        log.record(&sample(0, ProbeKind::Handshake, 100, answered(micros(90))));
        for quarter in 0..4 {
            let null_at = quarter * 250;
            if quarter != 2 {
                log.record(&sample(0, ProbeKind::Null, null_at, answered(micros(140))));
            }
            let at = null_at + 125;
            log.record(&sample(0, ProbeKind::Getattr, at, answered(micros(310))));
        }
        record_healthy_second(&mut log, 0, 1);
        record_healthy_second(&mut log, 0, 2);
        assert_eq!(log.take_complete(), []);

        // Two seconds after it was sent, the probe is given up as lost.
        log.record(&sample(0, ProbeKind::Null, 500, ProbeOutcome::Lost));
        let lines = log.take_complete();
        let mut seconds = Vec::new();
        for line in &lines {
            seconds.push(line.second);
        }
        assert_eq!(seconds, [0, 1, 2]);
        assert_eq!(lines[0].endpoints[0].null.answered, 3);
        assert_eq!(lines[0].endpoints[0].null.lost, 1);
    }

    #[test]
    fn a_second_waits_for_every_endpoint() {
        let mut log = log_with_export(2);
        record_healthy_second(&mut log, 0, 0);
        assert_eq!(log.take_complete(), []);
        record_healthy_second(&mut log, 1, 0);
        let lines = log.take_complete();
        assert_eq!(lines.len(), 1);
        assert_eq!(lines[0].endpoints.len(), 2);
        assert_eq!(lines[0].endpoints[0].address, "127.0.0.1");
        assert_eq!(lines[0].endpoints[1].address, "127.0.0.2");
    }

    #[test]
    fn a_line_holds_the_counts_latencies_and_layers_of_its_second() {
        let mut log = log_with_export(1);
        log.record(&sample(0, ProbeKind::Handshake, 100, answered(micros(90))));
        // NULL: 130, 150 and 170 µs, and one lost.
        log.record(&sample(0, ProbeKind::Null, 0, answered(micros(150))));
        log.record(&sample(0, ProbeKind::Null, 250, answered(micros(130))));
        log.record(&sample(0, ProbeKind::Null, 500, ProbeOutcome::Lost));
        log.record(&sample(0, ProbeKind::Null, 750, answered(micros(170))));
        // GETATTR: 300, 310 and 2,000 µs, and one the server refused. The
        // one at 2,000 µs was sent late.
        log.record(&sample(0, ProbeKind::Getattr, 125, answered(micros(310))));
        log.record(&sample(
            0,
            ProbeKind::Getattr,
            375,
            ProbeOutcome::ErrorReply,
        ));
        log.record(&Sample {
            sent_late: true,
            ..sample(0, ProbeKind::Getattr, 625, answered(micros(2_000)))
        });
        log.record(&sample(0, ProbeKind::Getattr, 875, answered(micros(300))));

        let lines = log.take_complete();
        assert_eq!(
            lines,
            [SecondLine {
                second: 0,
                timestamp_ms: Some(1_798_545_600_370),
                endpoints: vec![EndpointFigures {
                    target: "127.0.0.1".to_string(),
                    address: "127.0.0.1".to_string(),
                    handshake: ProbeFigures {
                        answered: 1,
                        lost: 0,
                        error_replies: 0,
                        late_sends: 0,
                        min_ns: Some(90_000),
                        median_ns: Some(90_000),
                        max_ns: Some(90_000),
                    },
                    // The median of 130, 150 and 170 is 150.
                    null: ProbeFigures {
                        answered: 3,
                        lost: 1,
                        error_replies: 0,
                        late_sends: 0,
                        min_ns: Some(130_000),
                        median_ns: Some(150_000),
                        max_ns: Some(170_000),
                    },
                    // The median of 300, 310 and 2,000 is 310.
                    getattr: Some(ProbeFigures {
                        answered: 3,
                        lost: 0,
                        error_replies: 1,
                        late_sends: 1,
                        min_ns: Some(300_000),
                        median_ns: Some(310_000),
                        max_ns: Some(2_000_000),
                    }),
                    // 90, then 150 - 90, then 310 - 150.
                    layers: LayerFigures {
                        network_ns: Some(90_000),
                        rpc_ns: Some(60_000),
                        metadata_ns: Some(Some(160_000)),
                    },
                }],
            }]
        );
    }

    #[test]
    fn a_line_is_one_json_object_with_nanoseconds_and_nulls() {
        let mut log = log_with_export(1);
        // The handshake of this second was lost, so the network layer is
        // not known, and neither is how much of NULL is the RPC layer.
        log.record(&sample(0, ProbeKind::Handshake, 100, ProbeOutcome::Lost));
        for quarter in 0..4 {
            let null_at = quarter * 250;
            log.record(&sample(0, ProbeKind::Null, null_at, answered(micros(140))));
            let at = null_at + 125;
            log.record(&sample(0, ProbeKind::Getattr, at, answered(micros(310))));
        }
        let lines = log.take_complete();
        let json = serde_json::to_string(&lines[0]).unwrap();
        assert_eq!(
            json,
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
    fn without_an_export_a_line_has_no_getattr_and_no_metadata_layer() {
        let mut log = log_without_export(1);
        log.record(&sample(0, ProbeKind::Handshake, 100, answered(micros(90))));
        for quarter in 0..4 {
            let at = quarter * 250;
            log.record(&sample(0, ProbeKind::Null, at, answered(micros(140))));
        }
        // No GETATTR probe is scheduled, so none is waited for.
        let lines = log.take_complete();
        assert_eq!(lines.len(), 1);
        let json = serde_json::to_string(&lines[0]).unwrap();
        assert!(!json.contains("getattr"), "{json}");
        assert!(!json.contains("metadata_ns"), "{json}");
        assert!(
            json.ends_with(r#""layers":{"network_ns":90000,"rpc_ns":50000}}]}"#),
            "{json}"
        );
    }

    #[test]
    fn the_time_of_a_line_is_the_start_of_the_run_plus_its_second() {
        let mut log = log_with_export(1);
        for second in 0..3 {
            record_healthy_second(&mut log, 0, second);
        }
        let lines = log.take_complete();
        assert_eq!(lines[0].timestamp_ms, Some(1_798_545_600_370));
        assert_eq!(lines[2].timestamp_ms, Some(1_798_545_602_370));
    }

    #[test]
    fn a_wall_clock_set_before_1970_gives_a_line_without_a_time() {
        let endpoints = endpoint::resolve_targets(&["127.0.0.1".to_string()]).unwrap();
        let ten_seconds_before_1970 = UNIX_EPOCH - Duration::from_secs(10);
        let mut log = SecondLog::new(
            &endpoints,
            &[timetables_with_export()],
            DeepestProbe::Getattr,
            Some(ten_seconds_before_1970),
        );
        record_healthy_second(&mut log, 0, 0);
        let lines = log.take_complete();
        assert_eq!(lines[0].timestamp_ms, None);
        assert!(
            serde_json::to_string(&lines[0])
                .unwrap()
                .starts_with(r#"{"second":0,"timestamp_ms":null,"#)
        );
    }

    #[test]
    fn a_run_with_a_count_ends_with_its_last_second_and_is_written_whole() {
        // Six probes of each RPC type, 250 ms apart: four in second 0 and
        // two in second 1. Two handshakes cover that stretch.
        let mut timetables = timetables_with_export();
        timetables.null.limit = Some(6);
        timetables.getattr.limit = Some(6);
        timetables.handshake.limit = Some(2);
        let mut log = log_of(1, timetables, DeepestProbe::Getattr);
        record_healthy_second(&mut log, 0, 0);
        log.record(&sample(
            0,
            ProbeKind::Handshake,
            1_100,
            answered(micros(90)),
        ));
        for quarter in 0..2 {
            let null_at = 1_000 + quarter * 250;
            log.record(&sample(0, ProbeKind::Null, null_at, answered(micros(140))));
            log.record(&sample(
                0,
                ProbeKind::Getattr,
                null_at + 125,
                answered(micros(310)),
            ));
        }
        let lines = log.take_complete();
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[1].second, 1);
        assert_eq!(lines[1].endpoints[0].null.answered, 2);
        // Nothing is scheduled after that, and nothing more is written.
        assert_eq!(log.take_complete(), []);
    }

    #[test]
    fn samples_may_arrive_in_any_order() {
        let mut log = log_with_export(1);
        // All of second 1 arrives before the last probe of second 0.
        record_healthy_second(&mut log, 0, 1);
        log.record(&sample(0, ProbeKind::Handshake, 100, answered(micros(90))));
        for quarter in (0..4).rev() {
            let null_at = quarter * 250;
            log.record(&sample(
                0,
                ProbeKind::Getattr,
                null_at + 125,
                answered(micros(310)),
            ));
            assert_eq!(log.take_complete(), []);
            log.record(&sample(0, ProbeKind::Null, null_at, answered(micros(140))));
        }
        let lines = log.take_complete();
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0].second, 0);
        assert_eq!(lines[1].second, 1);
    }

    #[test]
    fn the_wall_clock_of_a_moment_follows_the_monotonic_clock() {
        let now = Instant::now();
        let earlier = wall_clock_at(now).unwrap();
        let later = wall_clock_at(now + Duration::from_secs(10)).unwrap();
        // The two readings are taken a moment apart, so allow a second.
        let difference = later
            .duration_since(earlier)
            .expect("the later moment is not before the earlier one");
        assert!(
            difference >= Duration::from_secs(9) && difference <= Duration::from_secs(11),
            "{difference:?}"
        );
    }

    #[test]
    fn lines_are_written_one_object_to_a_line() {
        let mut log = log_without_export(1);
        for second in 0..2 {
            let begin = second * 1000;
            log.record(&sample(
                0,
                ProbeKind::Handshake,
                begin + 100,
                answered(micros(90)),
            ));
            for quarter in 0..4 {
                let at = begin + quarter * 250;
                log.record(&sample(0, ProbeKind::Null, at, answered(micros(140))));
            }
        }
        let mut output = Vec::new();
        for line in log.take_complete() {
            write_line(&mut output, &line).unwrap();
        }
        let text = String::from_utf8(output).unwrap();
        let written: Vec<&str> = text.lines().collect();
        assert_eq!(written.len(), 2);
        assert!(text.ends_with('\n'));
        for (number, json) in written.iter().enumerate() {
            let value: serde_json::Value = serde_json::from_str(json).unwrap();
            assert_eq!(value["second"], number);
            assert_eq!(value["endpoints"][0]["null"]["answered"], 4);
        }
    }
}
