//! The mode without a terminal UI: probe, then print a summary.
//!
//! This is where the threads meet. The main thread starts one prober per
//! endpoint, then does nothing but receive their events, add each sample to
//! the statistics, and print the summary once every prober has finished or
//! the user interrupts the run.

use std::error::Error;
use std::fmt;
use std::io;
use std::sync::mpsc;
use std::sync::mpsc::{Receiver, Sender};
use std::thread;
use std::time::Instant;

use crate::endpoint;
use crate::endpoint::{Endpoint, ResolveError};
use crate::event::Event;
use crate::options::Options;
use crate::output::Summary;
use crate::prober;
use crate::prober::ProberSettings;
use crate::statistics::RunStatistics;

/// Probes every target named in `options`, then prints the summary to
/// standard output. Notes about single endpoints go to standard error while
/// the run is in progress.
///
/// # Errors
///
/// Returns a [`RunError`] if a target cannot be resolved, if a thread or the
/// interrupt handler cannot be set up, or if an endpoint cannot be probed at
/// all.
pub fn run(options: &Options) -> Result<(), RunError> {
    let endpoints = endpoint::resolve_targets(&options.targets)?;
    let (sender, receiver) = mpsc::channel::<Event>();
    install_interrupt_handler(sender.clone())?;
    start_probers(&endpoints, options, &sender)?;

    let mut statistics = RunStatistics::new(endpoints.len(), options.timeout);
    collect_events(&receiver, &endpoints, &mut statistics)?;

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

fn start_probers(
    endpoints: &[Endpoint],
    options: &Options,
    sender: &Sender<Event>,
) -> Result<(), RunError> {
    let start = Instant::now();
    for endpoint in endpoints {
        let settings = ProberSettings {
            endpoint: endpoint.id,
            address: endpoint.socket_address(options.port),
            start,
            interval: options.interval,
            timeout: options.timeout,
            count: options.count,
        };
        let events = sender.clone();
        thread::Builder::new()
            .name(format!("prober {}", endpoint.ip()))
            .spawn(move || prober::run(&settings, &events))
            .map_err(RunError::ThreadStart)?;
    }
    Ok(())
}

/// Receives events until every prober has finished or the user interrupts.
fn collect_events(
    receiver: &Receiver<Event>,
    endpoints: &[Endpoint],
    statistics: &mut RunStatistics,
) -> Result<(), RunError> {
    let mut running_probers = endpoints.len();
    while running_probers > 0 {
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
            Event::Fatal { endpoint, message } => {
                return Err(RunError::Endpoint {
                    label: endpoints[endpoint.0].label(),
                    message,
                });
            }
            Event::Finished { .. } => running_probers -= 1,
            Event::Interrupted => break,
        }
    }
    Ok(())
}

/// Why a run could not be completed.
#[derive(Debug)]
pub enum RunError {
    /// A target on the command line could not be resolved.
    Resolve(ResolveError),
    /// The handler for Ctrl-C could not be installed.
    InterruptHandler(ctrlc::Error),
    /// The operating system refused to start a thread.
    ThreadStart(io::Error),
    /// An endpoint cannot be probed.
    Endpoint {
        /// The endpoint's label, as shown to the user.
        label: String,
        /// What is wrong and what to do about it.
        message: String,
    },
}

impl fmt::Display for RunError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            RunError::Resolve(error) => write!(formatter, "{error}"),
            RunError::InterruptHandler(error) => {
                write!(formatter, "cannot install the handler for Ctrl-C: {error}")
            }
            RunError::ThreadStart(error) => write!(
                formatter,
                "cannot start a probing thread: {error}; try fewer targets, or raise the \
                 process limit with 'ulimit -u'"
            ),
            RunError::Endpoint { label, message } => write!(formatter, "{label}: {message}"),
        }
    }
}

impl Error for RunError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            RunError::Resolve(error) => Some(error),
            RunError::InterruptHandler(error) => Some(error),
            RunError::ThreadStart(error) => Some(error),
            RunError::Endpoint { .. } => None,
        }
    }
}

impl From<ResolveError> for RunError {
    fn from(error: ResolveError) -> Self {
        RunError::Resolve(error)
    }
}
