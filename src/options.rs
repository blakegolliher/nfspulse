//! The command-line options.

use std::time::Duration;

use clap::Parser;

use crate::nfs3;

/// Shortest accepted `--interval`. One probe per millisecond is already a
/// thousand requests a second for each RPC type and endpoint.
const MIN_INTERVAL: Duration = Duration::from_millis(1);

/// Longest accepted `--interval`. Latency is graphed in one-second columns,
/// and a column without a single probe would be a hole in the graph.
const MAX_INTERVAL: Duration = Duration::from_secs(1);

/// Shortest accepted `--timeout`.
const MIN_TIMEOUT: Duration = Duration::from_millis(1);

/// Longest accepted `--timeout`. A probe that has waited a minute is lost by
/// any standard, and the bound keeps the latency histograms small.
const MAX_TIMEOUT: Duration = Duration::from_secs(60);

/// Probes NFS servers with harmless requests and reports the latency of each.
#[derive(Debug, Clone, Parser)]
#[command(name = "nfspulse", version)]
pub struct Options {
    /// Time between probes of each RPC type, per endpoint, in milliseconds
    #[arg(long, value_name = "MS", default_value = "100", value_parser = parse_interval)]
    pub interval: Duration,

    /// A probe with no reply after this many milliseconds counts as lost
    #[arg(long, value_name = "MS", default_value = "2000", value_parser = parse_timeout)]
    pub timeout: Duration,

    /// Send N probes of each type, print a summary, and exit
    #[arg(long, value_name = "N", value_parser = clap::value_parser!(u64).range(1..))]
    pub count: Option<u64>,

    /// TCP port of the NFS service
    #[arg(long, value_name = "PORT", default_value_t = nfs3::DEFAULT_PORT)]
    pub port: u16,

    /// Host names or IP addresses of the NFS servers to probe
    #[arg(required = true, value_name = "TARGET")]
    pub targets: Vec<String>,
}

fn parse_interval(text: &str) -> Result<Duration, String> {
    parse_milliseconds(text, MIN_INTERVAL, MAX_INTERVAL)
}

fn parse_timeout(text: &str) -> Result<Duration, String> {
    parse_milliseconds(text, MIN_TIMEOUT, MAX_TIMEOUT)
}

/// Parses a whole number of milliseconds that must lie between `minimum` and
/// `maximum`.
fn parse_milliseconds(
    text: &str,
    minimum: Duration,
    maximum: Duration,
) -> Result<Duration, String> {
    let out_of_range = || {
        format!(
            "must be a whole number of milliseconds from {} to {}",
            minimum.as_millis(),
            maximum.as_millis()
        )
    };
    let milliseconds: u64 = text.parse().map_err(|_| out_of_range())?;
    let duration = Duration::from_millis(milliseconds);
    if duration < minimum || duration > maximum {
        return Err(out_of_range());
    }
    Ok(duration)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(arguments: &[&str]) -> Result<Options, clap::Error> {
        let mut command_line = vec!["nfspulse"];
        command_line.extend_from_slice(arguments);
        Options::try_parse_from(command_line)
    }

    #[test]
    fn defaults_match_the_documentation() {
        let options = parse(&["vip1"]).unwrap();
        assert_eq!(options.interval, Duration::from_millis(100));
        assert_eq!(options.timeout, Duration::from_millis(2000));
        assert_eq!(options.count, None);
        assert_eq!(options.port, 2049);
        assert_eq!(options.targets, ["vip1"]);
    }

    #[test]
    fn accepts_every_option_and_several_targets() {
        let options = parse(&[
            "--interval",
            "20",
            "--timeout",
            "500",
            "--count",
            "100",
            "--port",
            "12049",
            "vip1",
            "vip2",
        ])
        .unwrap();
        assert_eq!(options.interval, Duration::from_millis(20));
        assert_eq!(options.timeout, Duration::from_millis(500));
        assert_eq!(options.count, Some(100));
        assert_eq!(options.port, 12049);
        assert_eq!(options.targets, ["vip1", "vip2"]);
    }

    #[test]
    fn requires_a_target() {
        assert!(parse(&[]).is_err());
    }

    #[test]
    fn rejects_intervals_outside_one_millisecond_to_one_second() {
        assert!(parse(&["--interval", "0", "vip1"]).is_err());
        assert!(parse(&["--interval", "1001", "vip1"]).is_err());
        assert!(parse(&["--interval", "fast", "vip1"]).is_err());
        assert!(parse(&["--interval", "1", "vip1"]).is_ok());
        assert!(parse(&["--interval", "1000", "vip1"]).is_ok());
    }

    #[test]
    fn rejects_timeouts_outside_one_millisecond_to_one_minute() {
        assert!(parse(&["--timeout", "0", "vip1"]).is_err());
        assert!(parse(&["--timeout", "60001", "vip1"]).is_err());
        assert!(parse(&["--timeout", "60000", "vip1"]).is_ok());
    }

    #[test]
    fn rejects_a_count_of_zero() {
        assert!(parse(&["--count", "0", "vip1"]).is_err());
    }

    #[test]
    fn the_range_error_tells_the_user_the_limits() {
        let error = parse(&["--interval", "5000", "vip1"])
            .unwrap_err()
            .to_string();
        assert!(error.contains("from 1 to 1000"), "{error}");
    }
}
