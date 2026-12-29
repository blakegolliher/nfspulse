//! The text that the mode without a terminal UI prints.
//!
//! Formatting is kept apart from the code that collects the numbers, so that
//! a test can build statistics by hand and check the exact text.

use std::fmt;
use std::time::Duration;

use crate::endpoint::Endpoint;
use crate::sample::ProbeKind;
use crate::statistics::{ProbeStatistics, RunStatistics};

/// The text shown in place of a number that does not exist, such as the
/// median of a probe that was never answered.
const NOT_AVAILABLE: &str = "n/a";

/// The summary printed at the end of a run: one table per endpoint with one
/// row per kind of probe.
///
/// Its `Display` implementation produces the text.
#[derive(Debug, Clone, Copy)]
pub struct Summary<'run> {
    /// Every endpoint that was probed, in the order to print them.
    pub endpoints: &'run [Endpoint],
    /// The statistics of the run.
    pub statistics: &'run RunStatistics,
    /// The time between probes of each RPC type.
    pub interval: Duration,
    /// The time after which a probe counted as lost.
    pub timeout: Duration,
}

impl fmt::Display for Summary<'_> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(
            formatter,
            "nfspulse summary: NFSv3 over TCP, interval {} ms, timeout {} ms",
            self.interval.as_millis(),
            self.timeout.as_millis()
        )?;
        for endpoint in self.endpoints {
            writeln!(formatter)?;
            writeln!(formatter, "{}", endpoint.label())?;
            write_table_header(formatter)?;
            let statistics = self.statistics.endpoint(endpoint.id);
            for kind in ProbeKind::ALL {
                let probe = statistics.probe(kind);
                // A kind with no probes at all was not part of this run.
                if probe.probes() > 0 {
                    write_probe_row(formatter, kind, probe)?;
                }
            }
        }
        writeln!(formatter)?;
        writeln!(
            formatter,
            "Latencies are in milliseconds and cover answered probes only. 'late' counts probes \
             sent more than 1 ms behind schedule, which means the client was short of CPU."
        )
    }
}

fn write_table_header(formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
    writeln!(
        formatter,
        "  {:<10}{:>8}{:>8}{:>8}{:>8}{:>10}{:>10}{:>10}{:>10}{:>10}{:>10}",
        "probe", "probes", "lost", "errors", "late", "min", "p50", "p90", "p99", "p99.9", "max"
    )
}

fn write_probe_row(
    formatter: &mut fmt::Formatter<'_>,
    kind: ProbeKind,
    probe: &ProbeStatistics,
) -> fmt::Result {
    writeln!(
        formatter,
        "  {:<10}{:>8}{:>8}{:>8}{:>8}{:>10}{:>10}{:>10}{:>10}{:>10}{:>10}",
        kind.name(),
        probe.probes(),
        probe.lost(),
        probe.error_replies(),
        probe.late_sends(),
        format_milliseconds(probe.fastest()),
        format_milliseconds(probe.median()),
        format_milliseconds(probe.percentile(90.0)),
        format_milliseconds(probe.percentile(99.0)),
        format_milliseconds(probe.percentile_999()),
        format_milliseconds(probe.slowest()),
    )
}

/// Formats a latency in milliseconds with microsecond resolution, or as
/// [`NOT_AVAILABLE`] if there is none.
pub fn format_milliseconds(latency: Option<Duration>) -> String {
    match latency {
        Some(latency) => format!("{:.3}", latency.as_secs_f64() * 1000.0),
        None => NOT_AVAILABLE.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::endpoint;
    use crate::endpoint::EndpointId;
    use crate::sample::{ProbeOutcome, Sample};

    const INTERVAL: Duration = Duration::from_millis(100);
    const TIMEOUT: Duration = Duration::from_secs(2);

    fn null_sample(outcome: ProbeOutcome) -> Sample {
        Sample {
            endpoint: EndpointId(0),
            kind: ProbeKind::Null,
            scheduled_at: Duration::ZERO,
            sent_late: false,
            outcome,
        }
    }

    #[test]
    fn formats_milliseconds_with_three_decimals() {
        assert_eq!(
            format_milliseconds(Some(Duration::from_micros(142))),
            "0.142"
        );
        assert_eq!(
            format_milliseconds(Some(Duration::from_millis(1500))),
            "1500.000"
        );
        assert_eq!(format_milliseconds(None), "n/a");
    }

    #[test]
    fn prints_one_row_per_probe_kind_that_ran() {
        let endpoints = endpoint::resolve_targets(&["127.0.0.1".to_string()]).unwrap();
        let mut statistics = RunStatistics::new(1, TIMEOUT);
        for microseconds in [200, 100, 300] {
            let latency = Duration::from_micros(microseconds);
            statistics.record(&null_sample(ProbeOutcome::Answered { latency }));
        }
        statistics.record(&null_sample(ProbeOutcome::Lost));

        let summary = Summary {
            endpoints: &endpoints,
            statistics: &statistics,
            interval: INTERVAL,
            timeout: TIMEOUT,
        };
        let text = summary.to_string();
        let lines: Vec<&str> = text.lines().collect();

        assert_eq!(
            lines[0],
            "nfspulse summary: NFSv3 over TCP, interval 100 ms, timeout 2000 ms"
        );
        assert_eq!(lines[2], "127.0.0.1");
        let header: Vec<&str> = lines[3].split_whitespace().collect();
        assert_eq!(
            header,
            [
                "probe", "probes", "lost", "errors", "late", "min", "p50", "p90", "p99", "p99.9",
                "max"
            ]
        );
        // Four probes, one lost. Of the three answers the median is the
        // second smallest, 0.200 ms. There are too few samples for p99.9.
        let row: Vec<&str> = lines[4].split_whitespace().collect();
        assert_eq!(
            row,
            [
                "null", "4", "1", "0", "0", "0.100", "0.200", "0.300", "0.300", "n/a", "0.300"
            ]
        );
        // Handshake and GETATTR did not run, so they have no row.
        assert!(!text.contains("handshake"));
        assert!(!text.contains("getattr"));
    }

    #[test]
    fn a_probe_that_was_never_answered_shows_no_latency() {
        let endpoints = endpoint::resolve_targets(&["127.0.0.1".to_string()]).unwrap();
        let mut statistics = RunStatistics::new(1, TIMEOUT);
        statistics.record(&null_sample(ProbeOutcome::Lost));

        let summary = Summary {
            endpoints: &endpoints,
            statistics: &statistics,
            interval: INTERVAL,
            timeout: TIMEOUT,
        };
        let text = summary.to_string();
        let row: Vec<&str> = text.lines().nth(4).unwrap().split_whitespace().collect();
        assert_eq!(
            row,
            [
                "null", "1", "1", "0", "0", "n/a", "n/a", "n/a", "n/a", "n/a", "n/a"
            ]
        );
    }
}
