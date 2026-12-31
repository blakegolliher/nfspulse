//! The result of one probe, as the probing threads report it to the main
//! thread.
//!
//! A [`Sample`] is plain data. Every probe that was scheduled produces exactly
//! one, whether it was answered or not, so nothing is ever dropped silently
//! and a loss can never be mistaken for a fast reply.

use std::time::{Duration, Instant};

use crate::endpoint::EndpointId;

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

/// The probe of a run that reaches furthest into the server.
///
/// Every run sends handshakes and NULL calls. A run that names an export
/// sends GETATTR calls as well, and only such a run has a metadata layer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeepestProbe {
    /// The run names no export, so NULL is as deep as it reaches.
    Null,
    /// The run reads the attributes of an export's root directory.
    Getattr,
}

impl DeepestProbe {
    /// Returns the kind of the probe.
    pub fn kind(self) -> ProbeKind {
        match self {
            DeepestProbe::Null => ProbeKind::Null,
            DeepestProbe::Getattr => ProbeKind::Getattr,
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
    /// No answer arrived within the timeout, or the probe was not sent:
    /// there was no connection to send it on, or the client was too far
    /// behind its timetable; see [`is_too_late_to_send`]. A reply that
    /// arrives after the timeout does not change this.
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
    /// after `scheduled_at`, or was not written at all because the client
    /// was too far behind its timetable; see [`is_too_late_to_send`].
    pub sent_late: bool,
    /// What became of the probe.
    pub outcome: ProbeOutcome,
}

/// How long after its scheduled time a probe may be sent before it counts as
/// a late send.
///
/// A healthy client sends within about 0.2 ms of the schedule, so a delay of
/// more than a millisecond means the client itself is short of CPU, and its
/// measurements deserve less trust.
pub const LATE_SEND_THRESHOLD: Duration = Duration::from_millis(1);

/// Returns true if a probe due at `due` and written at `sent_at` counts as a
/// late send.
pub fn is_late_send(due: Instant, sent_at: Instant) -> bool {
    sent_at.saturating_duration_since(due) > LATE_SEND_THRESHOLD
}

/// Returns true if a probe due at `due` is so far behind at `now` that it is
/// not sent any more: further than `timeout`, the time after which a probe
/// counts as lost.
///
/// A client falls that far behind when it is stopped and continued, or gets
/// no CPU for seconds. Every probe that came due meanwhile is then due at
/// once. Sending them all would be a burst that no timetable asked for: an
/// hour's pause at the default interval is 36,000 requests of each type to
/// each endpoint. And it would measure nothing. A sample is booked to the
/// second in which its probe was due, and these probes would see the
/// server as it is now, under the burst.
///
/// Such a probe is reported as lost and as a late send. Had it been sent on
/// time and not been answered, it would have been given up as lost by now,
/// and that it was not sent is the client's doing.
///
/// A probe that is behind by less is still sent, late. Its latency counts
/// from the moment it is written, as always.
pub fn is_too_late_to_send(due: Instant, now: Instant, timeout: Duration) -> bool {
    now.saturating_duration_since(due) > timeout
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_send_is_late_only_beyond_one_millisecond() {
        let due = Instant::now();
        assert!(!is_late_send(due, due));
        assert!(!is_late_send(due, due + Duration::from_micros(999)));
        assert!(!is_late_send(due, due + Duration::from_millis(1)));
        assert!(is_late_send(due, due + Duration::from_micros(1001)));
        assert!(is_late_send(due, due + Duration::from_secs(1)));
    }

    #[test]
    fn a_send_ahead_of_its_time_is_not_late() {
        let due = Instant::now() + Duration::from_millis(5);
        assert!(!is_late_send(due, due - Duration::from_millis(5)));
    }

    #[test]
    fn a_probe_is_too_late_to_send_only_beyond_the_timeout() {
        let timeout = Duration::from_secs(2);
        let due = Instant::now();
        assert!(!is_too_late_to_send(due, due, timeout));
        // Late, and still sent.
        assert!(!is_too_late_to_send(
            due,
            due + Duration::from_millis(500),
            timeout
        ));
        assert!(!is_too_late_to_send(due, due + timeout, timeout));
        assert!(is_too_late_to_send(
            due,
            due + timeout + Duration::from_nanos(1),
            timeout
        ));
        assert!(is_too_late_to_send(
            due,
            due + Duration::from_secs(3600),
            timeout
        ));
    }

    #[test]
    fn a_probe_that_is_not_due_yet_is_not_too_late() {
        let timeout = Duration::from_secs(2);
        let now = Instant::now();
        assert!(!is_too_late_to_send(
            now + Duration::from_secs(10),
            now,
            timeout
        ));
    }
}
