//! End-to-end tests: nfspulse against a fake NFS server on a loopback port.
//!
//! The time limits in these tests are generous on purpose. A lower bound on a
//! latency is exact, because the fake server never answers early. An upper
//! bound depends on how busy the machine is, so each one leaves a wide margin.

mod support;

use std::net::{SocketAddr, TcpListener, TcpStream};
use std::process::Command;
use std::sync::mpsc;
use std::sync::mpsc::Receiver;
use std::thread;
use std::time::{Duration, Instant};

use nfspulse::connection;
use nfspulse::endpoint::EndpointId;
use nfspulse::event::{Event, LinkState};
use nfspulse::handshake;
use nfspulse::handshake::HandshakeSettings;
use nfspulse::prober;
use nfspulse::prober::ProberSettings;
use nfspulse::sample::{ProbeKind, ProbeOutcome, Sample};
use support::fake_nfs_server::{
    AUTH_FLAVOR_NONE, Behavior, FakeNfsServer, NFS_PROCEDURE_NULL, NFS_PROGRAM, Stall,
};

/// The longest any single test waits for the next event before it gives up.
const EVENT_WAIT_LIMIT: Duration = Duration::from_secs(30);

/// How far above the server's own delay a latency may lie on a busy machine.
const LATENCY_MARGIN: Duration = Duration::from_millis(500);

/// How far behind its scheduled time a probe may be sent on a busy machine.
const LATENESS_MARGIN: Duration = Duration::from_millis(250);

/// A timeout that no probe of a healthy test reaches.
const LONG_TIMEOUT: Duration = Duration::from_secs(5);

/// Time between the moment a test fixes the start of its run and the first
/// probe, so that the probing threads are waiting when the first probe is due.
const START_DELAY: Duration = Duration::from_millis(100);

fn settings(address: SocketAddr) -> ProberSettings {
    ProberSettings {
        endpoint: EndpointId(0),
        address,
        start: Instant::now() + START_DELAY,
        interval: Duration::from_millis(10),
        timeout: LONG_TIMEOUT,
        count: Some(5),
    }
}

fn connect(address: SocketAddr) -> Option<TcpStream> {
    Some(connection::connect(address, LONG_TIMEOUT).expect("the fake server accepts connections"))
}

/// Starts a prober on a connection that is already open, as `monitor` does.
fn start_prober(settings: ProberSettings) -> Receiver<Event> {
    let connection = connect(settings.address);
    start_prober_with(settings, connection)
}

fn start_prober_with(settings: ProberSettings, connection: Option<TcpStream>) -> Receiver<Event> {
    let (sender, receiver) = mpsc::channel();
    thread::spawn(move || prober::run(settings, connection, sender));
    receiver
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

/// Returns the address of a loopback port on which nothing listens.
fn closed_port() -> SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0").expect("a loopback port is free");
    listener
        .local_addr()
        .expect("a bound socket has an address")
}

#[test]
fn null_probes_are_sent_with_auth_none_and_answered() {
    let server = FakeNfsServer::start(Behavior::default());
    let events = collect_events(&start_prober(settings(server.address())), 1);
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
    let events = collect_events(&start_prober(settings(server.address())), 1);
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
    let events = collect_events(&start_prober(settings(server.address())), 1);
    let samples = samples_of(&events, ProbeKind::Null);

    assert_eq!(samples.len(), 5);
    for sample in &samples {
        assert!(latency_of(sample) < LATENCY_MARGIN);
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
    let events = collect_events(
        &start_prober(ProberSettings {
            timeout: Duration::from_millis(50),
            count: Some(30),
            ..settings(server.address())
        }),
        1,
    );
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
fn a_stalled_server_delays_many_probes_and_none_is_sent_late() {
    // The server stops answering for one second in the middle of a run of 40
    // probes, 50 ms apart. A prober that waited for each reply would send
    // one probe into the stall and see one slow sample. This one must keep to
    // its timetable, so that about 20 probes are caught by the stall.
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

    // The handshake probe runs alongside, as it does in a real run.
    let (sender, receiver) = mpsc::channel();
    let prober_settings = ProberSettings {
        start,
        interval,
        count: Some(40),
        ..settings(server.address())
    };
    let handshake_settings = HandshakeSettings {
        endpoint: EndpointId(0),
        address: server.address(),
        start,
        timeout: LONG_TIMEOUT,
        count: Some(2),
    };
    let connection = connect(server.address());
    let prober_events = sender.clone();
    thread::spawn(move || prober::run(prober_settings, connection, prober_events));
    thread::spawn(move || handshake::run(&handshake_settings, &sender));
    let events = collect_events(&receiver, 2);

    let samples = samples_of(&events, ProbeKind::Null);
    assert_eq!(samples.len(), 40);

    // Every probe was sent on schedule: each call reached the server close to
    // its scheduled time, including those scheduled during the stall.
    let calls = server.take_received_calls();
    assert_eq!(calls.len(), 40);
    for (index, call) in calls.iter().enumerate() {
        let due = start + interval * index as u32;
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
        let due = start + sample.scheduled_at;
        let latency = latency_of(sample);
        if due >= stall.begins && due < stall.ends {
            probes_caught_by_the_stall += 1;
            let expected = stall.ends - due;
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
    assert_eq!(probes_caught_by_the_stall, 20);
    let slow_samples = samples
        .iter()
        .filter(|sample| latency_of(sample) >= Duration::from_millis(200))
        .count();
    assert!(
        slow_samples >= 12,
        "only {slow_samples} samples show the one-second stall"
    );

    // The stall is in the server's RPC layer. Its kernel still completes
    // handshakes, so the network probe stays fast right through the stall.
    let handshakes = samples_of(&events, ProbeKind::Handshake);
    assert_eq!(handshakes.len(), 2);
    assert_eq!(handshakes[1].scheduled_at, Duration::from_secs(1));
    for handshake in &handshakes {
        assert!(latency_of(handshake) < LATENCY_MARGIN);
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
    let events = collect_events(
        &start_prober(ProberSettings {
            interval: Duration::from_millis(20),
            count: Some(10),
            ..settings(server.address())
        }),
        1,
    );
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
fn a_closed_connection_loses_its_probes_and_is_reopened() {
    // The server hangs up after every fifth call. The prober must report the
    // probes it could not send as lost, reconnect, and carry on.
    let server = FakeNfsServer::start(Behavior {
        close_after_calls: Some(5),
        ..Behavior::default()
    });
    let events = collect_events(
        &start_prober(ProberSettings {
            interval: Duration::from_millis(20),
            count: Some(60),
            ..settings(server.address())
        }),
        1,
    );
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
    let address = closed_port();
    let run_started = Instant::now();
    let events = collect_events(
        &start_prober_with(
            ProberSettings {
                interval: Duration::from_millis(20),
                count: Some(10),
                ..settings(address)
            },
            None,
        ),
        1,
    );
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
fn probes_behind_schedule_are_sent_at_once_and_counted_as_late() {
    // The run "started" 100 ms ago, so the first five probes are overdue by
    // 100 to 20 ms the moment the prober begins. That is what a client short
    // of CPU looks like.
    let server = FakeNfsServer::start(Behavior::default());
    let events = collect_events(
        &start_prober(ProberSettings {
            start: Instant::now() - Duration::from_millis(100),
            interval: Duration::from_millis(20),
            count: Some(10),
            ..settings(server.address())
        }),
        1,
    );
    let samples = samples_of(&events, ProbeKind::Null);

    assert_eq!(samples.len(), 10);
    assert!(samples.iter().all(is_answered));
    for sample in &samples[..4] {
        assert!(
            sample.sent_late,
            "the probe at {:?} was overdue",
            sample.scheduled_at
        );
    }
}

#[test]
fn the_handshake_probe_connects_once_a_second() {
    let server = FakeNfsServer::start(Behavior::default());
    let handshake_settings = HandshakeSettings {
        endpoint: EndpointId(0),
        address: server.address(),
        start: Instant::now() + START_DELAY,
        timeout: LONG_TIMEOUT,
        count: Some(2),
    };
    let (sender, receiver) = mpsc::channel();
    thread::spawn(move || handshake::run(&handshake_settings, &sender));
    let events = collect_events(&receiver, 1);
    let samples = samples_of(&events, ProbeKind::Handshake);

    assert_eq!(samples.len(), 2);
    assert_eq!(samples[0].scheduled_at, Duration::ZERO);
    assert_eq!(samples[1].scheduled_at, Duration::from_secs(1));
    for sample in &samples {
        assert!(latency_of(sample) < LATENCY_MARGIN);
    }
    // Each handshake is a connection of its own, and none of them sends a
    // request.
    assert_eq!(server.take_accepted_connection_count(), 2);
    assert!(server.take_received_calls().is_empty());
}

/// Returns the columns of the summary row for one kind of probe.
fn summary_row<'text>(stdout: &'text str, probe: &str) -> Vec<&'text str> {
    let row = stdout
        .lines()
        .find(|line| line.trim_start().starts_with(probe))
        .unwrap_or_else(|| panic!("no row for the {probe} probe in:\n{stdout}"));
    row.split_whitespace().collect()
}

#[test]
fn the_command_prints_a_summary_of_both_probes() {
    let server = FakeNfsServer::start(Behavior::default());
    let port = server.address().port().to_string();
    let output = Command::new(env!("CARGO_BIN_EXE_nfspulse"))
        .args([
            "--count",
            "5",
            "--interval",
            "10",
            "--port",
            &port,
            "127.0.0.1",
        ])
        .output()
        .expect("the nfspulse binary runs");

    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "nfspulse failed: {stderr}");

    // Columns: probe, probes, lost, errors, late, min, p50, and so on.
    let null_row = summary_row(&stdout, "null");
    assert_eq!(
        null_row[1..4],
        ["5", "0", "0"],
        "probes, lost, errors in: {null_row:?}"
    );
    assert_ne!(null_row[6], "n/a", "the median in: {null_row:?}");
    // Five probes at 10 ms span 50 ms, which leaves room for one handshake.
    let handshake_row = summary_row(&stdout, "handshake");
    assert_eq!(
        handshake_row[1..4],
        ["1", "0", "0"],
        "in: {handshake_row:?}"
    );
    assert_ne!(handshake_row[6], "n/a", "the median in: {handshake_row:?}");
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
    let output = Command::new(env!("CARGO_BIN_EXE_nfspulse"))
        .args([
            "--count",
            "5",
            "--interval",
            "10",
            "--port",
            &port,
            "127.0.0.1",
            "127.0.0.2",
        ])
        .output()
        .expect("the nfspulse binary runs");

    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(output.status.success());
    let lines: Vec<&str> = stdout.lines().collect();
    assert!(lines.contains(&"127.0.0.1"), "{stdout}");
    assert!(lines.contains(&"127.0.0.2"), "{stdout}");
    for line in &lines {
        if line.trim_start().starts_with("null") {
            let columns: Vec<&str> = line.split_whitespace().collect();
            assert_eq!(
                columns[1..4],
                ["5", "0", "0"],
                "probes, lost, errors in: {line}"
            );
        }
    }
    assert_eq!(first_server.take_received_calls().len(), 5);
    assert_eq!(second_server.take_received_calls().len(), 5);
}

#[test]
fn the_command_reports_a_dead_endpoint_as_lost_probes() {
    let port = closed_port().port().to_string();
    let output = Command::new(env!("CARGO_BIN_EXE_nfspulse"))
        .args([
            "--count",
            "3",
            "--interval",
            "10",
            "--port",
            &port,
            "127.0.0.1",
        ])
        .output()
        .expect("the nfspulse binary runs");

    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        output.status.success(),
        "a dead endpoint is a result, not a failure: {stderr}"
    );
    assert!(stderr.contains("cannot connect to 127.0.0.1"), "{stderr}");

    let null_row = summary_row(&stdout, "null");
    assert_eq!(
        null_row[1..4],
        ["3", "3", "0"],
        "probes, lost, errors in: {null_row:?}"
    );
    assert_eq!(
        null_row[6], "n/a",
        "a lost probe has no latency: {null_row:?}"
    );
    // The port answers the handshake with a reset, which is an error reply.
    let handshake_row = summary_row(&stdout, "handshake");
    assert_eq!(
        handshake_row[1..4],
        ["1", "0", "1"],
        "in: {handshake_row:?}"
    );
}
