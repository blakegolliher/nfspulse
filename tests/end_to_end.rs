//! End-to-end tests: nfspulse against a fake NFS server on a loopback port.
//!
//! The helpers that more than one section uses come first. The tests follow
//! in six sections, each under a heading and with its own helpers at its
//! head:
//!
//! 1. the RPC prober,
//! 2. the handshake probe,
//! 3. a prober and a handshake probe side by side,
//! 4. fetching the root handle of an export,
//! 5. starting the probing threads of a run,
//! 6. the `nfspulse` command.
//!
//! The time limits in these tests are generous on purpose. A lower bound on a
//! latency is exact, because the fake server never answers early. An upper
//! bound depends on how busy the machine is, so each one leaves a wide margin.

mod support;

use std::net::{SocketAddr, TcpListener, TcpStream};
use std::process::{Command, Output};
use std::sync::mpsc;
use std::sync::mpsc::Receiver;
use std::thread;
use std::time::{Duration, Instant};

use nfspulse::connection;
use nfspulse::connection::SourcePort;
use nfspulse::endpoint;
use nfspulse::endpoint::EndpointId;
use nfspulse::event::{Event, LinkState};
use nfspulse::handshake;
use nfspulse::handshake::HandshakeSettings;
use nfspulse::mount::ExportPath;
use nfspulse::nfs3::FileHandle;
use nfspulse::prober;
use nfspulse::prober::ProberSettings;
use nfspulse::probing;
use nfspulse::probing::{ProbePlan, StartError};
use nfspulse::root_handle;
use nfspulse::root_handle::{ExportSettings, FetchError, MountPort};
use nfspulse::rpc::{AuthSys, Credential};
use nfspulse::sample::{ProbeKind, ProbeOutcome, Sample};
use nfspulse::schedule;
use nfspulse::statistics::{Layers, RunStatistics};
use socket2::{Domain, Protocol, SockAddr, Socket, Type};
use support::fake_nfs_server::{
    AUTH_FLAVOR_NONE, AUTH_FLAVOR_SYS, Behavior, EXPORT_PATH, FakeNfsServer, MOUNT_PROCEDURE_MNT,
    MOUNT_PROCEDURE_UMNT, MOUNT_PROGRAM, NFS_PROCEDURE_GETATTR, NFS_PROCEDURE_NULL, NFS_PROGRAM,
    PORTMAP_PROCEDURE_GETPORT, PORTMAP_PROGRAM, ROOT_HANDLE, ReceivedCall, Stall, UnixIdentity,
};

// Helpers that more than one section uses.

/// The longest any single test waits for the next event before it gives up.
const EVENT_WAIT_LIMIT: Duration = Duration::from_secs(30);

/// How far above the server's own delay a latency may lie on a busy machine.
const LATENCY_MARGIN: Duration = Duration::from_millis(500);

/// How far behind its scheduled time a probe may be sent on a busy machine.
const LATENESS_MARGIN: Duration = Duration::from_millis(250);

/// The user and the group that the tests' AUTH_SYS credential states.
const TEST_IDENTITY: UnixIdentity = UnixIdentity {
    uid: 1234,
    gid: 5678,
};

/// A timeout that no probe of a healthy test reaches.
const LONG_TIMEOUT: Duration = Duration::from_secs(5);

/// Time between the moment a test fixes the start of its run and the first
/// probe, so that the probing threads are waiting when the first probe is due.
const START_DELAY: Duration = Duration::from_millis(100);

/// The settings that the tests of a prober start from: five NULL probes,
/// 10 ms apart, to the server at `address`, and no export.
fn settings(address: SocketAddr) -> ProberSettings {
    ProberSettings {
        endpoint: EndpointId(0),
        address,
        start: Instant::now() + START_DELAY,
        first_offset: Duration::ZERO,
        interval: Duration::from_millis(10),
        timeout: LONG_TIMEOUT,
        count: Some(5),
        source_port: SourcePort::Ephemeral,
        export: None,
    }
}

/// Settings for the fake server's one export, with its MOUNT service found
/// in the way `mount_port` says.
fn export_settings(mount_port: MountPort) -> ExportSettings {
    let auth_sys = AuthSys::try_new(
        1,
        "test-client".to_string(),
        TEST_IDENTITY.uid,
        TEST_IDENTITY.gid,
    )
    .expect("the machine name is short");
    ExportSettings {
        path: ExportPath::try_new(EXPORT_PATH).expect("the export path is valid"),
        mount_port,
        credential: Credential::Sys(auth_sys),
        source_port: SourcePort::Ephemeral,
    }
}

fn root_handle_of_the_export() -> FileHandle {
    FileHandle::try_new(&ROOT_HANDLE).expect("the root handle is short")
}

fn connect(address: SocketAddr) -> TcpStream {
    connection::connect(address, LONG_TIMEOUT, SourcePort::Ephemeral)
        .expect("the fake server accepts connections")
}

/// Collects events until `thread_count` threads have reported that they are
/// finished.
fn collect_events(receiver: &Receiver<Event>, thread_count: usize) -> Vec<Event> {
    let mut events = Vec::new();
    let mut finished_threads = 0;
    while finished_threads < thread_count {
        let event = receiver
            .recv_timeout(EVENT_WAIT_LIMIT)
            .expect("the probing threads report their next event within the wait limit");
        if matches!(event, Event::Finished { .. }) {
            finished_threads += 1;
        }
        events.push(event);
    }
    events
}

/// Returns the samples of one kind among `events`, ordered by the time they
/// were scheduled.
fn samples_of(events: &[Event], kind: ProbeKind) -> Vec<Sample> {
    let mut samples = Vec::new();
    for event in events {
        if let Event::Sample(sample) = event
            && sample.kind == kind
        {
            samples.push(*sample);
        }
    }
    samples.sort_by_key(|sample| sample.scheduled_at);
    samples
}

fn link_states_of(events: &[Event]) -> Vec<LinkState> {
    let mut states = Vec::new();
    for event in events {
        if let Event::Link { state, .. } = event {
            states.push(*state);
        }
    }
    states
}

fn latency_of(sample: &Sample) -> Duration {
    match sample.outcome {
        ProbeOutcome::Answered { latency } => latency,
        other => panic!(
            "the probe scheduled at {:?} was {other:?}",
            sample.scheduled_at
        ),
    }
}

fn is_answered(sample: &Sample) -> bool {
    matches!(sample.outcome, ProbeOutcome::Answered { .. })
}

/// Returns the calls of one NFS procedure among `calls`, in the order they
/// arrived.
fn nfs_calls(calls: &[ReceivedCall], procedure: u32) -> Vec<ReceivedCall> {
    let mut selected = Vec::new();
    for call in calls {
        if call.program == NFS_PROGRAM && call.procedure == procedure {
            selected.push(*call);
        }
    }
    selected
}

/// Returns the program and procedure of every call, in the order they
/// arrived.
fn procedures_of(calls: &[ReceivedCall]) -> Vec<(u32, u32)> {
    let mut procedures = Vec::new();
    for call in calls {
        procedures.push((call.program, call.procedure));
    }
    procedures
}

/// A loopback port that refuses connections for as long as this value
/// lives.
///
/// Its socket is bound but does not listen. Holding the socket keeps the
/// kernel from giving the port to another test in the meantime.
struct ClosedPort {
    socket: Socket,
    address: SocketAddr,
}

impl ClosedPort {
    fn reserve() -> Self {
        let socket = Socket::new(Domain::IPV4, Type::STREAM, Some(Protocol::TCP))
            .expect("a TCP socket can be created");
        let any_port = SocketAddr::from(([127, 0, 0, 1], 0));
        socket
            .bind(&SockAddr::from(any_port))
            .expect("a loopback port is free");
        let address = socket
            .local_addr()
            .expect("a bound socket has an address")
            .as_socket()
            .expect("an IPv4 socket has an IP address");
        Self { socket, address }
    }

    /// Starts a fake server on the port, which opens it.
    fn open(self, behavior: Behavior) -> FakeNfsServer {
        const BACKLOG: i32 = 128;
        self.socket
            .listen(BACKLOG)
            .expect("a bound socket can listen");
        FakeNfsServer::start_on(TcpListener::from(self.socket), behavior)
    }
}

// Section 1: the RPC prober.
//
// `prober::run` probes the fake server from a thread of its own. Most of the
// rules of measurement are checked here.

/// Runs a prober until it is finished and returns everything it reported.
///
/// The prober starts on a connection that is already open, as
/// `probing::start` arranges for an endpoint in reach. If the settings name
/// an export, it is given the root handle as well.
fn run_prober(settings: ProberSettings) -> Vec<Event> {
    let stream = connect(settings.address);
    let root_handle = if settings.export.is_some() {
        Some(root_handle_of_the_export())
    } else {
        None
    };
    let (sender, receiver) = mpsc::channel();
    thread::spawn(move || prober::run(settings, Some(stream), root_handle, sender));
    collect_events(&receiver, 1)
}

/// Starts a prober that has neither a connection nor a root handle, as
/// `probing::start` does for an endpoint that is out of reach.
fn start_prober_without_connection(settings: ProberSettings) -> Receiver<Event> {
    let (sender, receiver) = mpsc::channel();
    thread::spawn(move || prober::run(settings, None, None, sender));
    receiver
}

#[test]
fn null_probes_are_sent_with_auth_none_and_answered() {
    let server = FakeNfsServer::start(Behavior::default());
    let events = run_prober(settings(server.address()));
    let samples = samples_of(&events, ProbeKind::Null);

    assert_eq!(samples.len(), 5);
    for (index, sample) in samples.iter().enumerate() {
        assert_eq!(
            sample.scheduled_at,
            Duration::from_millis(10) * index as u32
        );
        assert!(latency_of(sample) < LATENCY_MARGIN);
    }

    let calls = server.take_received_calls();
    assert_eq!(calls.len(), 5);
    for call in calls {
        assert_eq!(call.program, NFS_PROGRAM);
        assert_eq!(call.procedure, NFS_PROCEDURE_NULL);
        assert_eq!(call.credential_flavor, AUTH_FLAVOR_NONE);
    }
}

#[test]
fn a_delay_in_the_server_shows_in_the_latency() {
    let delay = Duration::from_millis(30);
    let server = FakeNfsServer::start(Behavior {
        null_delay: delay,
        ..Behavior::default()
    });
    let events = run_prober(settings(server.address()));
    let samples = samples_of(&events, ProbeKind::Null);

    assert_eq!(samples.len(), 5);
    for sample in &samples {
        let latency = latency_of(sample);
        assert!(latency >= delay, "{latency:?} is below the server's delay");
        assert!(
            latency < delay + LATENCY_MARGIN,
            "{latency:?} is far above the server's delay"
        );
    }
}

#[test]
fn replies_split_into_fragments_and_across_reads_are_reassembled() {
    let server = FakeNfsServer::start(Behavior {
        fragment_replies: true,
        ..Behavior::default()
    });
    let events = run_prober(settings(server.address()));
    let samples = samples_of(&events, ProbeKind::Null);

    assert_eq!(samples.len(), 5);
    for sample in &samples {
        assert!(latency_of(sample) < LATENCY_MARGIN);
    }
}

#[test]
fn replies_in_a_different_order_are_matched_by_xid() {
    // Every second call is answered 600 ms late, so its reply arrives after
    // the replies to the many calls sent after it. Matching replies to
    // requests by order would hand the slow latencies to the wrong probes.
    let slow_delay = Duration::from_millis(600);
    let server = FakeNfsServer::start(Behavior {
        slow_null_delay: Some(slow_delay),
        ..Behavior::default()
    });
    let events = run_prober(ProberSettings {
        interval: Duration::from_millis(20),
        count: Some(10),
        ..settings(server.address())
    });
    let samples = samples_of(&events, ProbeKind::Null);

    assert_eq!(samples.len(), 10);
    for (index, sample) in samples.iter().enumerate() {
        let latency = latency_of(sample);
        let is_slow_call = index % 2 == 1;
        if is_slow_call {
            assert!(latency >= slow_delay, "probe {index} took only {latency:?}");
            assert!(
                latency < slow_delay + LATENCY_MARGIN,
                "probe {index} took {latency:?}"
            );
        } else {
            assert!(latency < LATENCY_MARGIN, "probe {index} took {latency:?}");
        }
    }
}

#[test]
fn a_reply_slower_than_the_timeout_is_lost_and_stays_lost() {
    // Every reply arrives 150 ms after its probe's 50 ms timeout, while later
    // probes are in flight. None of them may turn a loss into an answer, and
    // none may be taken for the answer to a later probe.
    let server = FakeNfsServer::start(Behavior {
        null_delay: Duration::from_millis(200),
        ..Behavior::default()
    });
    let events = run_prober(ProberSettings {
        timeout: Duration::from_millis(50),
        count: Some(30),
        ..settings(server.address())
    });
    let samples = samples_of(&events, ProbeKind::Null);

    assert_eq!(
        samples.len(),
        30,
        "every probe must be reported, lost or not"
    );
    for sample in &samples {
        assert_eq!(sample.outcome, ProbeOutcome::Lost);
    }
    // Slow replies are not a broken connection, so the link stays up.
    assert_eq!(link_states_of(&events), [LinkState::Up]);
}

#[test]
fn an_endpoints_first_offset_delays_every_one_of_its_probes() {
    let server = FakeNfsServer::start(Behavior::default());
    let interval = Duration::from_millis(40);
    let first_offset = Duration::from_millis(30);
    let start = Instant::now() + START_DELAY;
    let events = run_prober(ProberSettings {
        start,
        first_offset,
        interval,
        count: Some(5),
        ..settings(server.address())
    });

    let samples = samples_of(&events, ProbeKind::Null);
    assert_eq!(samples.len(), 5);
    for (index, sample) in samples.iter().enumerate() {
        assert_eq!(sample.scheduled_at, first_offset + interval * index as u32);
    }
    let calls = nfs_calls(&server.take_received_calls(), NFS_PROCEDURE_NULL);
    assert_eq!(calls.len(), 5);
    for (index, call) in calls.iter().enumerate() {
        // A call cannot arrive before it is sent, so this bound is exact.
        let due = start + first_offset + interval * index as u32;
        assert!(
            call.received_at >= due,
            "NULL {index} was sent before its time"
        );
        let lateness = call.received_at - due;
        assert!(
            lateness < LATENESS_MARGIN,
            "NULL {index} was {lateness:?} late"
        );
    }
}

#[test]
fn probes_behind_schedule_are_sent_at_once_and_counted_as_late() {
    // The run "started" 500 ms ago, so the first five probes are overdue by
    // 500 to 100 ms the moment the prober begins. That is what a client short
    // of CPU looks like.
    let interval = Duration::from_millis(100);
    let overdue_probes = 5;
    let server = FakeNfsServer::start(Behavior::default());
    let events = run_prober(ProberSettings {
        start: Instant::now() - interval * overdue_probes,
        interval,
        count: Some(10),
        ..settings(server.address())
    });
    let samples = samples_of(&events, ProbeKind::Null);

    assert_eq!(samples.len(), 10);
    assert!(samples.iter().all(is_answered));
    for sample in &samples[..5] {
        assert!(
            sample.sent_late,
            "the probe at {:?} was overdue",
            sample.scheduled_at
        );
    }

    // The overdue probes left together. Had the prober kept them 100 ms
    // apart, as they were scheduled, the fifth would have reached the server
    // 400 ms after the first.
    let calls = server.take_received_calls();
    assert_eq!(calls.len(), 10);
    let first_to_fifth = calls[4].received_at - calls[0].received_at;
    assert!(
        first_to_fifth < LATENESS_MARGIN,
        "the overdue probes reached the server over {first_to_fifth:?}"
    );
}

#[test]
fn probes_further_behind_than_the_timeout_are_not_sent_and_count_as_lost_and_late() {
    // The run "started" 2,250 ms ago, as if the process had been stopped
    // for that long. With probes 500 ms apart and a timeout of a second,
    // the first three are behind by more than the timeout the moment the
    // prober begins: by 2,250, 1,750 and 1,250 ms. The next two are behind
    // by 750 and 250 ms, and the last is due in 250 ms.
    let interval = Duration::from_millis(500);
    let timeout = Duration::from_secs(1);
    let server = FakeNfsServer::start(Behavior::default());
    let events = run_prober(ProberSettings {
        start: Instant::now() - Duration::from_millis(2_250),
        interval,
        timeout,
        count: Some(6),
        ..settings(server.address())
    });
    let samples = samples_of(&events, ProbeKind::Null);

    // Every slot of the timetable has an outcome, in the order of the slots.
    assert_eq!(samples.len(), 6);
    for (position, sample) in (0..).zip(&samples) {
        assert_eq!(sample.scheduled_at, interval * position);
    }
    // The first three were given up: lost, and late.
    for sample in &samples[..3] {
        assert_eq!(sample.outcome, ProbeOutcome::Lost);
        assert!(sample.sent_late);
    }
    // The next two were sent late, as any probe behind schedule is.
    for sample in &samples[3..5] {
        assert!(is_answered(sample));
        assert!(sample.sent_late);
    }
    assert!(is_answered(&samples[5]));

    // The server never saw the probes that were given up.
    assert_eq!(server.take_received_calls().len(), 3);
}

#[test]
fn getattr_shares_the_connection_and_is_sent_half_an_interval_after_null() {
    let server = FakeNfsServer::start(Behavior::default());
    let interval = Duration::from_millis(40);
    let start = Instant::now() + START_DELAY;
    let mount_port = MountPort::Fixed(server.address().port());
    let events = run_prober(ProberSettings {
        start,
        interval,
        count: Some(10),
        export: Some(export_settings(mount_port)),
        ..settings(server.address())
    });

    let getattr_samples = samples_of(&events, ProbeKind::Getattr);
    assert_eq!(getattr_samples.len(), 10);
    for (index, sample) in getattr_samples.iter().enumerate() {
        assert_eq!(sample.scheduled_at, interval / 2 + interval * index as u32);
        assert!(latency_of(sample) < LATENCY_MARGIN);
    }
    assert_eq!(samples_of(&events, ProbeKind::Null).len(), 10);

    let calls = server.take_received_calls();
    let null_calls = nfs_calls(&calls, NFS_PROCEDURE_NULL);
    let getattr_calls = nfs_calls(&calls, NFS_PROCEDURE_GETATTR);
    assert_eq!(null_calls.len(), 10);
    assert_eq!(getattr_calls.len(), 10);
    for (index, call) in getattr_calls.iter().enumerate() {
        // A call cannot arrive before it is sent, so this bound is exact: no
        // GETATTR leaves before the middle of its interval.
        let due = start + interval / 2 + interval * index as u32;
        assert!(
            call.received_at >= due,
            "GETATTR {index} was sent before its time"
        );
        let lateness = call.received_at - due;
        assert!(
            lateness < LATENESS_MARGIN,
            "GETATTR {index} was {lateness:?} late"
        );
        // GETATTR states who is asking. NULL does not.
        assert_eq!(call.credential_flavor, AUTH_FLAVOR_SYS);
        assert_eq!(call.identity, Some(TEST_IDENTITY));
        assert_eq!(call.connection_index, null_calls[0].connection_index);
    }
    for call in &null_calls {
        assert_eq!(call.credential_flavor, AUTH_FLAVOR_NONE);
        assert_eq!(call.connection_index, null_calls[0].connection_index);
    }
}

#[test]
fn a_failed_getattr_is_an_error_reply_and_has_no_latency() {
    const NFS3ERR_STALE: u32 = 70;
    let server = FakeNfsServer::start(Behavior {
        getattr_failure: Some(NFS3ERR_STALE),
        ..Behavior::default()
    });
    let mount_port = MountPort::Fixed(server.address().port());
    let events = run_prober(ProberSettings {
        export: Some(export_settings(mount_port)),
        ..settings(server.address())
    });

    let getattr_samples = samples_of(&events, ProbeKind::Getattr);
    assert_eq!(getattr_samples.len(), 5);
    for sample in &getattr_samples {
        assert_eq!(sample.outcome, ProbeOutcome::ErrorReply);
    }
    // The server is up and its RPC layer answers, so NULL is not affected.
    assert!(samples_of(&events, ProbeKind::Null).iter().all(is_answered));
    assert_eq!(link_states_of(&events), [LinkState::Up]);
    let explained = events.iter().any(|event| match event {
        Event::Note { text, .. } => text.contains("NFS3ERR_STALE"),
        _ => false,
    });
    assert!(explained, "the user is told why GETATTR fails");
}

#[test]
fn a_closed_connection_loses_its_probes_and_is_reopened() {
    // The server hangs up after every fifth call. The prober must report the
    // probes it could not send as lost, reconnect, and carry on.
    let server = FakeNfsServer::start(Behavior {
        close_after_calls: Some(5),
        ..Behavior::default()
    });
    let events = run_prober(ProberSettings {
        interval: Duration::from_millis(20),
        count: Some(60),
        ..settings(server.address())
    });
    let samples = samples_of(&events, ProbeKind::Null);

    assert_eq!(samples.len(), 60, "every scheduled probe must be reported");
    let first_lost = samples
        .iter()
        .position(|sample| sample.outcome == ProbeOutcome::Lost)
        .expect("probes scheduled while the connection was down are lost");
    assert!(
        first_lost >= 5,
        "the first five probes are answered before the server hangs up"
    );
    assert!(
        samples[first_lost..].iter().any(is_answered),
        "probes are answered again after the reconnect"
    );
    let lost_count = samples
        .iter()
        .filter(|sample| sample.outcome == ProbeOutcome::Lost)
        .count();
    // The first reconnect waits 250 ms, which is twelve probes at 20 ms.
    assert!(lost_count >= 10, "only {lost_count} probes were lost");

    let link_states = link_states_of(&events);
    assert_eq!(
        link_states[..3],
        [LinkState::Up, LinkState::Down, LinkState::Up]
    );
    assert!(server.take_accepted_connection_count() >= 2);
    let notes: Vec<&Event> = events
        .iter()
        .filter(|event| matches!(event, Event::Note { .. }))
        .collect();
    assert!(
        !notes.is_empty(),
        "the user is told why the connection was lost"
    );
}

#[test]
fn an_unreachable_endpoint_loses_every_probe_and_still_finishes() {
    let closed_port = ClosedPort::reserve();
    let address = closed_port.address;
    let run_started = Instant::now();
    let receiver = start_prober_without_connection(ProberSettings {
        interval: Duration::from_millis(20),
        count: Some(10),
        ..settings(address)
    });
    let events = collect_events(&receiver, 1);
    let samples = samples_of(&events, ProbeKind::Null);

    assert_eq!(samples.len(), 10);
    for sample in &samples {
        assert_eq!(sample.outcome, ProbeOutcome::Lost);
        assert!(
            !sample.sent_late,
            "a probe that was never sent was not sent late"
        );
    }
    assert_eq!(link_states_of(&events)[0], LinkState::Down);
    assert!(!link_states_of(&events).contains(&LinkState::Up));
    // Ten probes at 20 ms take 200 ms. The run must end on its timetable,
    // and not wait for the endpoint to come back.
    assert!(run_started.elapsed() < Duration::from_secs(5));
}

#[test]
fn an_endpoint_that_comes_up_later_is_asked_for_its_root_handle_then() {
    // Nothing listens when the prober starts, so it has neither a connection
    // nor a file handle. The server appears 400 ms later.
    let closed_port = ClosedPort::reserve();
    let address = closed_port.address;
    let receiver = start_prober_without_connection(ProberSettings {
        interval: Duration::from_millis(20),
        count: Some(100),
        export: Some(export_settings(MountPort::Fixed(address.port()))),
        ..settings(address)
    });
    thread::sleep(Duration::from_millis(400));
    let server = closed_port.open(Behavior::default());
    let events = collect_events(&receiver, 1);

    for kind in [ProbeKind::Null, ProbeKind::Getattr] {
        let samples = samples_of(&events, kind);
        assert_eq!(samples.len(), 100, "every {kind:?} probe is reported");
        assert_eq!(samples[0].outcome, ProbeOutcome::Lost);
        assert!(
            is_answered(&samples[99]),
            "{kind:?} probes are answered once the server is up"
        );
    }
    assert_eq!(link_states_of(&events), [LinkState::Down, LinkState::Up]);
    // The prober mounted the export once, and cleaned up after itself.
    let calls = server.take_received_calls();
    let mount_calls: Vec<ReceivedCall> = calls
        .iter()
        .copied()
        .filter(|call| call.program == MOUNT_PROGRAM)
        .collect();
    assert_eq!(
        procedures_of(&mount_calls),
        [
            (MOUNT_PROGRAM, MOUNT_PROCEDURE_MNT),
            (MOUNT_PROGRAM, MOUNT_PROCEDURE_UMNT),
        ]
    );
}

#[test]
fn a_run_ends_when_the_connection_comes_up_after_its_last_probe_was_due() {
    // The prober starts without a connection. Connecting includes fetching
    // the root handle, and the server holds every reply back until all four
    // probes of the run have come due. The probes are lost, the connection
    // then comes up with nothing left to send, and the run must still end.
    let last_probe_due = START_DELAY + Duration::from_millis(15);
    let server = FakeNfsServer::start(Behavior {
        stall: Some(Stall {
            begins: Instant::now(),
            ends: Instant::now() + last_probe_due + Duration::from_millis(200),
        }),
        ..Behavior::default()
    });
    let receiver = start_prober_without_connection(ProberSettings {
        count: Some(2),
        export: Some(export_settings(MountPort::Fixed(server.address().port()))),
        ..settings(server.address())
    });
    let events = collect_events(&receiver, 1);

    for kind in [ProbeKind::Null, ProbeKind::Getattr] {
        let samples = samples_of(&events, kind);
        assert_eq!(samples.len(), 2, "every {kind:?} probe is reported");
        for sample in &samples {
            assert_eq!(sample.outcome, ProbeOutcome::Lost);
        }
    }
    assert_eq!(link_states_of(&events), [LinkState::Down, LinkState::Up]);
    assert!(matches!(events.last(), Some(Event::Finished { .. })));
}

// Section 2: the handshake probe.
//
// `handshake::run` probes the fake server from a thread of its own.

#[test]
fn the_handshake_probe_connects_once_a_second() {
    let server = FakeNfsServer::start(Behavior::default());
    let first_offset = Duration::from_millis(20);
    let handshake_settings = HandshakeSettings {
        endpoint: EndpointId(0),
        address: server.address(),
        start: Instant::now() + START_DELAY,
        first_offset,
        timeout: LONG_TIMEOUT,
        count: Some(2),
    };
    let (sender, receiver) = mpsc::channel();
    thread::spawn(move || handshake::run(&handshake_settings, &sender));
    let events = collect_events(&receiver, 1);
    let samples = samples_of(&events, ProbeKind::Handshake);

    assert_eq!(samples.len(), 2);
    assert_eq!(samples[0].scheduled_at, first_offset);
    assert_eq!(
        samples[1].scheduled_at,
        first_offset + Duration::from_secs(1)
    );
    for sample in &samples {
        assert!(latency_of(sample) < LATENCY_MARGIN);
    }
    // Each handshake is a connection of its own, and none of them sends a
    // request.
    assert_eq!(server.wait_for_accepted_connections(2, EVENT_WAIT_LIMIT), 2);
    assert_eq!(server.take_accepted_connection_count(), 0);
    assert!(server.take_received_calls().is_empty());
}

#[test]
fn handshakes_further_behind_than_the_timeout_are_not_made() {
    // The run "started" 2,500 ms ago. With a timeout of a second, the
    // handshakes of the first two seconds are behind by more than that: by
    // 2,500 and 1,500 ms. The third is behind by 500 ms, and the fourth is
    // due in 500 ms.
    let server = FakeNfsServer::start(Behavior::default());
    let handshake_settings = HandshakeSettings {
        endpoint: EndpointId(0),
        address: server.address(),
        start: Instant::now() - Duration::from_millis(2_500),
        first_offset: Duration::ZERO,
        timeout: Duration::from_secs(1),
        count: Some(4),
    };
    let (sender, receiver) = mpsc::channel();
    thread::spawn(move || handshake::run(&handshake_settings, &sender));
    let events = collect_events(&receiver, 1);
    let samples = samples_of(&events, ProbeKind::Handshake);

    assert_eq!(samples.len(), 4);
    for sample in &samples[..2] {
        assert_eq!(sample.outcome, ProbeOutcome::Lost);
        assert!(sample.sent_late);
    }
    assert!(is_answered(&samples[2]));
    assert!(samples[2].sent_late);
    assert!(is_answered(&samples[3]));

    // Only the two handshakes that were made reached the server.
    assert_eq!(server.wait_for_accepted_connections(2, EVENT_WAIT_LIMIT), 2);
    assert_eq!(server.take_accepted_connection_count(), 0);
}

// Section 3: a prober and a handshake probe side by side.
//
// Every endpoint of a real run has both. Only together do they show in which
// layer a delay lies.

/// Runs a prober and the handshake probe side by side, as a real run with
/// one endpoint does, until both are finished.
fn run_all_probes(prober_settings: ProberSettings, handshake_count: u64) -> Vec<Event> {
    let offsets = schedule::stagger(0, 1, prober_settings.interval);
    let handshake_settings = HandshakeSettings {
        endpoint: prober_settings.endpoint,
        address: prober_settings.address,
        start: prober_settings.start,
        first_offset: offsets.handshake,
        timeout: LONG_TIMEOUT,
        count: Some(handshake_count),
    };
    let stream = connect(prober_settings.address);
    let root_handle = if prober_settings.export.is_some() {
        Some(root_handle_of_the_export())
    } else {
        None
    };
    let (sender, receiver) = mpsc::channel();
    let prober_events = sender.clone();
    thread::spawn(move || prober::run(prober_settings, Some(stream), root_handle, prober_events));
    thread::spawn(move || handshake::run(&handshake_settings, &sender));
    collect_events(&receiver, 2)
}

/// A run of 40 NULL probes, 50 ms apart, and two handshakes against a
/// server that stops answering for one second in the middle of it.
struct StalledRun {
    /// The start of the run.
    start: Instant,
    /// The time between two NULL probes.
    interval: Duration,
    /// When the server sent nothing.
    stall: Stall,
    /// Everything the prober and the handshake probe reported.
    events: Vec<Event>,
    /// The calls that reached the server, in the order they arrived.
    calls: Vec<ReceivedCall>,
}

fn run_through_a_stall() -> StalledRun {
    let interval = Duration::from_millis(50);
    let start = Instant::now() + START_DELAY;
    let stall = Stall {
        begins: start + Duration::from_millis(300),
        ends: start + Duration::from_millis(1300),
    };
    let server = FakeNfsServer::start(Behavior {
        stall: Some(stall),
        ..Behavior::default()
    });

    let prober_settings = ProberSettings {
        start,
        interval,
        count: Some(40),
        ..settings(server.address())
    };
    let events = run_all_probes(prober_settings, 2);
    StalledRun {
        start,
        interval,
        stall,
        events,
        calls: server.take_received_calls(),
    }
}

/// How far a layer may lie from the delay that the server was told to add,
/// and how thick a layer without any added delay may be. On an idle machine
/// such a layer is a fraction of a millisecond.
const LAYER_MARGIN: Duration = Duration::from_millis(50);

/// Probes the fake server with all three kinds of probe for a little over
/// two seconds, and returns the layers that the summary would print.
fn measure_layers(behavior: Behavior) -> Layers {
    let server = FakeNfsServer::start(behavior);
    let mount_port = MountPort::Fixed(server.address().port());
    // 70 probes of each type at 30 ms take 2.1 s, which leaves room for
    // three handshakes, one a second.
    let prober_settings = ProberSettings {
        interval: Duration::from_millis(30),
        count: Some(70),
        export: Some(export_settings(mount_port)),
        ..settings(server.address())
    };
    let events = run_all_probes(prober_settings, 3);

    let mut statistics = RunStatistics::new(1, LONG_TIMEOUT);
    for event in &events {
        if let Event::Sample(sample) = event {
            statistics.record(sample);
        }
    }
    let endpoint = statistics.endpoint(EndpointId(0));
    assert_eq!(endpoint.probe(ProbeKind::Handshake).answered(), 3);
    assert_eq!(endpoint.probe(ProbeKind::Null).answered(), 70);
    assert_eq!(endpoint.probe(ProbeKind::Getattr).answered(), 70);
    endpoint.layers()
}

/// Returns the three layers as plain durations.
fn sizes_of(layers: Layers) -> (Duration, Duration, Duration) {
    let network = layers.network.expect("handshakes were answered");
    let rpc = layers.rpc.expect("NULL probes were answered");
    let metadata = layers.metadata.expect("GETATTR probes were answered");
    (network, rpc, metadata)
}

#[test]
fn a_stalled_server_delays_many_probes_and_each_is_sent_on_schedule() {
    // A prober that waited for each reply would send one probe into the
    // stall and see one slow sample. This one must keep to its timetable, so
    // that every probe due during the stall is caught by it.
    let run = run_through_a_stall();
    let samples = samples_of(&run.events, ProbeKind::Null);
    assert_eq!(samples.len(), 40);

    // Every probe was sent on schedule: each call reached the server close to
    // its scheduled time, including those scheduled during the stall.
    assert_eq!(run.calls.len(), 40);
    for (index, call) in run.calls.iter().enumerate() {
        let due = run.start + run.interval * index as u32;
        let lateness = call.received_at.saturating_duration_since(due);
        assert!(
            lateness < LATENESS_MARGIN,
            "probe {index} reached the server {lateness:?} late"
        );
    }

    // Every probe scheduled during the stall was answered when it ended, so
    // its latency is the time from its send to the end of the stall.
    let mut probes_caught_by_the_stall = 0;
    for sample in &samples {
        let due = run.start + sample.scheduled_at;
        let latency = latency_of(sample);
        if due >= run.stall.begins && due < run.stall.ends {
            probes_caught_by_the_stall += 1;
            let expected = run.stall.ends - due;
            assert!(
                latency + LATENESS_MARGIN >= expected && latency < expected + LATENCY_MARGIN,
                "the probe at {:?} took {latency:?}, expected about {expected:?}",
                sample.scheduled_at
            );
        } else {
            assert!(
                latency < LATENCY_MARGIN,
                "the probe at {:?} was slow",
                sample.scheduled_at
            );
        }
    }
    // The stall lasts one second, which is 20 probes at 50 ms.
    assert_eq!(probes_caught_by_the_stall, 20);

    // The stall shows in many samples and not in one. The 20 probes sent
    // into it wait from 1000 ms down to 50 ms, in steps of 50 ms. A probe
    // may be sent up to `LATENESS_MARGIN`, 250 ms, behind its time, and then
    // it waits that much less. So only the 12 probes that are due 450 ms or
    // more before the stall ends are sure to wait for 200 ms.
    let clearly_stalled = Duration::from_millis(200);
    let slow_samples = samples
        .iter()
        .filter(|sample| latency_of(sample) >= clearly_stalled)
        .count();
    assert!(
        slow_samples >= 12,
        "only {slow_samples} samples show the one-second stall"
    );
}

#[test]
fn handshakes_stay_fast_while_the_rpc_layer_is_stalled() {
    // The stall is in the server's RPC layer. Its kernel still completes
    // handshakes, so the network probe stays fast right through the stall.
    let run = run_through_a_stall();
    let handshakes = samples_of(&run.events, ProbeKind::Handshake);
    assert_eq!(handshakes.len(), 2);

    // The second handshake is due in the middle of the stall.
    let second_handshake_due = run.start + handshakes[1].scheduled_at;
    assert!(second_handshake_due >= run.stall.begins && second_handshake_due < run.stall.ends);
    for handshake in &handshakes {
        assert!(latency_of(handshake) < LATENCY_MARGIN);
    }
}

#[test]
fn a_delay_in_null_and_getattr_appears_in_the_rpc_layer() {
    // A server whose RPC layer is slow is slow for every call, so both NULL
    // and GETATTR take longer. Its kernel still answers handshakes at once.
    let delay = Duration::from_millis(100);
    let layers = measure_layers(Behavior {
        null_delay: delay,
        getattr_delay: delay,
        ..Behavior::default()
    });
    let (network, rpc, metadata) = sizes_of(layers);

    assert!(
        network < LAYER_MARGIN,
        "the delay leaked into the network layer: {layers:?}"
    );
    assert!(
        rpc > delay - LAYER_MARGIN && rpc < delay + LAYER_MARGIN,
        "the RPC layer does not show the delay: {layers:?}"
    );
    assert!(
        metadata < LAYER_MARGIN,
        "the delay leaked into the metadata layer: {layers:?}"
    );
}

#[test]
fn a_delay_only_in_getattr_appears_in_the_metadata_layer() {
    let delay = Duration::from_millis(100);
    let layers = measure_layers(Behavior {
        getattr_delay: delay,
        ..Behavior::default()
    });
    let (network, rpc, metadata) = sizes_of(layers);

    assert!(
        network < LAYER_MARGIN,
        "the delay leaked into the network layer: {layers:?}"
    );
    assert!(
        rpc < LAYER_MARGIN,
        "the delay leaked into the RPC layer: {layers:?}"
    );
    assert!(
        metadata > delay - LAYER_MARGIN && metadata < delay + LAYER_MARGIN,
        "the metadata layer does not show the delay: {layers:?}"
    );
}

// Section 4: fetching the root handle.
//
// `root_handle::fetch` asks the fake server for the file handle that the
// GETATTR probes need.

#[test]
fn the_root_handle_is_fetched_through_the_port_mapper_and_the_mount_is_undone() {
    let server = FakeNfsServer::start(Behavior::default());
    let export = export_settings(MountPort::AskPortMapper {
        port: server.address().port(),
    });
    let fetched = root_handle::fetch(server.address(), &export, LONG_TIMEOUT)
        .expect("the fake server hands out its export");

    assert_eq!(fetched.handle.as_bytes(), ROOT_HANDLE);
    assert_eq!(fetched.unmount_failure, None);

    let calls = server.take_received_calls();
    assert_eq!(
        procedures_of(&calls),
        [
            (PORTMAP_PROGRAM, PORTMAP_PROCEDURE_GETPORT),
            (MOUNT_PROGRAM, MOUNT_PROCEDURE_MNT),
            (MOUNT_PROGRAM, MOUNT_PROCEDURE_UMNT),
        ]
    );
    assert_eq!(calls[0].credential_flavor, AUTH_FLAVOR_NONE);
    assert_eq!(calls[1].identity, Some(TEST_IDENTITY));
    assert_eq!(calls[2].identity, Some(TEST_IDENTITY));
}

#[test]
fn a_refused_mount_suggests_a_reserved_port_and_is_not_followed_by_umnt() {
    const MNT3ERR_ACCES: u32 = 13;
    let server = FakeNfsServer::start(Behavior {
        mount_refusal: Some(MNT3ERR_ACCES),
        ..Behavior::default()
    });
    let export = export_settings(MountPort::Fixed(server.address().port()));
    let error = root_handle::fetch(server.address(), &export, LONG_TIMEOUT)
        .expect_err("the server refuses the mount");

    assert!(matches!(error, FetchError::Refused { .. }), "{error:?}");
    let message = error.to_string();
    assert!(message.contains("MNT3ERR_ACCES"), "{message}");
    assert!(message.contains("--reserved-port"), "{message}");
    // Nothing was mounted, so there is nothing to undo.
    let calls = server.take_received_calls();
    assert_eq!(
        procedures_of(&calls),
        [(MOUNT_PROGRAM, MOUNT_PROCEDURE_MNT)]
    );
}

#[test]
fn an_export_the_server_does_not_have_is_reported_by_name() {
    let server = FakeNfsServer::start(Behavior::default());
    let export = ExportSettings {
        path: ExportPath::try_new("/no/such/export").expect("the export path is valid"),
        ..export_settings(MountPort::Fixed(server.address().port()))
    };
    let error = root_handle::fetch(server.address(), &export, LONG_TIMEOUT)
        .expect_err("the server has no such export");

    let message = error.to_string();
    assert!(message.contains("'/no/such/export'"), "{message}");
    assert!(message.contains("MNT3ERR_NOENT"), "{message}");
    assert!(message.contains("showmount -e"), "{message}");
}

#[test]
fn a_port_mapper_without_a_mount_service_is_reported() {
    let server = FakeNfsServer::start(Behavior {
        mount_service_unregistered: true,
        ..Behavior::default()
    });
    let export = export_settings(MountPort::AskPortMapper {
        port: server.address().port(),
    });
    let error = root_handle::fetch(server.address(), &export, LONG_TIMEOUT)
        .expect_err("the port mapper knows no MOUNT service");

    assert!(
        matches!(error, FetchError::MountNotRegistered { .. }),
        "{error:?}"
    );
    assert!(error.to_string().contains("--mount-port"));
}

// Section 5: starting a run.
//
// `probing::start` prepares several endpoints and starts both probes of each.

#[test]
fn the_endpoints_of_a_run_are_probed_at_staggered_times() {
    let first_server = FakeNfsServer::start(Behavior::default());
    let port = first_server.address().port();
    // The run uses one port for every endpoint, so the other two servers
    // listen on the same port at other loopback addresses.
    let _second_server = FakeNfsServer::start_at(
        SocketAddr::from(([127, 0, 0, 2], port)),
        Behavior::default(),
    );
    let _third_server = FakeNfsServer::start_at(
        SocketAddr::from(([127, 0, 0, 3], port)),
        Behavior::default(),
    );
    let targets = ["127.0.0.1", "127.0.0.2", "127.0.0.3"].map(str::to_string);
    let endpoints =
        endpoint::resolve_targets(&targets).expect("address literals need no name server");

    let interval = Duration::from_millis(60);
    let plan = ProbePlan {
        port,
        interval,
        timeout: LONG_TIMEOUT,
        count: Some(3),
        source_port: SourcePort::Ephemeral,
        export: Some(export_settings(MountPort::Fixed(port))),
    };
    let (sender, receiver) = mpsc::channel();
    let started =
        probing::start(&endpoints, &plan, &sender).expect("every fake server is in reach");
    let events = collect_events(&receiver, started.thread_count);

    // Half the interval, 30 ms, is shared by three endpoints, so each has a
    // part of 10 ms: it sends NULL at the start of its part, GETATTR half an
    // interval later, and its handshake in the middle of the part.
    let part = Duration::from_millis(10);
    for (position, endpoint) in endpoints.iter().enumerate() {
        let scheduled_times = |kind: ProbeKind| -> Vec<Duration> {
            samples_of(&events, kind)
                .iter()
                .filter(|sample| sample.endpoint == endpoint.id)
                .map(|sample| sample.scheduled_at)
                .collect()
        };
        let first_null = part * position as u32;
        assert_eq!(
            scheduled_times(ProbeKind::Null),
            [first_null, first_null + interval, first_null + interval * 2]
        );
        let first_getattr = first_null + interval / 2;
        assert_eq!(
            scheduled_times(ProbeKind::Getattr),
            [
                first_getattr,
                first_getattr + interval,
                first_getattr + interval * 2
            ]
        );
        // Three probes at 60 ms are over long before a second handshake
        // would be due.
        assert_eq!(
            scheduled_times(ProbeKind::Handshake),
            [first_null + part / 2]
        );
    }
}

#[test]
fn an_endpoint_whose_mount_service_is_out_of_reach_starts_as_down() {
    let healthy_server = FakeNfsServer::start(Behavior::default());
    let port = healthy_server.address().port();
    // The NFS port of the second endpoint answers as well, so a connection
    // to it says nothing of what is wrong.
    let _server_without_mount_service = FakeNfsServer::start_at(
        SocketAddr::from(([127, 0, 0, 2], port)),
        Behavior::default(),
    );
    // The MOUNT service has a port of its own in this run, and only the
    // first address has one listening there.
    let mount_service = FakeNfsServer::start(Behavior::default());
    let mount_port = mount_service.address().port();
    let targets = ["127.0.0.1", "127.0.0.2"].map(str::to_string);
    let endpoints =
        endpoint::resolve_targets(&targets).expect("address literals need no name server");
    let healthy = endpoints[0].id;
    let without_mount_service = endpoints[1].id;

    let plan = ProbePlan {
        port,
        interval: Duration::from_millis(20),
        timeout: LONG_TIMEOUT,
        count: Some(3),
        source_port: SourcePort::Ephemeral,
        export: Some(export_settings(MountPort::Fixed(mount_port))),
    };
    let (sender, receiver) = mpsc::channel();
    let started = probing::start(&endpoints, &plan, &sender)
        .expect("one endpoint without a MOUNT service does not stop the run");
    let events = collect_events(&receiver, started.thread_count);

    let getattr_samples = samples_of(&events, ProbeKind::Getattr);
    let getattr_samples_of = |endpoint: EndpointId| -> Vec<&Sample> {
        getattr_samples
            .iter()
            .filter(|sample| sample.endpoint == endpoint)
            .collect()
    };
    let of_the_healthy_endpoint = getattr_samples_of(healthy);
    assert_eq!(of_the_healthy_endpoint.len(), 3);
    assert!(
        of_the_healthy_endpoint
            .iter()
            .all(|sample| is_answered(sample)),
        "{of_the_healthy_endpoint:?}"
    );
    // The probes of the other endpoint are counted as lost, and not left
    // out.
    let of_the_other_endpoint = getattr_samples_of(without_mount_service);
    assert_eq!(of_the_other_endpoint.len(), 3);
    assert!(
        of_the_other_endpoint
            .iter()
            .all(|sample| sample.outcome == ProbeOutcome::Lost),
        "{of_the_other_endpoint:?}"
    );

    let mut first_note = None;
    for event in &events {
        if let Event::Note { endpoint, text } = event
            && *endpoint == without_mount_service
        {
            first_note = Some(text.clone());
            break;
        }
    }
    let first_note = first_note.expect("a note says why the endpoint is down");
    assert!(first_note.contains("MOUNT service"), "{first_note}");
    assert!(first_note.contains("starts as down"), "{first_note}");
}

#[test]
fn a_mount_port_that_no_endpoint_answers_on_stops_the_run_at_its_start() {
    // Both endpoints answer on their NFS port, and neither has anything
    // listening on the port that stands for a mistyped --mount-port.
    let first_server = FakeNfsServer::start(Behavior::default());
    let port = first_server.address().port();
    let second_server = FakeNfsServer::start_at(
        SocketAddr::from(([127, 0, 0, 2], port)),
        Behavior::default(),
    );
    let wrong_port = ClosedPort::reserve();
    let mount_port = wrong_port.address.port();
    let targets = ["127.0.0.1", "127.0.0.2"].map(str::to_string);
    let endpoints =
        endpoint::resolve_targets(&targets).expect("address literals need no name server");

    let plan = ProbePlan {
        port,
        interval: Duration::from_millis(20),
        timeout: LONG_TIMEOUT,
        count: Some(3),
        source_port: SourcePort::Ephemeral,
        export: Some(export_settings(MountPort::Fixed(mount_port))),
    };
    let (sender, receiver) = mpsc::channel();
    let error = probing::start(&endpoints, &plan, &sender)
        .expect_err("a MOUNT port that no endpoint answers on is an error");

    let message = error.to_string();
    assert!(matches!(error, StartError::MountPort { .. }), "{message}");
    // The message names the first endpoint that showed the mistake, the
    // option at fault, and a way to find the right port.
    assert!(message.starts_with("127.0.0.1: "), "{message}");
    assert!(
        message.contains(&format!("--mount-port {mount_port} looks wrong")),
        "{message}"
    );
    assert!(message.contains("rpcinfo -p"), "{message}");

    // Nothing was probed. No thread was started, so the channel closes with
    // the test's own sender, and it holds no sample.
    drop(sender);
    let events: Vec<Event> = receiver.iter().collect();
    for kind in ProbeKind::ALL {
        assert!(samples_of(&events, kind).is_empty(), "{kind:?}");
    }
    for server in [&first_server, &second_server] {
        assert!(nfs_calls(&server.take_received_calls(), NFS_PROCEDURE_NULL).is_empty());
    }
}

#[test]
fn endpoints_that_are_all_out_of_reach_say_nothing_about_the_mount_port() {
    // Nothing answers on the NFS port. That nothing answers on the MOUNT
    // port either is then no sign of a mistyped --mount-port: the endpoint
    // is down altogether, and the run waits for it like for any other.
    let closed_nfs_port = ClosedPort::reserve();
    let closed_mount_port = ClosedPort::reserve();
    let targets = ["127.0.0.1"].map(str::to_string);
    let endpoints =
        endpoint::resolve_targets(&targets).expect("address literals need no name server");

    let plan = ProbePlan {
        port: closed_nfs_port.address.port(),
        interval: Duration::from_millis(20),
        timeout: LONG_TIMEOUT,
        count: Some(3),
        source_port: SourcePort::Ephemeral,
        export: Some(export_settings(MountPort::Fixed(
            closed_mount_port.address.port(),
        ))),
    };
    let (sender, receiver) = mpsc::channel();
    let started = probing::start(&endpoints, &plan, &sender)
        .expect("an endpoint that is down altogether does not stop the run");
    let events = collect_events(&receiver, started.thread_count);

    let null_samples = samples_of(&events, ProbeKind::Null);
    assert_eq!(null_samples.len(), 3);
    assert!(
        null_samples
            .iter()
            .all(|sample| sample.outcome == ProbeOutcome::Lost),
        "{null_samples:?}"
    );
}

// Section 6: the command.
//
// The `nfspulse` binary runs against the fake server, and the tests read what
// it prints.

/// Runs the nfspulse binary with `arguments` and waits for it to end.
fn nfspulse(arguments: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_nfspulse"))
        .args(arguments)
        .output()
        .expect("the nfspulse binary runs")
}

/// Runs nfspulse against the fake server's export with 20 probes of each
/// type, 10 ms apart.
fn run_command_with_export(server: &FakeNfsServer) -> Output {
    let port = server.address().port().to_string();
    nfspulse(&[
        "--export",
        EXPORT_PATH,
        "--mount-port",
        &port,
        "--port",
        &port,
        "--count",
        "20",
        "--interval",
        "10",
        "127.0.0.1",
    ])
}

/// Returns the effective user or group of this process, as `id -u` or
/// `id -g` prints it.
fn current_id(flag: &str) -> u32 {
    let output = Command::new("id")
        .arg(flag)
        .output()
        .expect("the id command runs");
    let text = String::from_utf8_lossy(&output.stdout);
    text.trim().parse().expect("id prints a number")
}

/// Where the median stands in a probe's row of the summary. The columns are
/// the name of the probe, then probes, lost, errors, late, min, and p50,
/// which is the median.
const MEDIAN_COLUMN: usize = 6;

/// Returns the columns of every row of the summary that begins with `name`.
/// A probe's row begins with the name of the probe, and the row of the
/// layers with `layers`. The summary has one such row for each endpoint.
fn summary_rows<'text>(stdout: &'text str, name: &str) -> Vec<Vec<&'text str>> {
    let mut rows = Vec::new();
    for line in stdout.lines() {
        if line.trim_start().starts_with(name) {
            rows.push(line.split_whitespace().collect());
        }
    }
    rows
}

/// Returns the columns of the one row that begins with `name` in the
/// summary of a run with a single endpoint.
fn summary_row<'text>(stdout: &'text str, name: &str) -> Vec<&'text str> {
    let mut rows = summary_rows(stdout, name);
    assert_eq!(rows.len(), 1, "expected one {name} row in:\n{stdout}");
    rows.remove(0)
}

/// Returns the three counts in a probe's row of the summary: probes, lost
/// and errors. They are the columns after the name of the probe.
fn counts_of<'text>(probe_row: &[&'text str]) -> [&'text str; 3] {
    [probe_row[1], probe_row[2], probe_row[3]]
}

/// Returns the names of the layers in the layers row of the summary. After
/// its label, the row holds a name and a figure for each layer.
fn layer_names_of<'text>(layers_row: &[&'text str]) -> Vec<&'text str> {
    let mut names = Vec::new();
    for name_and_figure in layers_row[1..].chunks(2) {
        assert_eq!(
            name_and_figure.len(),
            2,
            "a layer without a figure in: {layers_row:?}"
        );
        names.push(name_and_figure[0]);
    }
    names
}

/// Parses the lines that `--json` wrote, one JSON object each.
fn json_lines(output: &Output) -> Vec<serde_json::Value> {
    let stdout = String::from_utf8_lossy(&output.stdout);
    let mut objects = Vec::new();
    for line in stdout.lines() {
        objects.push(serde_json::from_str(line).expect("every line is one JSON object"));
    }
    objects
}

/// Reads a whole number from a JSON value that must hold one.
fn number(value: &serde_json::Value) -> u64 {
    value
        .as_u64()
        .unwrap_or_else(|| panic!("expected a whole number, found {value}"))
}

/// Reads a latency from a JSON value that must hold a whole number of
/// nanoseconds.
fn nanoseconds(value: &serde_json::Value) -> Duration {
    Duration::from_nanos(number(value))
}

#[test]
fn the_command_prints_a_summary_of_both_probes() {
    let server = FakeNfsServer::start(Behavior::default());
    let port = server.address().port().to_string();
    let output = nfspulse(&[
        "--count",
        "5",
        "--interval",
        "10",
        "--port",
        &port,
        "127.0.0.1",
    ]);

    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "nfspulse failed: {stderr}");

    let null_row = summary_row(&stdout, "null");
    assert_eq!(
        counts_of(&null_row),
        ["5", "0", "0"],
        "probes, lost, errors in: {null_row:?}"
    );
    assert_ne!(
        null_row[MEDIAN_COLUMN], "n/a",
        "the median in: {null_row:?}"
    );
    // Five probes at 10 ms span 50 ms, which leaves room for one handshake.
    let handshake_row = summary_row(&stdout, "handshake");
    assert_eq!(
        counts_of(&handshake_row),
        ["1", "0", "0"],
        "probes, lost, errors in: {handshake_row:?}"
    );
    assert_ne!(
        handshake_row[MEDIAN_COLUMN], "n/a",
        "the median in: {handshake_row:?}"
    );

    // Without an export there is no GETATTR probe and no metadata layer.
    assert!(summary_rows(&stdout, "getattr").is_empty(), "{stdout}");
    let layers_row = summary_row(&stdout, "layers");
    assert_eq!(
        layer_names_of(&layers_row),
        ["network", "rpc"],
        "in: {layers_row:?}"
    );
    assert!(!layers_row.contains(&"n/a"), "in: {layers_row:?}");
}

#[test]
fn the_command_probes_an_export_and_prints_three_layers() {
    let server = FakeNfsServer::start(Behavior::default());
    let output = run_command_with_export(&server);

    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "nfspulse failed: {stderr}");

    for probe in ["null", "getattr"] {
        let row = summary_row(&stdout, probe);
        assert_eq!(
            counts_of(&row),
            ["20", "0", "0"],
            "probes, lost, errors in: {row:?}"
        );
        assert_ne!(row[MEDIAN_COLUMN], "n/a", "the median in: {row:?}");
    }
    let layers_row = summary_row(&stdout, "layers");
    assert_eq!(
        layer_names_of(&layers_row),
        ["network", "rpc", "metadata"],
        "in: {layers_row:?}"
    );
    assert!(!layers_row.contains(&"n/a"), "in: {layers_row:?}");
    assert!(stdout.contains("Layers are estimates"), "{stdout}");

    // The export is mounted and unmounted before the first probe, and the
    // probes that name a user name the one running the command.
    let calls = server.take_received_calls();
    assert_eq!(
        procedures_of(&calls[..2]),
        [
            (MOUNT_PROGRAM, MOUNT_PROCEDURE_MNT),
            (MOUNT_PROGRAM, MOUNT_PROCEDURE_UMNT),
        ]
    );
    let current_identity = Some(UnixIdentity {
        uid: current_id("-u"),
        gid: current_id("-g"),
    });
    assert_eq!(calls[0].identity, current_identity);
    let getattr_calls = nfs_calls(&calls, NFS_PROCEDURE_GETATTR);
    assert_eq!(getattr_calls.len(), 20);
    for call in &getattr_calls {
        assert_eq!(call.identity, current_identity);
    }
    assert_eq!(nfs_calls(&calls, NFS_PROCEDURE_NULL).len(), 20);
}

#[test]
fn the_command_fails_with_advice_when_the_export_is_refused() {
    const MNT3ERR_ACCES: u32 = 13;
    let server = FakeNfsServer::start(Behavior {
        mount_refusal: Some(MNT3ERR_ACCES),
        ..Behavior::default()
    });
    let output = run_command_with_export(&server);

    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success(), "a refused export is an error");
    assert!(stdout.is_empty(), "no summary without a run: {stdout}");
    assert!(stderr.contains("127.0.0.1"), "{stderr}");
    assert!(stderr.contains("'/export'"), "{stderr}");
    assert!(stderr.contains("--reserved-port"), "{stderr}");
    // The refusal came before any probe was sent.
    assert!(nfs_calls(&server.take_received_calls(), NFS_PROCEDURE_NULL).is_empty());
}

#[test]
fn the_command_fails_at_once_when_nothing_answers_on_the_mount_port() {
    let server = FakeNfsServer::start(Behavior::default());
    let port = server.address().port().to_string();
    let wrong_port = ClosedPort::reserve();
    let mount_port = wrong_port.address.port().to_string();
    let output = nfspulse(&[
        "--export",
        EXPORT_PATH,
        "--mount-port",
        &mount_port,
        "--port",
        &port,
        "--count",
        "20",
        "--interval",
        "10",
        "127.0.0.1",
    ]);

    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success(), "a wrong MOUNT port is an error");
    assert!(stdout.is_empty(), "no summary without a run: {stdout}");
    assert!(
        stderr.contains(&format!("--mount-port {mount_port} looks wrong")),
        "{stderr}"
    );
    // The error is all there is to read: no note says that the endpoint
    // starts as down, because it does not start.
    assert!(!stderr.contains("starts as down"), "{stderr}");
    assert_eq!(stderr.lines().count(), 1, "{stderr}");
    // The run ended before any probe was sent.
    assert!(nfs_calls(&server.take_received_calls(), NFS_PROCEDURE_NULL).is_empty());
}

#[test]
fn the_command_probes_several_endpoints_at_once() {
    // Every address in 127.0.0.0/8 is the loopback interface, so two fake
    // servers on the same port of two such addresses stand in for two
    // endpoints of one cluster.
    let first_server = FakeNfsServer::start(Behavior::default());
    let port = first_server.address().port();
    let second_address = SocketAddr::from(([127, 0, 0, 2], port));
    let second_server = FakeNfsServer::start_at(second_address, Behavior::default());

    let port = port.to_string();
    let output = nfspulse(&[
        "--count",
        "5",
        "--interval",
        "10",
        "--port",
        &port,
        "127.0.0.1",
        "127.0.0.2",
    ]);

    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(output.status.success());
    let lines: Vec<&str> = stdout.lines().collect();
    assert!(lines.contains(&"127.0.0.1"), "{stdout}");
    assert!(lines.contains(&"127.0.0.2"), "{stdout}");
    let null_rows = summary_rows(&stdout, "null");
    assert_eq!(
        null_rows.len(),
        2,
        "one row for each endpoint in:\n{stdout}"
    );
    for row in &null_rows {
        assert_eq!(
            counts_of(row),
            ["5", "0", "0"],
            "probes, lost, errors in: {row:?}"
        );
    }
    assert_eq!(first_server.take_received_calls().len(), 5);
    assert_eq!(second_server.take_received_calls().len(), 5);
}

#[test]
fn the_command_reports_a_dead_endpoint_as_lost_probes() {
    let closed_port = ClosedPort::reserve();
    let port = closed_port.address.port().to_string();
    let output = nfspulse(&[
        "--count",
        "3",
        "--interval",
        "10",
        "--port",
        &port,
        "127.0.0.1",
    ]);

    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        output.status.success(),
        "a dead endpoint is a result, not a failure: {stderr}"
    );
    assert!(stderr.contains("cannot connect to 127.0.0.1"), "{stderr}");

    let null_row = summary_row(&stdout, "null");
    assert_eq!(
        counts_of(&null_row),
        ["3", "3", "0"],
        "probes, lost, errors in: {null_row:?}"
    );
    assert_eq!(
        null_row[MEDIAN_COLUMN], "n/a",
        "a lost probe has no latency: {null_row:?}"
    );
    // The port answers the handshake with a reset, which is an error reply.
    let handshake_row = summary_row(&stdout, "handshake");
    assert_eq!(
        counts_of(&handshake_row),
        ["1", "0", "1"],
        "probes, lost, errors in: {handshake_row:?}"
    );
}

#[test]
fn the_command_writes_one_json_object_for_each_second() {
    let null_delay = Duration::from_millis(10);
    let getattr_delay = Duration::from_millis(30);
    let server = FakeNfsServer::start(Behavior {
        null_delay,
        getattr_delay,
        ..Behavior::default()
    });
    let port = server.address().port().to_string();
    // 25 probes of each type at 100 ms: ten in each of the first two
    // seconds and five in the third.
    let output = nfspulse(&[
        "--export",
        EXPORT_PATH,
        "--mount-port",
        &port,
        "--port",
        &port,
        "--json",
        "--count",
        "25",
        "--interval",
        "100",
        "127.0.0.1",
    ]);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "nfspulse failed: {stderr}");

    // Every second of the run has a line, in order, and no probe is
    // missing from them or counted twice. That holds only if the main
    // thread and the probing threads agree on the timetables.
    let lines = json_lines(&output);
    assert_eq!(lines.len(), 3, "{lines:?}");
    let mut answered_by_kind = [0, 0, 0];
    for (second, line) in lines.iter().enumerate() {
        assert_eq!(number(&line["second"]), second as u64);
        assert!(line["timestamp_ms"].is_u64(), "{line}");
        let endpoint = &line["endpoints"][0];
        assert_eq!(endpoint["target"], "127.0.0.1");
        assert_eq!(endpoint["address"], "127.0.0.1");
        for (position, kind) in ["handshake", "null", "getattr"].iter().enumerate() {
            answered_by_kind[position] += number(&endpoint[kind]["answered"]);
            assert_eq!(number(&endpoint[kind]["lost"]), 0, "{line}");
        }
    }
    assert_eq!(answered_by_kind, [3, 25, 25]);
    let first = &lines[0]["endpoints"][0];
    assert_eq!(number(&first["null"]["answered"]), 10);
    assert_eq!(number(&lines[2]["endpoints"][0]["getattr"]["answered"]), 5);

    // The latencies are whole nanoseconds. The fake server never answers
    // early, so the lowest of a second is no less than its delay.
    assert!(
        nanoseconds(&first["null"]["min_ns"]) >= null_delay,
        "{first}"
    );
    assert!(
        nanoseconds(&first["getattr"]["min_ns"]) >= getattr_delay,
        "{first}"
    );
    assert!(
        number(&first["null"]["min_ns"]) <= number(&first["null"]["median_ns"])
            && number(&first["null"]["median_ns"]) <= number(&first["null"]["max_ns"]),
        "{first}"
    );
    // The delay of NULL is in the RPC layer, and what GETATTR waits beyond
    // it is in the metadata layer. Each bound is half of the delay it is
    // about, which leaves the other half as the margin for a busy machine.
    let layers = &first["layers"];
    let metadata_delay = getattr_delay - null_delay;
    assert!(
        nanoseconds(&layers["network_ns"]) < null_delay / 2,
        "{layers}"
    );
    assert!(nanoseconds(&layers["rpc_ns"]) >= null_delay / 2, "{layers}");
    assert!(
        nanoseconds(&layers["metadata_ns"]) >= metadata_delay / 2,
        "{layers}"
    );
}

#[test]
fn the_json_of_a_dead_endpoint_counts_lost_probes_and_has_no_latency() {
    let closed_port = ClosedPort::reserve();
    let port = closed_port.address.port().to_string();
    let output = nfspulse(&[
        "--json",
        "--count",
        "3",
        "--interval",
        "10",
        "--port",
        &port,
        "127.0.0.1",
    ]);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        output.status.success(),
        "a dead endpoint is a result, not a failure: {stderr}"
    );
    // The note about the endpoint is on standard error, and standard output
    // holds nothing but the JSON.
    assert!(stderr.contains("cannot connect to 127.0.0.1"), "{stderr}");

    let lines = json_lines(&output);
    assert_eq!(lines.len(), 1, "{lines:?}");
    let endpoint = &lines[0]["endpoints"][0];
    assert_eq!(number(&endpoint["null"]["lost"]), 3);
    assert_eq!(number(&endpoint["null"]["answered"]), 0);
    // A lost probe has no latency, and a layer without a median is not
    // known. Neither is ever written as zero.
    assert!(endpoint["null"]["median_ns"].is_null(), "{endpoint}");
    assert!(endpoint["layers"]["network_ns"].is_null(), "{endpoint}");
    assert!(endpoint["layers"]["rpc_ns"].is_null(), "{endpoint}");
    // Without an export there is no GETATTR probe and no metadata layer.
    assert!(endpoint.get("getattr").is_none(), "{endpoint}");
    assert!(
        endpoint["layers"].get("metadata_ns").is_none(),
        "{endpoint}"
    );
}
