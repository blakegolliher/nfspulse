//! The result of one probe, as the probing threads report it to the main
//! thread.
//!
//! A [`Sample`] is plain data. Every probe that was scheduled produces exactly
//! one, whether it was answered or not, so nothing is ever dropped silently
//! and a loss can never be mistaken for a fast reply.

use std::time::Duration;

use crate::endpoint::EndpointId;

/// How long after its scheduled time a probe may be sent before it counts as
/// a late send.
///
/// A healthy client sends within about 0.2 ms of the schedule, so a delay of
/// more than a millisecond means the client itself is short of CPU, and its
/// measurements deserve less trust.
pub const LATE_SEND_THRESHOLD: Duration = Duration::from_millis(1);

/// The kinds of probe. Each one measures the path to the server up to a
/// different depth.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ProbeKind {
    /// A TCP handshake on a new connection: the network and the server's
    /// kernel, without its RPC layer.
    Handshake,
    /// The NFS NULL procedure: the handshake's path plus the RPC layer.
    Null,
    /// The NFS GETATTR procedure on the export's root: NULL's path plus the
    /// server's metadata path.
    Getattr,
}

impl ProbeKind {
    /// Every kind, in the order of increasing depth.
    pub const ALL: [ProbeKind; 3] = [ProbeKind::Handshake, ProbeKind::Null, ProbeKind::Getattr];

    /// Returns the lower-case name used in output.
    pub fn name(self) -> &'static str {
        match self {
            ProbeKind::Handshake => "handshake",
            ProbeKind::Null => "null",
            ProbeKind::Getattr => "getattr",
        }
    }
}

/// What became of a probe.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProbeOutcome {
    /// The server answered within the timeout.
    Answered {
        /// Time from just before the request was written to just after the
        /// last byte of its reply was read.
        latency: Duration,
    },
    /// No answer arrived within the timeout, or there was no connection to
    /// send the probe on. A reply that arrives after the timeout does not
    /// change this.
    Lost,
    /// The server answered within the timeout, but with a refusal or an
    /// error. The time such a reply takes says nothing about the path a
    /// successful one would take, so it carries no latency.
    ErrorReply,
}

/// The result of one scheduled probe.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Sample {
    /// The endpoint that was probed.
    pub endpoint: EndpointId,
    /// The kind of probe.
    pub kind: ProbeKind,
    /// When the probe was scheduled, as time since the start of the run.
    /// Statistics group samples by this time, not by the time of the reply,
    /// so that a slow reply is charged to the moment the probe was sent.
    pub scheduled_at: Duration,
    /// True if the request was written more than [`LATE_SEND_THRESHOLD`]
    /// after `scheduled_at`.
    pub sent_late: bool,
    /// What became of the probe.
    pub outcome: ProbeOutcome,
}
