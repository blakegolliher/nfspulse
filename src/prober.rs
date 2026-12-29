//! Probes one endpoint with NFS calls on a fixed schedule and reports every
//! result.
//!
//! One prober runs in its own thread per endpoint. It owns the endpoint's one
//! long-lived RPC connection and reports to the main thread through a
//! channel.
//!
//! The prober is a single loop: send every probe that is due, then wait for
//! replies until the next probe is due. Probes go out on the timetable of
//! [`Schedule`] whether or not earlier ones have been answered, so several
//! can be outstanding at once, and each reply is matched to its probe by XID.
//!
//! # Why the wait uses `poll`
//!
//! The simplest way to wait for a reply until a deadline is a socket read
//! timeout. The kernel counts that timeout in timer ticks and rounds it up.
//! Measured on Linux 5.14 with 1000 ticks a second, waiting for a deadline
//! this way woke up a median of 1.5 ms late, and more than 1 ms late 95% of
//! the time, so nearly every probe would have counted as a late send. `poll`
//! with a nanosecond timeout woke up a median of 0.14 ms late.

use std::collections::VecDeque;
use std::io;
use std::mem;
use std::net::{SocketAddr, TcpStream};
use std::sync::mpsc::Sender;
use std::thread;
use std::time::{Duration, Instant};

use rustix::event::{PollFd, PollFlags, Timespec};
use rustix::io::Errno;

use crate::connection;
use crate::endpoint::EndpointId;
use crate::event;
use crate::event::{Event, LinkState, ReceiverGone};
use crate::nfs3;
use crate::rpc;
use crate::rpc::{Credential, RecordAssembler, Rejection, Xid, XidSequence};
use crate::sample;
use crate::sample::{ProbeKind, ProbeOutcome, Sample};
use crate::schedule::{Schedule, Slot};

/// Delay before the first attempt to reconnect after a connection is lost.
/// It is short, because the usual cause is a server process restarting or an
/// address moving to another node, and both are over quickly.
const INITIAL_RECONNECT_DELAY: Duration = Duration::from_millis(250);

/// Longest delay between attempts to reconnect. The delay doubles after each
/// failure up to this value, which keeps a dead endpoint from being flooded
/// with connection attempts and still notices its return within seconds.
const MAX_RECONNECT_DELAY: Duration = Duration::from_secs(5);

/// Bytes asked of the socket in one read. A probe reply is about 100 bytes,
/// so this holds every reply that can pile up during a stall of many seconds.
const READ_BUFFER_SIZE: usize = 16 * 1024;

/// What a prober needs to know to probe one endpoint.
#[derive(Debug, Clone)]
pub struct ProberSettings {
    /// The endpoint, for labelling the samples.
    pub endpoint: EndpointId,
    /// Address of the endpoint's NFS port.
    pub address: SocketAddr,
    /// Start of the run. Every prober schedules its probes from this same
    /// moment, so samples from different endpoints line up in time.
    pub start: Instant,
    /// Time between probes.
    pub interval: Duration,
    /// Time after which an unanswered probe counts as lost.
    pub timeout: Duration,
    /// Number of probes to send, or `None` to probe until the main thread
    /// stops listening.
    pub count: Option<u64>,
}

/// Probes the endpoint until the configured number of probes has been sent
/// and resolved, or until the main thread stops listening.
///
/// `connection` is the RPC connection to start with. Pass `None` if the
/// endpoint could not be reached; the prober then starts in the down state
/// and tries to connect by itself.
pub fn run(settings: ProberSettings, connection: Option<TcpStream>, events: Sender<Event>) {
    let mut prober = Prober::new(settings, connection, events);
    // The only error is that nobody is listening any more, and then there is
    // nobody to report it to either.
    let _ = prober.probe_until_finished();
}

/// A probe that has been sent and is waiting for its reply.
#[derive(Debug)]
struct OutstandingProbe {
    xid: Xid,
    scheduled_at: Duration,
    sent_late: bool,
    /// Taken just before the request was written. The latency counts from
    /// here.
    sent_at: Instant,
    /// When the probe counts as lost.
    deadline: Instant,
}

/// The RPC connection and everything that only exists while it is up.
#[derive(Debug)]
struct Connection {
    stream: TcpStream,
    /// Holds the bytes of replies that have only partly arrived.
    assembler: RecordAssembler,
    /// Probes waiting for a reply, oldest first. Every probe has the same
    /// timeout, so the oldest is always the next to expire.
    outstanding: VecDeque<OutstandingProbe>,
}

/// Whether the prober has a connection.
#[derive(Debug)]
enum Link {
    Up(Connection),
    /// No connection. The next attempt to connect is made at `retry_at`.
    Down {
        retry_at: Instant,
    },
}

struct Prober {
    settings: ProberSettings,
    events: Sender<Event>,
    null_schedule: Schedule,
    xids: XidSequence,
    link: Link,
    /// How long to wait before the next attempt to connect; see
    /// [`Prober::go_down`].
    reconnect_delay: Duration,
    read_buffer: Vec<u8>,
    /// The last note sent, so that the same sentence is not repeated every
    /// few seconds while an endpoint stays down.
    last_note: Option<String>,
}

impl Prober {
    fn new(settings: ProberSettings, connection: Option<TcpStream>, events: Sender<Event>) -> Self {
        let null_schedule = Schedule::new(
            settings.start,
            Duration::ZERO,
            settings.interval,
            settings.count,
        );
        let link = match connection.and_then(|stream| Connection::try_new(stream).ok()) {
            Some(connection) => Link::Up(connection),
            // The caller could not connect, so the prober takes over the
            // attempts, starting at once.
            None => Link::Down {
                retry_at: Instant::now(),
            },
        };
        Self {
            settings,
            events,
            null_schedule,
            xids: XidSequence::new(),
            link,
            reconnect_delay: INITIAL_RECONNECT_DELAY,
            read_buffer: vec![0; READ_BUFFER_SIZE],
            last_note: None,
        }
    }

    /// Drops the connection, if there is one, and schedules the next attempt
    /// to connect. Returns the link as it was and the delay until the
    /// attempt. Each call doubles the delay of the one after it, until an
    /// answered probe resets it.
    fn go_down(&mut self) -> (Link, Duration) {
        let delay = self.reconnect_delay;
        self.reconnect_delay = next_reconnect_delay(delay);
        let down = Link::Down {
            retry_at: Instant::now() + delay,
        };
        (mem::replace(&mut self.link, down), delay)
    }

    /// The loop described in the module documentation.
    fn probe_until_finished(&mut self) -> Result<(), ReceiverGone> {
        self.report_link_state()?;
        loop {
            self.send_due_probes()?;
            self.expire_overdue_probes()?;
            if self.is_finished() {
                return self.emit(Event::Finished {
                    endpoint: self.settings.endpoint,
                });
            }
            self.reconnect_if_due()?;
            self.wait_for_replies()?;
        }
    }

    fn is_finished(&self) -> bool {
        let has_outstanding_probes = match &self.link {
            Link::Up(connection) => !connection.outstanding.is_empty(),
            Link::Down { .. } => false,
        };
        self.null_schedule.is_finished() && !has_outstanding_probes
    }

    /// Sends a probe for every slot of the timetable that has come due.
    fn send_due_probes(&mut self) -> Result<(), ReceiverGone> {
        let now = Instant::now();
        while let Some(slot) = self.null_schedule.take_due_slot(now) {
            self.send_probe(slot)?;
        }
        Ok(())
    }

    fn send_probe(&mut self, slot: Slot) -> Result<(), ReceiverGone> {
        let Link::Up(connection) = &mut self.link else {
            // Without a connection the probe cannot be sent. It still counts:
            // the endpoint failed to answer at this moment.
            return self.emit_sample(slot.offset, false, ProbeOutcome::Lost);
        };

        let xid = self.xids.allocate();
        let request = encode_null_request(xid);
        // The latency counts from here, just before the request is written.
        let sent_at = Instant::now();
        let write_result = write_request(&connection.stream, &request);
        let sent_late = sample::is_late_send(slot.due, sent_at);

        match write_result {
            Ok(()) => {
                connection.outstanding.push_back(OutstandingProbe {
                    xid,
                    scheduled_at: slot.offset,
                    sent_late,
                    sent_at,
                    deadline: sent_at + self.settings.timeout,
                });
                Ok(())
            }
            Err(error) => {
                self.emit_sample(slot.offset, sent_late, ProbeOutcome::Lost)?;
                self.disconnect(&format!("cannot send a request: {error}"))
            }
        }
    }

    /// Reports every probe whose deadline has passed as lost.
    fn expire_overdue_probes(&mut self) -> Result<(), ReceiverGone> {
        let now = Instant::now();
        while let Some(probe) = self.take_overdue_probe(now) {
            self.emit_sample(probe.scheduled_at, probe.sent_late, ProbeOutcome::Lost)?;
        }
        Ok(())
    }

    fn take_overdue_probe(&mut self, now: Instant) -> Option<OutstandingProbe> {
        let Link::Up(connection) = &mut self.link else {
            return None;
        };
        let oldest = connection.outstanding.front()?;
        if now < oldest.deadline {
            return None;
        }
        connection.outstanding.pop_front()
    }

    /// Tries to connect if there is no connection and the time for the next
    /// attempt has come.
    fn reconnect_if_due(&mut self) -> Result<(), ReceiverGone> {
        let Link::Down { retry_at } = self.link else {
            return Ok(());
        };
        if Instant::now() < retry_at {
            return Ok(());
        }

        let attempt = connection::connect(self.settings.address, self.settings.timeout)
            .map_err(|error| error.to_string())
            .and_then(|stream| Connection::try_new(stream).map_err(|error| error.to_string()));

        // The attempt blocks for up to the timeout. The slots that came due
        // meanwhile had no connection, so they are lost. They are recorded
        // now, while the link is still down, and not sent late in a burst.
        self.send_due_probes()?;

        match attempt {
            Ok(connection) => {
                self.link = Link::Up(connection);
                self.report_link_state()?;
                self.note("connected again".to_string())
            }
            Err(reason) => {
                let (_, delay) = self.go_down();
                self.note(format!(
                    "{reason}; trying again in {} ms",
                    delay.as_millis()
                ))
            }
        }
    }

    /// Waits until a reply arrives or the next thing is due, then handles
    /// whatever arrived.
    fn wait_for_replies(&mut self) -> Result<(), ReceiverGone> {
        let wake_at = self.next_wake_time();
        let Link::Up(connection) = &self.link else {
            thread::sleep(wake_at.saturating_duration_since(Instant::now()));
            return Ok(());
        };
        match wait_until_readable(&connection.stream, wake_at) {
            Ok(true) => self.read_replies(),
            Ok(false) => Ok(()),
            Err(error) => self.disconnect(&format!("cannot wait for replies: {error}")),
        }
    }

    /// Returns the earliest moment at which the loop has something to do
    /// without a reply arriving: a probe to send, a probe to expire, or a
    /// connection attempt to make.
    fn next_wake_time(&self) -> Instant {
        let next_send = self.null_schedule.next_slot().map(|slot| slot.due);
        let next_link_event = match &self.link {
            Link::Up(connection) => connection.outstanding.front().map(|probe| probe.deadline),
            Link::Down { retry_at } => Some(*retry_at),
        };
        let wake_times = [next_send, next_link_event];
        wake_times.into_iter().flatten().min().expect(
            "the loop only waits while unfinished, and then a probe is still to be sent or \
             still outstanding",
        )
    }

    /// Reads what the socket holds and handles every reply it completes.
    fn read_replies(&mut self) -> Result<(), ReceiverGone> {
        let Link::Up(connection) = &mut self.link else {
            return Ok(());
        };
        let read_result = read_available(&connection.stream, &mut self.read_buffer);
        // The latency of every reply completed by this read ends here, before
        // any decoding.
        let received_at = Instant::now();

        let length = match read_result {
            Ok(0) => return self.disconnect("the server closed the connection"),
            Ok(length) => length,
            Err(error)
                if error.kind() == io::ErrorKind::WouldBlock
                    || error.kind() == io::ErrorKind::Interrupted =>
            {
                return Ok(());
            }
            Err(error) => return self.disconnect(&format!("the connection failed: {error}")),
        };
        connection.assembler.extend(&self.read_buffer[..length]);

        loop {
            let Link::Up(connection) = &mut self.link else {
                return Ok(());
            };
            match connection.assembler.next_record() {
                Ok(Some(record)) => self.handle_reply(&record, received_at)?,
                Ok(None) => return Ok(()),
                // After a bad record mark the position of the next message is
                // unknown, so the connection cannot be used any further.
                Err(error) => return self.disconnect(&error.to_string()),
            }
        }
    }

    fn handle_reply(&mut self, record: &[u8], received_at: Instant) -> Result<(), ReceiverGone> {
        let reply = match rpc::decode_reply(record) {
            Ok(reply) => reply,
            Err(error) => return self.disconnect(&error.to_string()),
        };
        let Some(probe) = self.take_outstanding_probe(reply.xid) else {
            // The probe has already timed out and been reported as lost. Its
            // reply came too late to count, and the loss stands.
            return Ok(());
        };
        // An answer proves the connection works, so the next reconnect may
        // again be quick.
        self.reconnect_delay = INITIAL_RECONNECT_DELAY;

        let outcome = if received_at > probe.deadline {
            // The reply arrived in time to be read before the probe expired,
            // but after its deadline. Late is lost, however it is noticed.
            ProbeOutcome::Lost
        } else {
            match check_null_reply(reply.result) {
                Ok(()) => ProbeOutcome::Answered {
                    latency: received_at - probe.sent_at,
                },
                Err(reason) => {
                    self.note(reason)?;
                    ProbeOutcome::ErrorReply
                }
            }
        };
        self.emit_sample(probe.scheduled_at, probe.sent_late, outcome)
    }

    /// Removes and returns the outstanding probe with the given XID. Replies
    /// are matched by XID and never by order, because a server answers
    /// requests in whatever order it finishes them.
    fn take_outstanding_probe(&mut self, xid: Xid) -> Option<OutstandingProbe> {
        let Link::Up(connection) = &mut self.link else {
            return None;
        };
        let position = connection
            .outstanding
            .iter()
            .position(|probe| probe.xid == xid)?;
        connection.outstanding.remove(position)
    }

    /// Gives up the connection: every outstanding probe is lost, and the
    /// first attempt to reconnect is scheduled.
    fn disconnect(&mut self, reason: &str) -> Result<(), ReceiverGone> {
        let (previous_link, delay) = self.go_down();
        if let Link::Up(connection) = previous_link {
            for probe in connection.outstanding {
                self.emit_sample(probe.scheduled_at, probe.sent_late, ProbeOutcome::Lost)?;
            }
        }
        self.report_link_state()?;
        self.note(format!(
            "{reason}; reconnecting in {} ms",
            delay.as_millis()
        ))
    }

    fn report_link_state(&self) -> Result<(), ReceiverGone> {
        let state = match self.link {
            Link::Up(_) => LinkState::Up,
            Link::Down { .. } => LinkState::Down,
        };
        self.emit(Event::Link {
            endpoint: self.settings.endpoint,
            state,
        })
    }

    /// Sends a sentence for the user, unless it repeats the previous one.
    fn note(&mut self, text: String) -> Result<(), ReceiverGone> {
        if self.last_note.as_ref() == Some(&text) {
            return Ok(());
        }
        self.last_note = Some(text.clone());
        self.emit(Event::Note {
            endpoint: self.settings.endpoint,
            text,
        })
    }

    fn emit_sample(
        &self,
        scheduled_at: Duration,
        sent_late: bool,
        outcome: ProbeOutcome,
    ) -> Result<(), ReceiverGone> {
        let sample = Sample {
            endpoint: self.settings.endpoint,
            kind: ProbeKind::Null,
            scheduled_at,
            sent_late,
            outcome,
        };
        self.emit(Event::Sample(sample))
    }

    fn emit(&self, event: Event) -> Result<(), ReceiverGone> {
        event::send(&self.events, event)
    }
}

impl Connection {
    /// Prepares a connected stream for the prober's loop.
    fn try_new(stream: TcpStream) -> io::Result<Self> {
        // The loop must never block in a read or a write, or probes would go
        // out late. It waits in `poll` only.
        stream.set_nonblocking(true)?;
        Ok(Self {
            stream,
            assembler: RecordAssembler::new(),
            outstanding: VecDeque::new(),
        })
    }
}

/// Returns the delay that follows `delay` when another attempt fails: twice
/// as long, up to [`MAX_RECONNECT_DELAY`].
fn next_reconnect_delay(delay: Duration) -> Duration {
    delay.saturating_mul(2).min(MAX_RECONNECT_DELAY)
}

fn encode_null_request(xid: Xid) -> Vec<u8> {
    // NULL carries no credential: it does nothing a server would need to
    // authorize, and the probe should measure the bare RPC layer.
    rpc::encode_call(xid, nfs3::NULL, &Credential::None, &[])
}

/// Checks that a reply is a proper answer to a NULL probe. Returns a
/// sentence for the user if it is not.
fn check_null_reply(result: Result<&[u8], Rejection>) -> Result<(), String> {
    let results = result.map_err(|rejection| format!("NULL refused: {rejection}"))?;
    nfs3::decode_null_result(results).map_err(|error| error.to_string())
}

/// Writes one request in a single call, so that it leaves in one segment.
fn write_request(mut stream: &TcpStream, request: &[u8]) -> io::Result<()> {
    use std::io::Write;

    // The socket is in non-blocking mode. A request is about 100 bytes, so
    // the write only falls short when the send buffer is full, which means
    // the server has stopped reading. Waiting for room would stall the
    // schedule, and a partly written request would garble the stream, so
    // either case ends the connection.
    match stream.write(request) {
        Ok(written) if written == request.len() => Ok(()),
        Ok(_) => Err(io::Error::other("the send buffer is full")),
        Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
            Err(io::Error::other("the send buffer is full"))
        }
        Err(error) => Err(error),
    }
}

fn read_available(mut stream: &TcpStream, buffer: &mut [u8]) -> io::Result<usize> {
    use std::io::Read;

    stream.read(buffer)
}

/// Waits until `stream` has data to read or `deadline` passes. Returns true
/// if there is something to read, which includes the end of the stream and a
/// pending socket error.
fn wait_until_readable(stream: &TcpStream, deadline: Instant) -> io::Result<bool> {
    let remaining = deadline.saturating_duration_since(Instant::now());
    let timeout = Timespec::try_from(remaining)
        .expect("a wait ends at the next probe or timeout, at most a minute away");
    let mut descriptors = [PollFd::new(stream, PollFlags::IN)];
    match rustix::event::poll(&mut descriptors, Some(&timeout)) {
        Ok(ready_count) => Ok(ready_count > 0),
        // A signal cut the wait short. The loop checks its timetable and
        // comes back here.
        Err(Errno::INTR) => Ok(false),
        Err(errno) => Err(io::Error::from(errno)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_reconnect_delay_doubles_from_250_ms_to_5_s() {
        let mut delay = INITIAL_RECONNECT_DELAY;
        let mut delays = vec![delay];
        for _ in 0..6 {
            delay = next_reconnect_delay(delay);
            delays.push(delay);
        }
        let expected_milliseconds = [250, 500, 1000, 2000, 4000, 5000, 5000];
        let expected: Vec<Duration> = expected_milliseconds
            .iter()
            .map(|&ms| Duration::from_millis(ms))
            .collect();
        assert_eq!(delays, expected);
    }

    #[test]
    fn a_null_request_uses_auth_none() {
        let request = encode_null_request(Xid(1));
        // Bytes 28 to 31 hold the credential's flavor, after the record mark
        // and seven four-byte fields. Zero is AUTH_NONE.
        assert_eq!(request[28..32], [0, 0, 0, 0]);
        assert_eq!(request.len(), 44);
    }

    #[test]
    fn a_rejected_reply_names_the_probe_and_the_reason() {
        let reason = check_null_reply(Err(Rejection::ProgramUnavailable)).unwrap_err();
        assert!(reason.starts_with("NULL refused"), "{reason}");
        assert!(reason.contains("PROG_UNAVAIL"), "{reason}");
    }

    #[test]
    fn a_null_reply_with_results_is_not_an_answer() {
        assert_eq!(check_null_reply(Ok(&[])), Ok(()));
        assert!(check_null_reply(Ok(&[0, 0, 0, 0])).is_err());
    }
}
