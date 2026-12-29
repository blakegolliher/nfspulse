//! The mode without a terminal UI: probe, then print a summary.
//!
//! This is where the threads meet. The main thread starts the probing
//! threads, then does nothing but receive their events, add each sample to
//! the statistics, and print the summary once every thread has finished or
//! the user interrupts the run.

use std::error::Error;
use std::fmt;
use std::sync::mpsc;
use std::sync::mpsc::{Receiver, Sender};

use crate::endpoint;
use crate::endpoint::{Endpoint, ResolveError};
use crate::event::Event;
use crate::monitor;
use crate::monitor::{ProbePlan, StartError};
use crate::options::Options;
use crate::output::Summary;
use crate::statistics::RunStatistics;

/// Probes every target named in `options`, then prints the summary to
/// standard output. Notes about single endpoints go to standard error while
/// the run is in progress.
///
/// # Errors
///
/// Returns a [`RunError`] if a target cannot be resolved, or if a thread or
/// the interrupt handler cannot be set up.
pub fn run(options: &Options) -> Result<(), RunError> {
    let endpoints = endpoint::resolve_targets(&options.targets)?;
    let (sender, receiver) = mpsc::channel::<Event>();
    install_interrupt_handler(sender.clone())?;

    let plan = ProbePlan {
        port: options.port,
        interval: options.interval,
        timeout: options.timeout,
        count: options.count,
    };
    let thread_count = monitor::start(&endpoints, &plan, &sender)?;

    let mut statistics = RunStatistics::new(endpoints.len(), options.timeout);
    collect_events(&receiver, &endpoints, thread_count, &mut statistics);

    let summary = Summary {
        endpoints: &endpoints,
        statistics: &statistics,
        interval: options.interval,
        timeout: options.timeout,
    };
    print!("{summary}");
    Ok(())
}

/// Makes Ctrl-C and a termination signal end the run with a summary instead
/// of killing the process.
fn install_interrupt_handler(sender: Sender<Event>) -> Result<(), RunError> {
    ctrlc::set_handler(move || {
        // If the main thread is already gone, the process is exiting anyway.
        let _ = sender.send(Event::Interrupted);
    })
    .map_err(RunError::InterruptHandler)
}

/// Receives events until every probing thread has finished or the user
/// interrupts.
fn collect_events(
    receiver: &Receiver<Event>,
    endpoints: &[Endpoint],
    thread_count: usize,
    statistics: &mut RunStatistics,
) {
    let mut running_threads = thread_count;
    while running_threads > 0 {
        // The interrupt handler keeps a sender for as long as the process
        // lives, so the channel cannot close while this loop waits.
        let Ok(event) = receiver.recv() else {
            break;
        };
        match event {
            Event::Sample(sample) => statistics.record(&sample),
            Event::Note { endpoint, text } => {
                eprintln!("{}: {text}", endpoints[endpoint.0].label());
            }
            // The notes already say in words what happened to a connection.
            Event::Link { .. } => {}
            Event::Finished { .. } => running_threads -= 1,
            Event::Interrupted => break,
        }
    }
}

/// Why a run could not be started.
#[derive(Debug)]
pub enum RunError {
    /// A target on the command line could not be resolved.
    Resolve(ResolveError),
    /// The handler for Ctrl-C could not be installed.
    InterruptHandler(ctrlc::Error),
    /// A probing thread could not be started.
    Start(StartError),
}

impl fmt::Display for RunError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            RunError::Resolve(error) => write!(formatter, "{error}"),
            RunError::InterruptHandler(error) => {
                write!(formatter, "cannot install the handler for Ctrl-C: {error}")
            }
            RunError::Start(error) => write!(formatter, "{error}"),
        }
    }
}

impl Error for RunError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            RunError::Resolve(error) => Some(error),
            RunError::InterruptHandler(error) => Some(error),
            RunError::Start(error) => Some(error),
        }
    }
}

impl From<ResolveError> for RunError {
    fn from(error: ResolveError) -> Self {
        RunError::Resolve(error)
    }
}

impl From<StartError> for RunError {
    fn from(error: StartError) -> Self {
        RunError::Start(error)
    }
}
