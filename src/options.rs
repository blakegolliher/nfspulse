//! The command-line options.
//!
//! `main` parses them once and chooses from them how the run is shown. The
//! chosen mode hands them to [`run::start`](crate::run::start), which
//! resolves the targets and turns the rest into the plan for the probing
//! threads. The mode also reads from them what its output states, such as
//! the interval and the timeout.
//!
//! The parser checks every value against the bounds named here, so the rest
//! of the crate can rely on them: an interval, for one, is never zero.

use std::time::Duration;

use clap::Parser;

use crate::mount::ExportPath;
use crate::nfs3;
use crate::sample::DeepestProbe;

/// Shortest accepted `--interval`. One probe per millisecond is already a
/// thousand requests a second for each RPC type and endpoint.
const MIN_INTERVAL: Duration = Duration::from_millis(1);

/// Longest accepted `--interval`. Latency is graphed in one-second columns,
/// and a column without a single probe would be a hole in the graph.
const MAX_INTERVAL: Duration = Duration::from_secs(1);

/// Shortest accepted `--timeout`. The option counts whole milliseconds, and
/// with a timeout of zero every probe would be lost the moment it is sent.
const MIN_TIMEOUT: Duration = Duration::from_millis(1);

/// Longest accepted `--timeout`. A probe that has waited a minute is lost by
/// any standard, and the bound keeps the latency histograms small.
const MAX_TIMEOUT: Duration = Duration::from_secs(60);

/// Printed below the list of options by `--help`.
const HELP_FOOTER: &str = "\
Each endpoint is probed in up to three ways, and the latency is divided into
layers by comparing them:

  network   a TCP handshake with the NFS port
  rpc       what an NFS NULL call takes beyond the handshake
  metadata  what an NFS GETATTR call takes beyond NULL (needs --export)

The layers are differences between the medians of separate probes, so they
are estimates. nfspulse reads only: it mounts nothing and writes nothing.";

/// Probes NFS servers with harmless requests and reports the latency of each.
#[derive(Debug, Clone, Parser)]
#[command(name = "nfspulse", version, after_help = HELP_FOOTER)]
pub struct Options {
    /// Export whose root directory the GETATTR probe reads; adds the
    /// metadata layer
    #[arg(long, value_name = "PATH", value_parser = parse_export_path)]
    pub export: Option<ExportPath>,

    /// Time between probes of each RPC type, per endpoint, in milliseconds
    #[arg(long, value_name = "MS", default_value = "100", value_parser = parse_interval)]
    pub interval: Duration,

    /// A probe with no reply after this many milliseconds counts as lost
    #[arg(long, value_name = "MS", default_value = "2000", value_parser = parse_timeout)]
    pub timeout: Duration,

    /// Send N probes of each type, print a summary, and exit
    #[arg(long, value_name = "N", value_parser = clap::value_parser!(u64).range(1..))]
    pub count: Option<u64>,

    /// Write one JSON object per second to standard output instead of
    /// showing the terminal UI
    #[arg(long)]
    pub json: bool,

    /// TCP port of the NFS service
    #[arg(long, value_name = "PORT", default_value_t = nfs3::DEFAULT_PORT)]
    pub port: u16,

    /// TCP port of the MOUNT service [default: ask the server's port mapper]
    #[arg(
        long,
        value_name = "PORT",
        requires = "export",
        value_parser = clap::value_parser!(u16).range(1..)
    )]
    pub mount_port: Option<u16>,

    /// Send NFS and MOUNT requests from a source port below 1024, which many
    /// exports require; needs root
    #[arg(long)]
    pub reserved_port: bool,

    /// Host names or IP addresses of the NFS servers to probe
    #[arg(required = true, value_name = "TARGET")]
    pub targets: Vec<String>,
}

impl Options {
    /// Returns the probe of this run that reaches furthest into the server:
    /// GETATTR if an export is named, and NULL otherwise.
    pub fn deepest_probe(&self) -> DeepestProbe {
        match self.export {
            Some(_) => DeepestProbe::Getattr,
            None => DeepestProbe::Null,
        }
    }
}

fn parse_export_path(text: &str) -> Result<ExportPath, String> {
    ExportPath::try_new(text).map_err(|error| error.to_string())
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
        assert_eq!(options.export, None);
        assert_eq!(options.mount_port, None);
        assert!(!options.reserved_port);
        assert_eq!(options.targets, ["vip1"]);
        assert!(!options.json);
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
            "--export",
            "/data",
            "--mount-port",
            "20048",
            "--reserved-port",
            "--json",
            "vip1",
            "vip2",
        ])
        .unwrap();
        assert_eq!(options.interval, Duration::from_millis(20));
        assert_eq!(options.timeout, Duration::from_millis(500));
        assert_eq!(options.count, Some(100));
        assert_eq!(options.port, 12049);
        assert_eq!(options.export, Some(ExportPath::try_new("/data").unwrap()));
        assert_eq!(options.mount_port, Some(20048));
        assert!(options.reserved_port);
        assert!(options.json);
        assert_eq!(options.targets, ["vip1", "vip2"]);
    }

    #[test]
    fn rejects_an_empty_or_oversized_export_path() {
        assert!(parse(&["--export", "", "vip1"]).is_err());
        assert!(parse(&["--export", &"a".repeat(1025), "vip1"]).is_err());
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
    fn the_range_error_tells_the_user_the_limits() {
        let error = parse(&["--interval", "5000", "vip1"])
            .unwrap_err()
            .to_string();
        assert!(error.contains("from 1 to 1000"), "{error}");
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
    fn the_mount_port_needs_an_export_and_cannot_be_zero() {
        assert!(parse(&["--mount-port", "20048", "vip1"]).is_err());
        assert!(parse(&["--export", "/data", "--mount-port", "0", "vip1"]).is_err());
        assert!(parse(&["--export", "/data", "--mount-port", "20048", "vip1"]).is_ok());
    }

    #[test]
    fn requires_a_target() {
        assert!(parse(&[]).is_err());
    }

    #[test]
    fn the_help_text_says_that_layers_are_estimates() {
        use clap::CommandFactory;

        let help = Options::command().render_help().to_string();
        assert!(help.contains("estimates"), "{help}");
    }
}
