//! Starts the probing threads of a run.
//!
//! A run has two phases. In the setup phase the main thread prepares every
//! endpoint, one after another: it opens the RPC connection and, if GETATTR
//! probes are wanted, fetches the file handle they ask about. Only then does
//! the probing phase begin: the start of the run is fixed, and each endpoint
//! gets a thread for its RPC probes and a thread for its handshake probes.
//!
//! Doing the setup first means that no endpoint loses its first probes just
//! because its connection was still being opened when the timetable began.
//!
//! All threads count time from the same start, but each endpoint's probes
//! begin at an offset of their own, so that no two probes of a run are due
//! together. See [`schedule::stagger`] for the reason.

use std::error::Error;
use std::fmt;
use std::io;
use std::net::TcpStream;
use std::sync::mpsc::Sender;
use std::thread;
use std::time::{Duration, Instant};

use crate::connection;
use crate::connection::{ConnectError, ConnectStep, SourcePort};
use crate::endpoint::Endpoint;
use crate::event;
use crate::event::Event;
use crate::handshake;
use crate::handshake::HandshakeSettings;
use crate::nfs3::FileHandle;
use crate::prober;
use crate::prober::ProberSettings;
use crate::root_handle;
use crate::root_handle::{ExportSettings, FetchError};
use crate::sample::ProbeKind;
use crate::schedule;
use crate::schedule::Timetable;

/// Time between the end of the setup phase and the first probe. It lets every
/// thread start and reach its first wait before the first probe is due.
/// Starting a thread takes well under a millisecond, so 50 ms is enough for
/// hundreds of endpoints.
const START_DELAY: Duration = Duration::from_millis(50);

/// The parts of the command line that decide what is probed and how often.
#[derive(Debug, Clone)]
pub struct ProbePlan {
    /// TCP port of the NFS service on every endpoint.
    pub port: u16,
    /// Time between probes of each RPC type, per endpoint.
    pub interval: Duration,
    /// Time after which an unanswered probe counts as lost.
    pub timeout: Duration,
    /// Number of probes of each RPC type to send, or `None` for no limit.
    pub count: Option<u64>,
    /// The kind of local port the RPC connections are made from.
    pub source_port: SourcePort,
    /// The export whose root the GETATTR probes read, or `None` to leave
    /// GETATTR out.
    pub export: Option<ExportSettings>,
}

/// What the setup phase obtained for one endpoint.
struct Preparation {
    /// The connected stream of the RPC connection, or `None` if the endpoint
    /// is out of reach.
    stream: Option<TcpStream>,
    /// The file handle of the export's root, if the plan names an export and
    /// the endpoint is in reach.
    root_handle: Option<FileHandle>,
}

/// When each kind of probe of one endpoint is due, as time since the start
/// of the run.
///
/// Every probe on these timetables produces exactly one sample, so the main
/// thread can tell from them when it has heard about every probe of a
/// second.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EndpointTimetables {
    /// When the handshakes are due.
    pub handshake: Timetable,
    /// When the NULL probes are due.
    pub null: Timetable,
    /// When the GETATTR probes are due. Without an export in the plan this
    /// timetable has no slots.
    pub getattr: Timetable,
}

impl EndpointTimetables {
    /// Returns the timetable of one kind of probe.
    pub fn of(&self, kind: ProbeKind) -> Timetable {
        match kind {
            ProbeKind::Handshake => self.handshake,
            ProbeKind::Null => self.null,
            ProbeKind::Getattr => self.getattr,
        }
    }
}

/// What [`start`] set in motion.
#[derive(Debug, Clone)]
pub struct StartedProbes {
    /// The moment from which every probe's scheduled time is counted.
    pub start: Instant,
    /// Number of threads started. With a `count` in the plan, each of them
    /// sends one [`Event::Finished`] when it is done.
    pub thread_count: usize,
    /// The timetables of each endpoint, in the order of the endpoints.
    pub timetables: Vec<EndpointTimetables>,
}

/// Prepares every endpoint and starts its probing threads. The threads
/// report to `events`.
///
/// An endpoint that is out of reach is not an error: a note says why, and
/// its prober starts in the down state and keeps trying. The same goes for
/// an endpoint whose NFS port answers while the services that hand out the
/// export's file handle give no answer.
///
/// # Errors
///
/// Returns a [`StartError`] if something is wrong that waiting will not
/// cure: a socket or a thread cannot be had on this machine, or a server
/// that answers will not hand out the export's file handle.
pub fn start(
    endpoints: &[Endpoint],
    plan: &ProbePlan,
    events: &Sender<Event>,
) -> Result<StartedProbes, StartError> {
    let mut preparations = Vec::with_capacity(endpoints.len());
    for endpoint in endpoints {
        preparations.push(prepare(endpoint, plan, events)?);
    }

    let run_start = Instant::now() + START_DELAY;
    let mut thread_count = 0;
    let mut timetables = Vec::with_capacity(endpoints.len());
    for (position, (endpoint, preparation)) in endpoints.iter().zip(preparations).enumerate() {
        let offsets = schedule::stagger(position, endpoints.len(), plan.interval);
        let prober_settings = settings_for_prober(endpoint, plan, run_start, offsets.rpc);
        let handshake_settings =
            settings_for_handshake_probe(endpoint, plan, run_start, offsets.handshake);
        // The timetables come from the settings that the threads themselves
        // work from, so the main thread and the probing threads cannot
        // disagree about them.
        timetables.push(EndpointTimetables {
            handshake: handshake_settings.timetable(),
            null: prober_settings.null_timetable(),
            getattr: prober_settings.getattr_timetable(),
        });
        spawn_prober(prober_settings, preparation, events)?;
        spawn_handshake_probe(handshake_settings, events)?;
        thread_count += 2;
    }
    Ok(StartedProbes {
        start: run_start,
        thread_count,
        timetables,
    })
}

fn prepare(
    endpoint: &Endpoint,
    plan: &ProbePlan,
    events: &Sender<Event>,
) -> Result<Preparation, StartError> {
    let address = endpoint.socket_address(plan.port);
    let stream = match connection::connect(address, plan.timeout, plan.source_port) {
        Ok(stream) => stream,
        Err(error) if error.step == ConnectStep::PrepareSocket => {
            return Err(StartError::Socket(error));
        }
        Err(error) => {
            send_note(
                endpoint,
                events,
                format!("{error}; the endpoint starts as down"),
            );
            return Ok(Preparation {
                stream: None,
                root_handle: None,
            });
        }
    };

    let Some(export) = &plan.export else {
        return Ok(Preparation {
            stream: Some(stream),
            root_handle: None,
        });
    };
    let fetched = match root_handle::fetch(address, export, plan.timeout) {
        Ok(fetched) => fetched,
        // The NFS port answers, but the services that hand out the file
        // handle do not. That can pass, as on a server that is still
        // starting, and it must not keep the other endpoints from being
        // probed. The endpoint is treated like one whose NFS port is out of
        // reach: its prober starts down and fetches the handle when it
        // connects.
        Err(error) if error.is_out_of_reach() => {
            send_note(
                endpoint,
                events,
                format!("{error}; the endpoint starts as down"),
            );
            return Ok(Preparation {
                stream: None,
                root_handle: None,
            });
        }
        // A server answered and will not hand out the file handle. The
        // cause is the export's settings or the options given, and asking
        // again would not change the answer.
        Err(source) => {
            return Err(StartError::Export {
                endpoint: endpoint.label(),
                source,
            });
        }
    };
    if let Some(failure) = fetched.unmount_failure {
        send_note(endpoint, events, failure);
    }
    Ok(Preparation {
        stream: Some(stream),
        root_handle: Some(fetched.handle),
    })
}

fn send_note(endpoint: &Endpoint, events: &Sender<Event>, text: String) {
    let note = Event::Note {
        endpoint: endpoint.id,
        text,
    };
    // The caller of `start` holds the receiving end, so this cannot fail.
    let _ = event::send(events, note);
}

/// Returns the settings for the RPC probes of one endpoint. `first_offset`
/// is the time from `run_start` to the endpoint's first NULL probe.
fn settings_for_prober(
    endpoint: &Endpoint,
    plan: &ProbePlan,
    run_start: Instant,
    first_offset: Duration,
) -> ProberSettings {
    ProberSettings {
        endpoint: endpoint.id,
        address: endpoint.socket_address(plan.port),
        start: run_start,
        first_offset,
        interval: plan.interval,
        timeout: plan.timeout,
        count: plan.count,
        source_port: plan.source_port,
        export: plan.export.clone(),
    }
}

/// Returns the settings for the handshake probes of one endpoint.
/// `first_offset` is the time from `run_start` to the endpoint's first
/// handshake.
fn settings_for_handshake_probe(
    endpoint: &Endpoint,
    plan: &ProbePlan,
    run_start: Instant,
    first_offset: Duration,
) -> HandshakeSettings {
    HandshakeSettings {
        endpoint: endpoint.id,
        address: endpoint.socket_address(plan.port),
        start: run_start,
        first_offset,
        timeout: plan.timeout,
        count: plan
            .count
            .map(|count| handshake_count(plan.interval, count)),
    }
}

/// Returns how many handshakes go with `count` probes of each RPC type sent
/// `interval` apart: the handshakes cover the same stretch of time at their
/// own, slower rate. An endpoint's offset shifts that stretch as a whole, so
/// the number is the same for every endpoint.
fn handshake_count(interval: Duration, count: u64) -> u64 {
    // Each NULL probe stands for one interval of the run. A GETATTR probe is
    // sent half an interval after its NULL probe, which is still inside
    // that interval, so an export does not make the run longer.
    let probes = u32::try_from(count).unwrap_or(u32::MAX);
    let run_length = interval.saturating_mul(probes);
    let handshakes = Timetable {
        first_offset: Duration::ZERO,
        interval: handshake::HANDSHAKE_INTERVAL,
        limit: None,
    };
    handshakes.slots_before(run_length)
}

/// Starts the thread for the RPC probes of one endpoint.
fn spawn_prober(
    settings: ProberSettings,
    preparation: Preparation,
    events: &Sender<Event>,
) -> Result<(), StartError> {
    let events = events.clone();
    thread::Builder::new()
        .name(format!("rpc {}", settings.address.ip()))
        .spawn(move || {
            prober::run(
                settings,
                preparation.stream,
                preparation.root_handle,
                events,
            );
        })
        .map_err(StartError::Thread)?;
    Ok(())
}

/// Starts the thread for the handshake probes of one endpoint.
fn spawn_handshake_probe(
    settings: HandshakeSettings,
    events: &Sender<Event>,
) -> Result<(), StartError> {
    let events = events.clone();
    thread::Builder::new()
        .name(format!("handshake {}", settings.address.ip()))
        .spawn(move || handshake::run(&settings, &events))
        .map_err(StartError::Thread)?;
    Ok(())
}

/// Why the probing threads could not be started.
#[derive(Debug)]
pub enum StartError {
    /// The operating system refused to start a thread.
    Thread(io::Error),
    /// A socket could not be set up on this machine.
    Socket(ConnectError),
    /// A server answered and did not hand out the export's file handle.
    Export {
        /// The endpoint's label, as shown to the user.
        endpoint: String,
        /// What went wrong.
        source: FetchError,
    },
}

impl fmt::Display for StartError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            StartError::Thread(error) => write!(
                formatter,
                "cannot start a probing thread: {error}; try fewer targets, or raise the \
                 process limit with 'ulimit -u'"
            ),
            StartError::Socket(error) => write!(formatter, "{error}"),
            StartError::Export { endpoint, source } => write!(formatter, "{endpoint}: {source}"),
        }
    }
}

impl Error for StartError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            StartError::Thread(error) => Some(error),
            StartError::Socket(error) => Some(error),
            StartError::Export { source, .. } => Some(source),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const INTERVAL: Duration = Duration::from_millis(100);

    #[test]
    fn a_run_has_one_handshake_for_every_second_it_begins() {
        // Five probes take half a second, 25 take two and a half.
        assert_eq!(handshake_count(INTERVAL, 1), 1);
        assert_eq!(handshake_count(INTERVAL, 5), 1);
        assert_eq!(handshake_count(INTERVAL, 11), 2);
        assert_eq!(handshake_count(INTERVAL, 25), 3);
    }

    #[test]
    fn a_run_of_whole_seconds_has_no_handshake_after_its_last_probe() {
        // 100 probes fill ten seconds. The last NULL probe is due after
        // 9.9 s and the last GETATTR probe after 9.95 s, so a handshake at
        // 10 s would stand alone in an eleventh second.
        assert_eq!(handshake_count(INTERVAL, 10), 1);
        assert_eq!(handshake_count(INTERVAL, 100), 10);
        assert_eq!(handshake_count(Duration::from_secs(1), 10), 10);
    }
}
