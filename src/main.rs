//! The `nfspulse` command: parses the command line, runs the chosen mode, and
//! reports any error.

use std::io;
use std::process::ExitCode;

use clap::Parser;
use nfspulse::headless;
use nfspulse::options::Options;
use nfspulse::ui::terminal;

fn main() -> ExitCode {
    let options = Options::parse();
    let result = if wants_live_display(&options) {
        terminal::run(&options)
    } else {
        headless::run(&options)
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("nfspulse: {error}");
            ExitCode::FAILURE
        }
    }
}

/// Returns true if the run should be shown live.
///
/// With `--count` the user asked for a run of fixed length and its summary.
/// Without a terminal on standard output there is nothing to draw on, as
/// when the output goes to a file, so the run is then probed until it is
/// interrupted and summarized as well.
fn wants_live_display(options: &Options) -> bool {
    use std::io::IsTerminal;

    options.count.is_none() && io::stdout().is_terminal()
}
