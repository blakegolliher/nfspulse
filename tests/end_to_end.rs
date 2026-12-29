//! End-to-end tests: nfspulse against a fake NFS server on a loopback port.
//!
//! The time limits in these tests are generous on purpose. A lower bound on a
//! latency is exact, because the fake server never answers early. An upper
//! bound depends on how busy the machine is, so each one leaves a wide margin.

mod support;

use std::net::SocketAddr;
use std::process::Command;
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use nfspulse::endpoint::EndpointId;
use nfspulse::event::Event;
use nfspulse::prober;
use nfspulse::prober::ProberSettings;
use nfspulse::sample::{ProbeKind, ProbeOutcome, Sample};
use support::fake_nfs_server::{
    AUTH_FLAVOR_NONE, Behavior, FakeNfsServer, NFS_PROCEDURE_NULL, NFS_PROGRAM,
};

/// The longest any single test waits for the next event before it gives up.
const EVENT_WAIT_LIMIT: Duration = Duration::from_secs(30);

/// How far above the server's own delay a latency may lie on a busy machine.
const LATENCY_MARGIN: Duration = Duration::from_millis(500);

fn settings(address: SocketAddr) -> ProberSettings {
    ProberSettings {
        endpoint: EndpointId(0),
        address,
        start: Instant::now(),
        interval: Duration::from_millis(10),
        timeout: Duration::from_secs(5),
        count: Some(5),
    }
}

/// Runs a prober to completion and returns every sample it reported.
fn run_prober(settings: ProberSettings) -> Vec<Sample> {
    let (sender, receiver) = mpsc::channel();
    thread::spawn(move || prober::run(&settings, &sender));

    let mut samples = Vec::new();
    loop {
        let event = receiver
            .recv_timeout(EVENT_WAIT_LIMIT)
            .expect("the prober reports its next event within the wait limit");
        match event {
            Event::Sample(sample) => samples.push(sample),
            Event::Finished { .. } => return samples,
            other => panic!("unexpected event: {other:?}"),
        }
    }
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

#[test]
fn null_probes_are_sent_with_auth_none_and_answered() {
    let server = FakeNfsServer::start(Behavior::default());
    let samples = run_prober(settings(server.address()));

    assert_eq!(samples.len(), 5);
    for (index, sample) in samples.iter().enumerate() {
        assert_eq!(sample.kind, ProbeKind::Null);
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
    let samples = run_prober(settings(server.address()));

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
    let samples = run_prober(settings(server.address()));

    assert_eq!(samples.len(), 5);
    for sample in &samples {
        assert!(latency_of(sample) < LATENCY_MARGIN);
    }
}

#[test]
fn a_reply_slower_than_the_timeout_is_lost_and_stays_lost() {
    // Every reply arrives 150 ms after the probe's 50 ms timeout, while later
    // probes are in flight. None of them may turn a loss into an answer, and
    // none may be taken for the answer to a later probe.
    let server = FakeNfsServer::start(Behavior {
        null_delay: Duration::from_millis(200),
        ..Behavior::default()
    });
    let samples = run_prober(ProberSettings {
        timeout: Duration::from_millis(50),
        ..settings(server.address())
    });

    assert_eq!(
        samples.len(),
        5,
        "every probe must be reported, lost or not"
    );
    for sample in &samples {
        assert_eq!(sample.outcome, ProbeOutcome::Lost);
    }
}

#[test]
fn the_command_prints_a_summary_of_its_null_probes() {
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

    let null_row = stdout
        .lines()
        .find(|line| line.trim_start().starts_with("null"))
        .unwrap_or_else(|| panic!("no row for the NULL probe in:\n{stdout}"));
    let columns: Vec<&str> = null_row.split_whitespace().collect();
    // Columns: probe, probes, lost, errors, late, then the latencies.
    assert_eq!(columns[1], "5", "probes in: {null_row}");
    assert_eq!(columns[2], "0", "lost in: {null_row}");
    assert_eq!(columns[3], "0", "errors in: {null_row}");
    assert_ne!(columns[6], "n/a", "the median in: {null_row}");
}

#[test]
fn the_command_fails_with_advice_when_nothing_listens() {
    // Bind a port and close it again, so that nothing listens there.
    let address = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap();
    let port = address.port().to_string();
    let output = Command::new(env!("CARGO_BIN_EXE_nfspulse"))
        .args(["--count", "1", "--port", &port, "127.0.0.1"])
        .output()
        .expect("the nfspulse binary runs");

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success());
    assert!(stderr.contains("cannot connect to 127.0.0.1"), "{stderr}");
}
