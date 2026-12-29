//! The `nfspulse` command: parses the command line, runs the chosen mode, and
//! reports any error.

use std::process::ExitCode;

use clap::Parser;
use nfspulse::headless;
use nfspulse::options::Options;

fn main() -> ExitCode {
    let options = Options::parse();
    match headless::run(&options) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("nfspulse: {error}");
            ExitCode::FAILURE
        }
    }
}
