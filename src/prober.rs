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
//! Nothing the server does keeps a probe from being sent. What does is the
//! client's own trouble: a probe that comes due while there is no
//! connection is lost, and so is one that the prober gets to more than the
//! timeout behind its time, as after the process was stopped and continued;
//! see [`sample::is_too_late_to_send`].
//!
//! NULL and GETATTR probes travel on the same connection, so both take the
//! same network path to the same server, and the difference between their
//! latencies is the server's doing. Each has its own timetable with the same
//! interval. The GETATTR timetable is shifted by half an interval, so that
//! the two requests do not arrive together and queue behind each other. For
//! the same reason each endpoint's timetables begin at their own offset, as
//! [`schedule::stagger`](crate::schedule::stagger) explains.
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
use std::io::{Read, Write};
use std::mem;
use std::net::{SocketAddr, TcpStream};
use std::sync::mpsc::Sender;
use std::thread;
use std::time::{Duration, Instant};

use rustix::event::{PollFd, PollFlags, Timespec};
use rustix::io::Errno;

use crate::connection::{Connector, SourcePort};
use crate::endpoint::EndpointId;
use crate::event;
use crate::event::{Event, LinkState, ReceiverGone};
use crate::nfs3;
use crate::nfs3::{FileHandle, GetattrOutcome};
use crate::root_handle;
use crate::root_handle::ExportSettings;
use crate::rpc;
use crate::rpc::{Credential, RecordAssembler, Rejection, Xid, XidSequence};
use crate::sample;
use crate::sample::{ProbeKind, ProbeOutcome, Sample};
use crate::schedule::{Schedule, Slot, Timetable};

/// Delay before the first attempt to reconnect after a connection is lost.
/// It is short, because the usual cause is a server process restarting or an
/// address moving to another node, and both are over quickly.
const INITIAL_RECONNECT_DELAY: Duration = Duration::from_millis(250);

/// Longest delay between attempts to reconnect. The delay doubles after each
/// failure up to this value, which keeps a dead endpoint from being flooded
/// with connection attempts and still notices its return within seconds.
const MAX_RECONNECT_DELAY: Duration = Duration::from_secs(5);

/// Bytes asked of the socket in one read. A probe reply is about 100 bytes,
/// so one read takes in about 160 replies. At the default interval of 100 ms
/// an endpoint is sent at most 20 RPC probes a second, and one read holds
/// every reply that can pile up during a stall of eight seconds. At the
/// shortest interval, 1 ms, it holds the replies of 80 ms. Replies that do
/// not fit stay in the socket, and the loop reads them on its next turn
/// without waiting.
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
    /// Time from `start` to this endpoint's first NULL probe. It differs
    /// between endpoints, so that their probes are not due together.
    pub first_offset: Duration,
    /// Time between probes of each type.
    pub interval: Duration,
    /// Time after which an unanswered probe counts as lost.
    pub timeout: Duration,
    /// Number of probes of each type to send, or `None` to probe until the
    /// main thread stops listening.
    pub count: Option<u64>,
    /// The kind of local port to connect from.
    pub source_port: SourcePort,
    /// The export whose root the GETATTR probes read, or `None` to send NULL
    /// probes only.
    pub export: Option<ExportSettings>,
}

impl ProberSettings {
    /// Returns when the NULL probes are due.
    pub fn null_timetable(&self) -> Timetable {
        Timetable {
            first_offset: self.first_offset,
            interval: self.interval,
            limit: self.count,
        }
    }

    /// Returns when the GETATTR probes are due: half an interval after the
    /// NULL probes, so that the two do not queue behind each other.
    ///
    /// Without an export there is nothing to ask GETATTR about, and the
    /// timetable has no slots.
    pub fn getattr_timetable(&self) -> Timetable {
        Timetable {
            first_offset: self.first_offset + self.interval / 2,
            interval: self.interval,
            limit: match self.export {
                Some(_) => self.count,
                None => Some(0),
            },
        }
    }
}

/// Probes the endpoint until the configured number of probes has been sent
/// and resolved, or until the main thread stops listening.
///
/// `stream` is the stream of the RPC connection to start with, already
/// connected, and `root_handle` the file handle of the export's root, if the
/// settings name an export. Pass `None` for what could not be had because the
/// endpoint was out of reach. The prober then starts in the down state and
/// gets both by itself.
pub fn run(
    settings: ProberSettings,
    stream: Option<TcpStream>,
    root_handle: Option<FileHandle>,
    events: Sender<Event>,
) {
    let mut prober = Prober::new(settings, stream, root_handle, events);
    // The only error is that nobody is listening any more, and then there is
    // nobody to report it to either.
    let _ = prober.probe_until_finished();
}

/// The two kinds of probe that travel on the RPC connection. The third kind,
/// the handshake, has a thread of its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RpcProbeKind {
    Null,
    Getattr,
}

impl RpcProbeKind {
    /// Returns the same kind as one of all three kinds of probe, which is
    /// what a sample carries.
    fn to_probe_kind(self) -> ProbeKind {
        match self {
            RpcProbeKind::Null => ProbeKind::Null,
            RpcProbeKind::Getattr => ProbeKind::Getattr,
        }
    }
}

/// A probe that has been sent and is waiting for its reply.
#[derive(Debug)]
struct OutstandingProbe {
    xid: Xid,
    kind: RpcProbeKind,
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

/// What [`Prober::open_connection`] achieved.
struct OpenedConnection {
    connection: Connection,
    /// Set if the file handle was fetched but the client could not be taken
    /// off the server's mount list afterwards.
    unmount_failure: Option<String>,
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

/// Returns the link that a prober starts with: up if it was handed a stream
/// it can use, and down otherwise.
fn initial_link(
    settings: &ProberSettings,
    stream: Option<TcpStream>,
    root_handle: Option<&FileHandle>,
) -> Link {
    // The prober takes over the attempts to connect, starting at once.
    let down = Link::Down {
        retry_at: Instant::now(),
    };
    let Some(stream) = stream else {
        return down;
    };
    // A connection is of no use for GETATTR probes without the handle they
    // ask about. If the handle is missing, the prober starts down and
    // fetches it as part of connecting.
    let lacks_root_handle = settings.export.is_some() && root_handle.is_none();
    if lacks_root_handle {
        return down;
    }
    match Connection::try_new(stream) {
        Ok(connection) => Link::Up(connection),
        // The stream cannot be used. The error is not reported, because the
        // prober opens another stream at once and reports the error if that
        // one fails in the same way.
        Err(_) => down,
    }
}

/// One endpoint's prober: its settings, its two schedules, and the state of
/// its connection.
struct Prober {
    settings: ProberSettings,
    events: Sender<Event>,
    null_schedule: Schedule,
    /// The schedule of the GETATTR probes. It has no slots when the settings
    /// name no export.
    getattr_schedule: Schedule,
    /// The file handle that the GETATTR probes ask about. It is fetched once
    /// and outlives the connection, because a server keeps handing out the
    /// same handle for the same directory.
    root_handle: Option<FileHandle>,
    xids: XidSequence,
    /// Opens the connection again whenever it fails, each time from a
    /// different source port than before.
    connector: Connector,
    link: Link,
    /// How long to wait before the next attempt to connect; see
    /// [`Prober::take_reconnect_delay`].
    reconnect_delay: Duration,
    read_buffer: Vec<u8>,
    /// The last note sent, so that the same sentence is not repeated every
    /// few seconds while an endpoint stays down.
    last_note: Option<String>,
}

impl Prober {
    fn new(
        settings: ProberSettings,
        stream: Option<TcpStream>,
        root_handle: Option<FileHandle>,
        events: Sender<Event>,
    ) -> Self {
        let null_schedule = Schedule::new(settings.null_timetable(), settings.start);
        let getattr_schedule = Schedule::new(settings.getattr_timetable(), settings.start);

        let mut connector =
            Connector::new(settings.address, settings.timeout, settings.source_port);
        if let Some(stream) = &stream {
            connector.avoid_source_port_of(stream);
        }
        let link = initial_link(&settings, stream, root_handle.as_ref());
        Self {
            settings,
            events,
            null_schedule,
            getattr_schedule,
            root_handle,
            xids: XidSequence::new(),
            connector,
            link,
            reconnect_delay: INITIAL_RECONNECT_DELAY,
            read_buffer: vec![0; READ_BUFFER_SIZE],
            last_note: None,
        }
    }

    /// The loop described in the module documentation.
    fn probe_until_finished(&mut self) -> Result<(), ReceiverGone> {
        self.report_link_state()?;
        loop {
            self.reconnect_if_due()?;
            self.send_due_probes()?;
            self.expire_overdue_probes()?;
            // Nothing may use up a slot between this check and the wait
            // below: the wait counts on something still being due.
            if self.is_finished() {
                return self.emit(Event::Finished {
                    endpoint: self.settings.endpoint,
                });
            }
            self.wait_for_replies()?;
        }
    }

    fn is_finished(&self) -> bool {
        let has_outstanding_probes = match &self.link {
            Link::Up(connection) => !connection.outstanding.is_empty(),
            Link::Down { .. } => false,
        };
        self.null_schedule.is_finished()
            && self.getattr_schedule.is_finished()
            && !has_outstanding_probes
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

        let attempt = self.open_connection();

        // The attempt blocks until the server answers or a timeout expires.
        // The slots that came due meanwhile had no connection, so they are
        // lost. Sending them on a connection that has just come up would
        // turn them into a burst of late probes.
        self.lose_due_probes()?;

        match attempt {
            Ok(opened) => {
                self.link = Link::Up(opened.connection);
                self.report_link_state()?;
                self.note("connected".to_string())?;
                match opened.unmount_failure {
                    Some(failure) => self.note(failure),
                    None => Ok(()),
                }
            }
            Err(reason) => {
                let delay = self.take_reconnect_delay();
                self.link = Link::Down {
                    retry_at: Instant::now() + delay,
                };
                self.note(format!(
                    "{reason}; trying again in {} ms",
                    delay.as_millis()
                ))
            }
        }
    }

    /// Opens the RPC connection. If GETATTR probes are wanted and the file
    /// handle they ask about is not known yet, fetches that as well: an
    /// endpoint that was out of reach when nfspulse started has had no chance
    /// to hand it out.
    ///
    /// Returns a sentence for the user if a step fails. The error is a
    /// sentence and not a type of its own, because the caller does nothing
    /// with it but show it in a note.
    fn open_connection(&mut self) -> Result<OpenedConnection, String> {
        let stream = self
            .connector
            .connect()
            .map_err(|error| error.to_string())?;

        let mut unmount_failure = None;
        if let Some(export) = &self.settings.export
            && self.root_handle.is_none()
        {
            let fetched = root_handle::fetch(self.settings.address, export, self.settings.timeout)
                .map_err(|error| error.to_string())?;
            self.root_handle = Some(fetched.handle);
            unmount_failure = fetched.unmount_failure;
        }

        let connection = Connection::try_new(stream).map_err(|error| error.to_string())?;
        Ok(OpenedConnection {
            connection,
            unmount_failure,
        })
    }

    /// Reports every slot of the two timetables that has come due as a lost
    /// probe, without sending anything.
    fn lose_due_probes(&mut self) -> Result<(), ReceiverGone> {
        let now = Instant::now();
        while let Some((kind, slot)) = self.take_due_slot(now) {
            self.emit_unsent(kind, slot)?;
        }
        Ok(())
    }

    /// Sends a probe for every slot of the two timetables that has come due.
    /// While there is no connection, each of them is reported as lost
    /// instead. So is a slot that the prober is too far behind to serve; see
    /// [`sample::is_too_late_to_send`].
    fn send_due_probes(&mut self) -> Result<(), ReceiverGone> {
        let now = Instant::now();
        while let Some((kind, slot)) = self.take_due_slot(now) {
            if sample::is_too_late_to_send(slot.due, now, self.settings.timeout) {
                self.emit_too_late_to_send(kind, slot)?;
            } else {
                self.send_probe(kind, slot)?;
            }
        }
        Ok(())
    }

    /// Takes the slot that is due at `now` from either timetable. If both
    /// have one, the earlier slot comes first, so that probes which come due
    /// together still leave in the order of their scheduled times.
    fn take_due_slot(&mut self, now: Instant) -> Option<(RpcProbeKind, Slot)> {
        let next_null = self.null_schedule.next_slot();
        let next_getattr = self.getattr_schedule.next_slot();
        let getattr_is_next = match (next_null, next_getattr) {
            (Some(null), Some(getattr)) => getattr.due < null.due,
            (None, Some(_)) => true,
            (_, None) => false,
        };
        if getattr_is_next {
            let slot = self.getattr_schedule.take_due_slot(now)?;
            Some((RpcProbeKind::Getattr, slot))
        } else {
            let slot = self.null_schedule.take_due_slot(now)?;
            Some((RpcProbeKind::Null, slot))
        }
    }

    /// Sends the probe of one slot and keeps it as outstanding. Without a
    /// connection the probe is reported as lost at once.
    fn send_probe(&mut self, kind: RpcProbeKind, slot: Slot) -> Result<(), ReceiverGone> {
        let Link::Up(connection) = &mut self.link else {
            return self.emit_unsent(kind, slot);
        };

        let xid = self.xids.allocate();
        let request = encode_request(
            kind,
            xid,
            self.settings.export.as_ref(),
            self.root_handle.as_ref(),
        );
        // While the link is up, every request can be encoded. Only a GETATTR
        // request needs anything: an export, without which no GETATTR slot
        // ever comes due, and the root handle, without which the link does
        // not come up (see `initial_link` and `open_connection`). Should a
        // request be missing all the same, the probe is lost like any other
        // that cannot be sent.
        let Some(request) = request else {
            return self.emit_unsent(kind, slot);
        };

        // The latency counts from here, just before the request is written.
        let sent_at = Instant::now();
        let write_result = write_request(&connection.stream, &request);
        let sent_late = sample::is_late_send(slot.due, sent_at);

        match write_result {
            Ok(()) => {
                connection.outstanding.push_back(OutstandingProbe {
                    xid,
                    kind,
                    scheduled_at: slot.offset,
                    sent_late,
                    sent_at,
                    deadline: sent_at + self.settings.timeout,
                });
                Ok(())
            }
            Err(error) => {
                self.emit_sample(kind, slot.offset, sent_late, ProbeOutcome::Lost)?;
                self.disconnect(&format!("cannot send a request: {error}"))
            }
        }
    }

    /// Reports every probe whose deadline has passed as lost.
    fn expire_overdue_probes(&mut self) -> Result<(), ReceiverGone> {
        let now = Instant::now();
        while let Some(overdue) = self.take_overdue_probe(now) {
            self.emit_lost(&overdue)?;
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
        let next_null = self.null_schedule.next_slot().map(|slot| slot.due);
        let next_getattr = self.getattr_schedule.next_slot().map(|slot| slot.due);
        let next_link_event = match &self.link {
            Link::Up(connection) => connection.outstanding.front().map(|probe| probe.deadline),
            Link::Down { retry_at } => Some(*retry_at),
        };
        let wake_times = [next_null, next_getattr, next_link_event];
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
        self.handle_complete_records(received_at)
    }

    /// Handles every reply that is complete in the bytes read so far. The
    /// read that completed them ended at `received_at`.
    fn handle_complete_records(&mut self, received_at: Instant) -> Result<(), ReceiverGone> {
        // The link is looked at again for every record, because handling a
        // reply that cannot be decoded gives up the connection, and the
        // records that were still to come go with it.
        while let Link::Up(connection) = &mut self.link {
            match connection.assembler.next_record() {
                Ok(Some(record)) => self.handle_reply(&record, received_at)?,
                Ok(None) => break,
                // After a bad record mark the position of the next message is
                // unknown, so the connection cannot be used any further.
                Err(error) => return self.disconnect(&error.to_string()),
            }
        }
        Ok(())
    }

    /// Decides the outcome of the probe that one reply answers, and reports
    /// it.
    fn handle_reply(&mut self, record: &[u8], received_at: Instant) -> Result<(), ReceiverGone> {
        let reply = match rpc::decode_reply(record) {
            Ok(reply) => reply,
            Err(error) => return self.disconnect(&error.to_string()),
        };
        let Some(answered) = self.take_outstanding_probe(reply.xid) else {
            // The probe has already timed out and been reported as lost. Its
            // reply came too late to count, and the loss stands.
            return Ok(());
        };
        // An answer proves the connection works, so the next reconnect may
        // again be quick.
        self.reconnect_delay = INITIAL_RECONNECT_DELAY;

        let outcome = if received_at > answered.deadline {
            // The reply came after the probe's deadline, and the loop read
            // it before it got round to expiring the probe. Which of the two
            // the loop notices first is chance, and the outcome must not
            // depend on it: a late reply is a lost probe either way.
            ProbeOutcome::Lost
        } else {
            match check_reply(answered.kind, reply.result) {
                Ok(()) => ProbeOutcome::Answered {
                    latency: received_at - answered.sent_at,
                },
                Err(reason) => {
                    self.note(reason)?;
                    ProbeOutcome::ErrorReply
                }
            }
        };
        self.emit_sample(
            answered.kind,
            answered.scheduled_at,
            answered.sent_late,
            outcome,
        )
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
        let delay = self.take_reconnect_delay();
        let down = Link::Down {
            retry_at: Instant::now() + delay,
        };
        let previous_link = mem::replace(&mut self.link, down);
        if let Link::Up(connection) = previous_link {
            for unanswered in &connection.outstanding {
                self.emit_lost(unanswered)?;
            }
        }
        self.report_link_state()?;
        self.note(format!(
            "{reason}; reconnecting in {} ms",
            delay.as_millis()
        ))
    }

    /// Returns how long to wait before the next attempt to connect, and
    /// doubles the wait before the attempt after it, up to
    /// [`MAX_RECONNECT_DELAY`]. An answered probe makes the wait short
    /// again.
    fn take_reconnect_delay(&mut self) -> Duration {
        let delay = self.reconnect_delay;
        self.reconnect_delay = next_reconnect_delay(delay);
        delay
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

    /// Reports a probe that could not be sent as lost. It still counts: the
    /// endpoint failed to answer at this moment.
    fn emit_unsent(&self, kind: RpcProbeKind, slot: Slot) -> Result<(), ReceiverGone> {
        // A request that was never written was not written late either. A
        // late send says that the client is struggling, and this loss is
        // not the client's doing.
        let sent_late = false;
        self.emit_sample(kind, slot.offset, sent_late, ProbeOutcome::Lost)
    }

    /// Reports a probe that was not sent because the prober was too far
    /// behind its timetable, as lost and as a late send. That it did not
    /// leave on time is the client's doing, with or without a connection.
    fn emit_too_late_to_send(&self, kind: RpcProbeKind, slot: Slot) -> Result<(), ReceiverGone> {
        let sent_late = true;
        self.emit_sample(kind, slot.offset, sent_late, ProbeOutcome::Lost)
    }

    /// Reports a probe that was sent and got no answer in time.
    fn emit_lost(&self, unanswered: &OutstandingProbe) -> Result<(), ReceiverGone> {
        self.emit_sample(
            unanswered.kind,
            unanswered.scheduled_at,
            unanswered.sent_late,
            ProbeOutcome::Lost,
        )
    }

    fn emit_sample(
        &self,
        kind: RpcProbeKind,
        scheduled_at: Duration,
        sent_late: bool,
        outcome: ProbeOutcome,
    ) -> Result<(), ReceiverGone> {
        let sample = Sample {
            endpoint: self.settings.endpoint,
            kind: kind.to_probe_kind(),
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

/// Returns the delay that follows `delay` when another attempt fails: twice
/// as long, up to [`MAX_RECONNECT_DELAY`].
fn next_reconnect_delay(delay: Duration) -> Duration {
    delay.saturating_mul(2).min(MAX_RECONNECT_DELAY)
}

/// Encodes the request of a probe.
///
/// A GETATTR request states who is asking and names the export's root by its
/// file handle, so it needs the settings of the export and the root handle.
/// Returns `None` if one of the two is missing.
fn encode_request(
    kind: RpcProbeKind,
    xid: Xid,
    export: Option<&ExportSettings>,
    root_handle: Option<&FileHandle>,
) -> Option<Vec<u8>> {
    match kind {
        // NULL carries no credential: it does nothing a server would need to
        // authorize, and the probe should measure the bare RPC layer.
        RpcProbeKind::Null => Some(rpc::encode_call(xid, nfs3::NULL, &Credential::None, &[])),
        RpcProbeKind::Getattr => {
            let export = export?;
            let root_handle = root_handle?;
            let arguments = nfs3::encode_getattr_arguments(root_handle);
            Some(rpc::encode_call(
                xid,
                nfs3::GETATTR,
                &export.credential,
                &arguments,
            ))
        }
    }
}

/// Checks that a reply is a proper answer to a probe. Returns a sentence for
/// the user if it is not. The error is a sentence and not a type of its own,
/// because the caller does nothing with it but show it in a note.
fn check_reply(kind: RpcProbeKind, result: Result<&[u8], Rejection>) -> Result<(), String> {
    match kind {
        RpcProbeKind::Null => {
            let results = result.map_err(|rejection| format!("NULL refused: {rejection}"))?;
            nfs3::decode_null_result(results).map_err(|error| error.to_string())
        }
        RpcProbeKind::Getattr => {
            let results = result.map_err(|rejection| format!("GETATTR refused: {rejection}"))?;
            match nfs3::decode_getattr_result(results) {
                Ok(GetattrOutcome::Attributes(_attributes)) => Ok(()),
                Ok(GetattrOutcome::Failed(status)) => Err(format!("GETATTR failed: {status}")),
                Err(error) => Err(error.to_string()),
            }
        }
    }
}

/// Writes one request in a single call, so that it leaves in one segment.
fn write_request(mut stream: &TcpStream, request: &[u8]) -> io::Result<()> {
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
    use std::sync::mpsc;

    use super::*;
    use crate::mount::ExportPath;
    use crate::root_handle::MountPort;

    fn settings(start: Instant, export: Option<ExportSettings>) -> ProberSettings {
        ProberSettings {
            endpoint: EndpointId(0),
            address: SocketAddr::from(([127, 0, 0, 1], 2049)),
            start,
            first_offset: Duration::ZERO,
            interval: Duration::from_millis(100),
            timeout: Duration::from_secs(2),
            count: Some(3),
            source_port: SourcePort::Ephemeral,
            export,
        }
    }

    fn export_settings() -> ExportSettings {
        ExportSettings {
            path: ExportPath::try_new("/data").unwrap(),
            mount_port: MountPort::Fixed(20048),
            credential: Credential::None,
            source_port: SourcePort::Ephemeral,
        }
    }

    /// Returns the kind and the scheduled time in milliseconds of every slot
    /// that is due one minute after `start`, in the order the prober takes
    /// them.
    fn due_slots(export: Option<ExportSettings>) -> Vec<(RpcProbeKind, u128)> {
        due_slots_with_offset(Duration::ZERO, export)
    }

    fn due_slots_with_offset(
        first_offset: Duration,
        export: Option<ExportSettings>,
    ) -> Vec<(RpcProbeKind, u128)> {
        let start = Instant::now();
        let (events, _receiver) = mpsc::channel();
        let settings = ProberSettings {
            first_offset,
            ..settings(start, export)
        };
        let mut prober = Prober::new(settings, None, None, events);
        let mut slots = Vec::new();
        while let Some((kind, slot)) = prober.take_due_slot(start + Duration::from_secs(60)) {
            slots.push((kind, slot.offset.as_millis()));
        }
        slots
    }

    #[test]
    fn getattr_probes_are_scheduled_half_an_interval_after_null_probes() {
        assert_eq!(
            due_slots(Some(export_settings())),
            [
                (RpcProbeKind::Null, 0),
                (RpcProbeKind::Getattr, 50),
                (RpcProbeKind::Null, 100),
                (RpcProbeKind::Getattr, 150),
                (RpcProbeKind::Null, 200),
                (RpcProbeKind::Getattr, 250),
            ]
        );
    }

    #[test]
    fn the_first_offset_shifts_both_timetables() {
        assert_eq!(
            due_slots_with_offset(Duration::from_millis(20), Some(export_settings())),
            [
                (RpcProbeKind::Null, 20),
                (RpcProbeKind::Getattr, 70),
                (RpcProbeKind::Null, 120),
                (RpcProbeKind::Getattr, 170),
                (RpcProbeKind::Null, 220),
                (RpcProbeKind::Getattr, 270),
            ]
        );
    }

    #[test]
    fn without_an_export_only_null_probes_are_scheduled() {
        assert_eq!(
            due_slots(None),
            [
                (RpcProbeKind::Null, 0),
                (RpcProbeKind::Null, 100),
                (RpcProbeKind::Null, 200)
            ]
        );
    }

    #[test]
    fn a_slot_in_the_future_is_not_taken() {
        let start = Instant::now() + Duration::from_secs(3600);
        let (events, _receiver) = mpsc::channel();
        let mut prober = Prober::new(settings(start, Some(export_settings())), None, None, events);
        assert_eq!(prober.take_due_slot(start - Duration::from_millis(1)), None);
        assert!(prober.take_due_slot(start).is_some());
        // The GETATTR slot is due 50 ms after the start and not before.
        assert_eq!(
            prober.take_due_slot(start + Duration::from_millis(49)),
            None
        );
    }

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
    fn a_rejected_reply_names_the_probe_and_the_reason() {
        let rejected = Err(Rejection::ProgramUnavailable);
        let reason = check_reply(RpcProbeKind::Null, rejected).unwrap_err();
        assert!(reason.starts_with("NULL refused"), "{reason}");
        assert!(reason.contains("PROG_UNAVAIL"), "{reason}");

        let reason = check_reply(RpcProbeKind::Getattr, rejected).unwrap_err();
        assert!(reason.starts_with("GETATTR refused"), "{reason}");
    }

    #[test]
    fn a_null_reply_with_results_is_not_an_answer() {
        assert_eq!(check_reply(RpcProbeKind::Null, Ok(&[])), Ok(()));
        assert!(check_reply(RpcProbeKind::Null, Ok(&[0, 0, 0, 0])).is_err());
    }

    #[test]
    fn a_getattr_reply_with_an_error_status_is_not_an_answer() {
        #[rustfmt::skip]
        let stale = [
            0x00, 0x00, 0x00, 0x46, // status: NFS3ERR_STALE (70)
        ];
        let reason = check_reply(RpcProbeKind::Getattr, Ok(&stale)).unwrap_err();
        assert!(reason.starts_with("GETATTR failed"), "{reason}");
        assert!(reason.contains("NFS3ERR_STALE"), "{reason}");
    }

    #[test]
    fn a_getattr_reply_without_attributes_is_not_an_answer() {
        #[rustfmt::skip]
        let ok_and_nothing_else = [
            0x00, 0x00, 0x00, 0x00, // status: NFS3_OK, but no attributes follow
        ];
        let reason = check_reply(RpcProbeKind::Getattr, Ok(&ok_and_nothing_else)).unwrap_err();
        assert!(reason.contains("malformed NFS reply"), "{reason}");
    }
}
