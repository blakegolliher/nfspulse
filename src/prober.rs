//! Probes one endpoint with NFS NULL calls and reports every result.
//!
//! One prober runs in its own thread per endpoint. It owns the connection to
//! that endpoint and reports to the main thread through a channel.
//!
//! This prober sends one probe at a time and waits for its reply. A reply
//! slower than the interval therefore delays the next probe, which then counts
//! as a late send.

use std::net::SocketAddr;
use std::sync::mpsc::Sender;
use std::thread;
use std::time::{Duration, Instant};

use crate::endpoint::EndpointId;
use crate::event::Event;
use crate::nfs3;
use crate::rpc::Credential;
use crate::rpc_client::{CallError, RpcClient};
use crate::sample::{LATE_SEND_THRESHOLD, ProbeKind, ProbeOutcome, Sample};
use crate::schedule::Schedule;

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

/// Marks that the main thread has dropped its end of the channel, which is
/// how it tells the probing threads to stop.
struct ReceiverGone;

/// Probes the endpoint until the configured number of probes has been sent,
/// or until the main thread stops listening.
pub fn run(settings: &ProberSettings, events: &Sender<Event>) {
    // The only error is that nobody is listening any more, and then there is
    // nobody to report it to either.
    let _ = probe_until_finished(settings, events);
}

fn probe_until_finished(
    settings: &ProberSettings,
    events: &Sender<Event>,
) -> Result<(), ReceiverGone> {
    let endpoint = settings.endpoint;
    let mut client = match RpcClient::try_new(settings.address, settings.timeout) {
        Ok(client) => client,
        Err(error) => {
            return send(
                events,
                Event::Fatal {
                    endpoint,
                    message: error.to_string(),
                },
            );
        }
    };

    let mut schedule = Schedule::new(
        settings.start,
        Duration::ZERO,
        settings.interval,
        settings.count,
    );
    while let Some(slot) = schedule.take_next_slot() {
        thread::sleep(slot.due.saturating_duration_since(Instant::now()));

        let sent_at = Instant::now();
        let result = client.call(nfs3::NULL, &Credential::None, &[]);
        let latency = sent_at.elapsed();

        let outcome = match result {
            Ok(results) => match nfs3::decode_null_result(&results) {
                Ok(()) => ProbeOutcome::Answered { latency },
                Err(_) => ProbeOutcome::ErrorReply,
            },
            Err(CallError::TimedOut { .. }) => ProbeOutcome::Lost,
            Err(CallError::Rejected(_)) => ProbeOutcome::ErrorReply,
            Err(error) => {
                return send(
                    events,
                    Event::Fatal {
                        endpoint,
                        message: error.to_string(),
                    },
                );
            }
        };
        let sample = Sample {
            endpoint,
            kind: ProbeKind::Null,
            scheduled_at: slot.offset,
            sent_late: sent_at.saturating_duration_since(slot.due) > LATE_SEND_THRESHOLD,
            outcome,
        };
        send(events, Event::Sample(sample))?;
    }
    send(events, Event::Finished { endpoint })
}

fn send(events: &Sender<Event>, event: Event) -> Result<(), ReceiverGone> {
    events.send(event).map_err(|_| ReceiverGone)
}
