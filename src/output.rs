//! The summary of a run, as text.
//!
//! It is printed at the end of a run that showed nothing while it lasted,
//! and after the live display when the user leaves it. The JSON lines have
//! a module of their own, [`json_lines`](crate::json_lines).
//!
//! Formatting is kept apart from the code that collects the numbers, so that
//! a test can build statistics by hand and check the exact text.

use std::fmt;
use std::time::Duration;

use crate::endpoint::Endpoint;
use crate::sample::{DeepestProbe, ProbeKind};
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
    /// The deepest probe of the run. Only a run that reaches GETATTR has a
    /// row for it and a metadata layer.
    pub deepest_probe: DeepestProbe,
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
                let is_part_of_the_run =
                    kind != ProbeKind::Getattr || self.deepest_probe == DeepestProbe::Getattr;
                if is_part_of_the_run {
                    write_probe_row(formatter, kind, statistics.probe(kind))?;
                }
            }
            write_layers_row(formatter, statistics, self.deepest_probe)?;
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
    deepest_probe: DeepestProbe,
) -> fmt::Result {
    let layers = statistics.layers();
    write!(
        formatter,
        "  {:<10}network {}   rpc {}",
        "layers",
        format_milliseconds(layers.network),
        format_milliseconds(layers.rpc)
    )?;
    if deepest_probe == DeepestProbe::Getattr {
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

    /// Returns the summary of a run against one endpoint with the given
    /// samples.
    fn summary_text(samples: &[Sample], deepest_probe: DeepestProbe) -> String {
        let endpoints = endpoint::resolve_targets(&["127.0.0.1".to_string()]).unwrap();
        let mut statistics = RunStatistics::new(1, TIMEOUT);
        for sample in samples {
            statistics.record(sample);
        }
        let summary = Summary {
            endpoints: &endpoints,
            statistics: &statistics,
            deepest_probe,
            interval: INTERVAL,
            timeout: TIMEOUT,
        };
        summary.to_string()
    }

    /// Returns the words of the row that starts with `label` in the summary
    /// of a run against one endpoint with the given samples.
    fn summary_row(
        samples: &[Sample],
        deepest_probe: DeepestProbe,
        label: &str,
    ) -> Option<Vec<String>> {
        let text = summary_text(samples, deepest_probe);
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
            summary_row(&samples, DeepestProbe::Getattr, "layers").unwrap(),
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
            summary_row(&samples, DeepestProbe::Null, "layers").unwrap(),
            ["layers", "network", "1.000", "rpc", "2.000"]
        );
        assert_eq!(summary_row(&samples, DeepestProbe::Null, "getattr"), None);
    }

    #[test]
    fn a_run_with_an_export_has_a_getattr_row_before_any_getattr_probe_has_an_outcome() {
        // A run that is interrupted early may have heard of no GETATTR probe
        // yet. Its summary must not look like that of a run without an
        // export.
        let samples = [answered(ProbeKind::Handshake, 1)];
        assert_eq!(
            summary_row(&samples, DeepestProbe::Getattr, "getattr").unwrap(),
            [
                "getattr", "0", "0", "0", "0", "n/a", "n/a", "n/a", "n/a", "n/a", "n/a"
            ]
        );
        assert_eq!(
            summary_row(&samples, DeepestProbe::Getattr, "layers").unwrap(),
            [
                "layers", "network", "1.000", "rpc", "n/a", "metadata", "n/a"
            ]
        );
    }

    #[test]
    fn a_layer_without_a_measurement_is_not_printed_as_zero() {
        let samples = [
            answered(ProbeKind::Handshake, 1),
            answered(ProbeKind::Null, 3),
            sample(ProbeKind::Getattr, ProbeOutcome::Lost),
        ];
        assert_eq!(
            summary_row(&samples, DeepestProbe::Getattr, "layers").unwrap(),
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
    fn the_summary_begins_with_a_title_and_a_table_for_each_endpoint() {
        let text = summary_text(&[null_sample(ProbeOutcome::Lost)], DeepestProbe::Null);
        let lines: Vec<&str> = text.lines().collect();

        assert_eq!(
            lines[0],
            "nfspulse summary: NFSv3 over TCP, interval 100 ms, timeout 2000 ms"
        );
        assert_eq!(lines[1], "");
        assert_eq!(lines[2], "127.0.0.1");
        let header: Vec<&str> = lines[3].split_whitespace().collect();
        assert_eq!(
            header,
            [
                "probe", "probes", "lost", "errors", "late", "min", "p50", "p90", "p99", "p99.9",
                "max"
            ]
        );
    }

    #[test]
    fn the_whole_text_of_a_summary_has_its_columns_lined_up() {
        let samples = [
            answered(ProbeKind::Handshake, 1),
            answered(ProbeKind::Null, 3),
            null_sample(ProbeOutcome::Lost),
            answered(ProbeKind::Getattr, 7),
        ];
        let text = summary_text(&samples, DeepestProbe::Getattr);
        let lines: Vec<&str> = text.lines().collect();

        // The label of a row is flush left, and every number ends where its
        // heading ends.
        let expected_table = [
            "nfspulse summary: NFSv3 over TCP, interval 100 ms, timeout 2000 ms",
            "",
            "127.0.0.1",
            "  probe       probes    lost  errors    late       min       p50       p90       p99     p99.9       max",
            "  handshake        1       0       0       0     1.000     1.000     1.000     1.000       n/a     1.000",
            "  null             2       1       0       0     3.000     3.000     3.000     3.000       n/a     3.000",
            "  getattr          1       0       0       0     7.000     7.000     7.000     7.000       n/a     7.000",
            "  layers    network 1.000   rpc 2.000   metadata 4.000",
            "",
        ];
        assert_eq!(lines[..expected_table.len()], expected_table);
        assert_eq!(lines[expected_table.len()..], EXPLANATION);
        assert!(text.ends_with("that.\n"), "the last line ends the text");
    }

    #[test]
    fn a_row_counts_the_probes_and_gives_the_percentiles_of_the_answers() {
        let mut samples = Vec::new();
        for microseconds in [200, 100, 300] {
            let latency = Duration::from_micros(microseconds);
            samples.push(null_sample(ProbeOutcome::Answered { latency }));
        }
        samples.push(null_sample(ProbeOutcome::Lost));

        // Four probes, one lost. Of the three answers the median is the
        // second smallest, 0.200 ms. There are too few samples for p99.9.
        assert_eq!(
            summary_row(&samples, DeepestProbe::Null, "null").unwrap(),
            [
                "null", "4", "1", "0", "0", "0.100", "0.200", "0.300", "0.300", "n/a", "0.300"
            ]
        );
    }

    #[test]
    fn a_probe_that_was_never_answered_shows_no_latency() {
        let samples = [null_sample(ProbeOutcome::Lost)];
        assert_eq!(
            summary_row(&samples, DeepestProbe::Null, "null").unwrap(),
            [
                "null", "1", "1", "0", "0", "n/a", "n/a", "n/a", "n/a", "n/a", "n/a"
            ]
        );
    }
}
