//! Starts the probing threads of a run.
//!
//! A run has two phases. In the setup phase the main thread opens the RPC
//! connection to every endpoint, one after another. Only then does the
//! probing phase begin: the start of the run is fixed, and each endpoint gets
//! a thread for its RPC probes and a thread for its handshake probes.
//!
//! Doing the setup first means that no endpoint loses its first probes just
//! because its connection was still being opened when the timetable began.

use std::error::Error;
use std::fmt;
use std::io;
use std::net::TcpStream;
use std::sync::mpsc::Sender;
use std::thread;
use std::time::{Duration, Instant};

use crate::connection;
use crate::endpoint::Endpoint;
use crate::event;
use crate::event::Event;
use crate::handshake;
use crate::handshake::HandshakeSettings;
use crate::prober;
use crate::prober::ProberSettings;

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
}

/// Connects to every endpoint and starts its probing threads. The threads
/// report to `events`.
///
/// Returns the number of threads started. With a `count` in the plan, each
/// thread sends one [`Event::Finished`] when it is done.
///
/// An endpoint that cannot be reached is not an error: a note says why, and
/// its prober starts in the down state and keeps trying.
///
/// # Errors
///
/// Returns [`StartError`] if the operating system refuses to start a thread.
pub fn start(
    endpoints: &[Endpoint],
    plan: &ProbePlan,
    events: &Sender<Event>,
) -> Result<usize, StartError> {
    let mut connections = Vec::with_capacity(endpoints.len());
    for endpoint in endpoints {
        connections.push(connect_or_note(endpoint, plan, events));
    }

    let start = Instant::now() + START_DELAY;
    let mut thread_count = 0;
    for (endpoint, connection) in endpoints.iter().zip(connections) {
        start_prober(endpoint, connection, plan, start, events)?;
        start_handshake_probe(endpoint, plan, start, events)?;
        thread_count += 2;
    }
    Ok(thread_count)
}

fn connect_or_note(
    endpoint: &Endpoint,
    plan: &ProbePlan,
    events: &Sender<Event>,
) -> Option<TcpStream> {
    match connection::connect(endpoint.socket_address(plan.port), plan.timeout) {
        Ok(stream) => Some(stream),
        Err(error) => {
            let text = format!("{error}; the endpoint starts as down");
            // The caller holds the receiving end, so this cannot fail.
            let _ = event::send(
                events,
                Event::Note {
                    endpoint: endpoint.id,
                    text,
                },
            );
            None
        }
    }
}

fn start_prober(
    endpoint: &Endpoint,
    connection: Option<TcpStream>,
    plan: &ProbePlan,
    start: Instant,
    events: &Sender<Event>,
) -> Result<(), StartError> {
    let settings = ProberSettings {
        endpoint: endpoint.id,
        address: endpoint.socket_address(plan.port),
        start,
        interval: plan.interval,
        timeout: plan.timeout,
        count: plan.count,
    };
    let events = events.clone();
    thread::Builder::new()
        .name(format!("rpc {}", endpoint.ip()))
        .spawn(move || prober::run(settings, connection, events))
        .map_err(StartError)?;
    Ok(())
}

fn start_handshake_probe(
    endpoint: &Endpoint,
    plan: &ProbePlan,
    start: Instant,
    events: &Sender<Event>,
) -> Result<(), StartError> {
    // With a limit on the RPC probes, the handshakes cover the same stretch
    // of time at their own, slower rate.
    let count = plan.count.map(|count| {
        let probes = u32::try_from(count).unwrap_or(u32::MAX);
        handshake::probes_during(plan.interval.saturating_mul(probes))
    });
    let settings = HandshakeSettings {
        endpoint: endpoint.id,
        address: endpoint.socket_address(plan.port),
        start,
        timeout: plan.timeout,
        count,
    };
    let events = events.clone();
    thread::Builder::new()
        .name(format!("handshake {}", endpoint.ip()))
        .spawn(move || handshake::run(&settings, &events))
        .map_err(StartError)?;
    Ok(())
}

/// The error returned when a probing thread cannot be started.
#[derive(Debug)]
pub struct StartError(pub io::Error);

impl fmt::Display for StartError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "cannot start a probing thread: {}; try fewer targets, or raise the process limit \
             with 'ulimit -u'",
            self.0
        )
    }
}

impl Error for StartError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        Some(&self.0)
    }
}
