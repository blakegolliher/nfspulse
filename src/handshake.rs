//! The TCP handshake probe, which measures the network layer.
//!
//! Once a second this probe opens a new TCP connection to the NFS port, times
//! how long `connect()` takes, and closes the connection again. `connect()`
//! returns when the server's SYN-ACK arrives. The server's kernel sends that
//! packet by itself, before the NFS service is told of the connection, so the
//! time is one network round trip plus kernel work and nothing else.
//!
//! The obvious alternative, the kernel's own round-trip estimate (`tcpi_rtt`
//! from `TCP_INFO`) for the RPC connection, is not used, because it does not
//! measure the network alone. A server often delays its acknowledgement of a
//! request and sends it together with the RPC reply. The kernel's estimate
//! then includes the time the server spent on the request, and a slow RPC
//! layer would hide inside the "network" figure.
//!
//! The handshake has a limit of its own: each one uses a new source port, so
//! on a network that balances flows over several paths it may travel a
//! different path than the RPC connection does.

use std::io;
use std::net::SocketAddr;
use std::sync::mpsc::Sender;
use std::thread;
use std::time::{Duration, Instant};

use socket2::{Domain, Protocol, SockAddr, Socket, Type};

use crate::endpoint::EndpointId;
use crate::event;
use crate::event::{Event, ReceiverGone};
use crate::sample;
use crate::sample::{ProbeKind, ProbeOutcome, Sample};
use crate::schedule::Timetable;

/// Time between handshake probes of one endpoint. A handshake costs the
/// server a connection setup and teardown, so it runs far less often than
/// the RPC probes.
pub const HANDSHAKE_INTERVAL: Duration = Duration::from_secs(1);

/// Longest time a handshake may take before it counts as lost, whatever
/// `--timeout` says.
///
/// The probe makes one blocking `connect()` at a time, so a handshake must be
/// over before the next one is due a second later, or the schedule would
/// slip. The bound costs nothing: Linux resends an unanswered SYN after one
/// second, so a handshake that is not complete after 900 ms has lost its
/// first SYN or SYN-ACK, and "lost" is the right word for it.
pub const MAX_HANDSHAKE_TIMEOUT: Duration = Duration::from_millis(900);

/// What the handshake probe needs to know to probe one endpoint.
#[derive(Debug, Clone)]
pub struct HandshakeSettings {
    /// The endpoint, for labelling the samples.
    pub endpoint: EndpointId,
    /// Address of the endpoint's NFS port.
    pub address: SocketAddr,
    /// Start of the run, shared with every other probing thread.
    pub start: Instant,
    /// Time from `start` to this endpoint's first handshake. It differs
    /// between endpoints, so that their probes are not due together.
    pub first_offset: Duration,
    /// The `--timeout` value. The probe uses it up to
    /// [`MAX_HANDSHAKE_TIMEOUT`].
    pub timeout: Duration,
    /// Number of handshakes to make, or `None` to go on until the main
    /// thread stops listening.
    pub count: Option<u64>,
}

impl HandshakeSettings {
    /// Returns when the handshakes are due.
    pub fn timetable(&self) -> Timetable {
        Timetable {
            first_offset: self.first_offset,
            interval: HANDSHAKE_INTERVAL,
            limit: self.count,
        }
    }
}

/// Returns how many handshake probes fit in a run of the given length: one
/// at the start and one for every further [`HANDSHAKE_INTERVAL`] begun.
pub fn probes_during(run_length: Duration) -> u64 {
    let intervals_begun = run_length
        .as_nanos()
        .div_ceil(HANDSHAKE_INTERVAL.as_nanos());
    u64::try_from(intervals_begun).unwrap_or(u64::MAX).max(1)
}

/// Probes the endpoint until the configured number of handshakes has been
/// made, or until the main thread stops listening.
pub fn run(settings: &HandshakeSettings, events: &Sender<Event>) {
    // The only error is that nobody is listening any more, and then there is
    // nobody to report it to either.
    let _ = probe_until_finished(settings, events);
}

fn probe_until_finished(
    settings: &HandshakeSettings,
    events: &Sender<Event>,
) -> Result<(), ReceiverGone> {
    let timeout = settings.timeout.min(MAX_HANDSHAKE_TIMEOUT);
    let mut schedule = settings.timetable().schedule(settings.start);
    while let Some(slot) = schedule.take_next_slot() {
        thread::sleep(slot.due.saturating_duration_since(Instant::now()));
        let handshake = shake_hands(settings.address, timeout);
        let sample = Sample {
            endpoint: settings.endpoint,
            kind: ProbeKind::Handshake,
            scheduled_at: slot.offset,
            sent_late: sample::is_late_send(slot.due, handshake.started_at),
            outcome: handshake.outcome,
        };
        event::send(events, Event::Sample(sample))?;
    }
    event::send(
        events,
        Event::Finished {
            endpoint: settings.endpoint,
        },
    )
}

/// One timed handshake.
struct Handshake {
    /// When `connect()` was called.
    started_at: Instant,
    outcome: ProbeOutcome,
}

/// Opens a connection to `address`, times the handshake, and closes the
/// connection in the normal way.
fn shake_hands(address: SocketAddr, timeout: Duration) -> Handshake {
    // Creating the socket is local work, so it stays outside the timed part.
    let socket = match Socket::new(
        Domain::for_address(address),
        Type::STREAM,
        Some(Protocol::TCP),
    ) {
        Ok(socket) => socket,
        // Without a socket no SYN was sent, and nothing came back.
        Err(_) => {
            return Handshake {
                started_at: Instant::now(),
                outcome: ProbeOutcome::Lost,
            };
        }
    };

    let started_at = Instant::now();
    let result = socket.connect_timeout(&SockAddr::from(address), timeout);
    let latency = started_at.elapsed();

    // Dropping the socket at the end of this function closes it with a
    // normal FIN exchange. No data was sent, so the server just sees a
    // client that connected and left.
    Handshake {
        started_at,
        outcome: outcome_of(result, latency),
    }
}

fn outcome_of(result: io::Result<()>, latency: Duration) -> ProbeOutcome {
    match result {
        Ok(()) => ProbeOutcome::Answered { latency },
        // The server answered the SYN with a reset: the network works, but
        // nothing listens on the port. That is an answer, but not a
        // handshake, so it gets no latency.
        Err(error) if error.kind() == io::ErrorKind::ConnectionRefused => ProbeOutcome::ErrorReply,
        Err(_) => ProbeOutcome::Lost,
    }
}

#[cfg(test)]
mod tests {
    use std::net::TcpListener;

    use super::*;

    #[test]
    fn a_run_always_has_a_handshake_at_its_start() {
        assert_eq!(probes_during(Duration::ZERO), 1);
        assert_eq!(probes_during(Duration::from_millis(500)), 1);
        assert_eq!(probes_during(Duration::from_secs(1)), 1);
    }

    #[test]
    fn a_longer_run_has_one_handshake_per_second_begun() {
        // 100 probes at 100 ms span 10 s: handshakes at 0 s, 1 s, ... 9 s.
        assert_eq!(probes_during(Duration::from_secs(10)), 10);
        assert_eq!(probes_during(Duration::from_millis(1001)), 2);
        assert_eq!(probes_during(Duration::from_millis(2500)), 3);
    }

    #[test]
    fn a_handshake_with_a_listening_port_is_answered() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let handshake = shake_hands(listener.local_addr().unwrap(), MAX_HANDSHAKE_TIMEOUT);
        match handshake.outcome {
            ProbeOutcome::Answered { latency } => assert!(latency < MAX_HANDSHAKE_TIMEOUT),
            other => panic!("expected an answer, got {other:?}"),
        }
    }

    #[test]
    fn a_refused_handshake_is_an_error_reply_and_not_a_latency() {
        // Bind a port and close it again, so that nothing listens there.
        let address = TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap();
        let handshake = shake_hands(address, MAX_HANDSHAKE_TIMEOUT);
        assert_eq!(handshake.outcome, ProbeOutcome::ErrorReply);
    }

    #[test]
    fn a_handshake_that_times_out_is_lost() {
        let timed_out = Err(io::Error::from(io::ErrorKind::TimedOut));
        assert_eq!(
            outcome_of(timed_out, Duration::from_millis(900)),
            ProbeOutcome::Lost
        );
        let unreachable = Err(io::Error::from(io::ErrorKind::HostUnreachable));
        assert_eq!(
            outcome_of(unreachable, Duration::from_millis(3)),
            ProbeOutcome::Lost
        );
    }
}
