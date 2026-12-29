//! The `nfspulse` command: parses the command line, runs the chosen mode, and
//! reports any error.

use std::io;
use std::process::ExitCode;

use clap::Parser;
use nfspulse::headless;
use nfspulse::json_lines;
use nfspulse::options::Options;
use nfspulse::ui::terminal;

/// The ways to show a run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mode {
    /// The live display in the terminal.
    Live,
    /// Nothing while the run lasts, and a summary at its end.
    Summary,
    /// One JSON object for each second.
    JsonLines,
}

fn main() -> ExitCode {
    let options = Options::parse();
    let result = match mode_for(&options) {
        Mode::Live => terminal::run(&options),
        Mode::Summary => headless::run(&options),
        Mode::JsonLines => json_lines::run(&options),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("nfspulse: {error}");
            ExitCode::FAILURE
        }
    }
}

/// Decides how the run is shown.
///
/// `--json` asks for JSON lines, with or without `--count`. With `--count`
/// alone the user asked for a run of fixed length and its summary. Without
/// a terminal on standard output there is nothing to draw on, as when the
/// output goes to a file, so the run is then probed until it is interrupted
/// and summarized as well.
fn mode_for(options: &Options) -> Mode {
    use std::io::IsTerminal;

    if options.json {
        Mode::JsonLines
    } else if options.count.is_none() && io::stdout().is_terminal() {
        Mode::Live
    } else {
        Mode::Summary
    }
}
