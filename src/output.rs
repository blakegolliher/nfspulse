//! The text that the mode without a terminal UI prints.
//!
//! Formatting is kept apart from the code that collects the numbers, so that
//! a test can build statistics by hand and check the exact text.

use std::fmt;
use std::time::Duration;

use crate::endpoint::Endpoint;
use crate::sample::ProbeKind;
use crate::statistics::{EndpointStatistics, ProbeStatistics, RunStatistics};

/// The text shown in place of a number that does not exist, such as the
/// median of a probe that was never answered.
pub const NOT_AVAILABLE: &str = "n/a";

/// The summary printed at the end of a run: one table per endpoint with one
/// row per kind of probe, followed by the layers computed from them.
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
            write_layers_row(formatter, statistics)?;
        }
        writeln!(formatter)?;
        for line in EXPLANATION {
            writeln!(formatter, "{line}")?;
        }
        Ok(())
    }
}

/// What the figures of the summary mean. The lines are broken by hand to fit
/// a terminal of 80 columns, because a terminal breaks a line that is too
/// long in the middle of a word.
const EXPLANATION: [&str; 6] = [
    "Latencies are in milliseconds and cover answered probes only.",
    "'late' counts probes sent more than 1 ms behind schedule, which means the",
    "client was short of CPU.",
    "Layers are estimates: network is the handshake's median (p50), rpc is what",
    "the null median adds to it, and metadata is what the getattr median adds to",
    "that.",
];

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

/// Writes the layers of one endpoint. The metadata layer is listed only if
/// GETATTR probes were part of the run.
fn write_layers_row(
    formatter: &mut fmt::Formatter<'_>,
    statistics: &EndpointStatistics,
) -> fmt::Result {
    let layers = statistics.layers();
    write!(
        formatter,
        "  {:<10}network {}   rpc {}",
        "layers",
        format_milliseconds(layers.network),
        format_milliseconds(layers.rpc)
    )?;
    if statistics.probe(ProbeKind::Getattr).probes() > 0 {
        write!(
            formatter,
            "   metadata {}",
            format_milliseconds(layers.metadata)
        )?;
    }
    writeln!(formatter)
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

    fn sample(kind: ProbeKind, outcome: ProbeOutcome) -> Sample {
        Sample {
            endpoint: EndpointId(0),
            kind,
            scheduled_at: Duration::ZERO,
            sent_late: false,
            outcome,
        }
    }

    fn null_sample(outcome: ProbeOutcome) -> Sample {
        sample(ProbeKind::Null, outcome)
    }

    fn answered(kind: ProbeKind, milliseconds: u64) -> Sample {
        let latency = Duration::from_millis(milliseconds);
        sample(kind, ProbeOutcome::Answered { latency })
    }

    /// Returns the words of the summary row that starts with `label`, for a
    /// run against one endpoint with the given samples.
    fn summary_row(samples: &[Sample], label: &str) -> Option<Vec<String>> {
        let endpoints = endpoint::resolve_targets(&["127.0.0.1".to_string()]).unwrap();
        let mut statistics = RunStatistics::new(1, TIMEOUT);
        for sample in samples {
            statistics.record(sample);
        }
        let summary = Summary {
            endpoints: &endpoints,
            statistics: &statistics,
            interval: INTERVAL,
            timeout: TIMEOUT,
        };
        let text = summary.to_string();
        let row = text
            .lines()
            .find(|line| line.split_whitespace().next() == Some(label))?;
        Some(row.split_whitespace().map(str::to_string).collect())
    }

    #[test]
    fn prints_three_layers_when_getattr_was_probed() {
        let samples = [
            answered(ProbeKind::Handshake, 1),
            answered(ProbeKind::Null, 3),
            answered(ProbeKind::Getattr, 7),
        ];
        // The steps between the medians 1, 3 and 7 ms are 1, 2 and 4 ms.
        assert_eq!(
            summary_row(&samples, "layers").unwrap(),
            [
                "layers", "network", "1.000", "rpc", "2.000", "metadata", "4.000"
            ]
        );
    }

    #[test]
    fn prints_two_layers_when_getattr_was_not_probed() {
        let samples = [
            answered(ProbeKind::Handshake, 1),
            answered(ProbeKind::Null, 3),
        ];
        assert_eq!(
            summary_row(&samples, "layers").unwrap(),
            ["layers", "network", "1.000", "rpc", "2.000"]
        );
        assert_eq!(summary_row(&samples, "getattr"), None);
    }

    #[test]
    fn a_layer_without_a_measurement_is_not_printed_as_zero() {
        let samples = [
            answered(ProbeKind::Handshake, 1),
            answered(ProbeKind::Null, 3),
            sample(ProbeKind::Getattr, ProbeOutcome::Lost),
        ];
        assert_eq!(
            summary_row(&samples, "layers").unwrap(),
            [
                "layers", "network", "1.000", "rpc", "2.000", "metadata", "n/a"
            ]
        );
    }

    #[test]
    fn the_explanation_fits_a_terminal_of_80_columns() {
        for line in EXPLANATION {
            assert!(line.chars().count() <= 80, "{line}");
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
        for line in &lines {
            let label = line.split_whitespace().next();
            assert_ne!(label, Some("handshake"));
            assert_ne!(label, Some("getattr"));
        }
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
