//! Starting a run: what every way of showing one has in common.
//!
//! The terminal UI, the headless summary and the JSON lines all resolve the
//! targets, start the probing threads and then receive events until the run
//! is over. They differ only in what they do with the events, so the common
//! beginning lives here.

use std::error::Error;
use std::fmt;
use std::io;
use std::sync::mpsc;
use std::sync::mpsc::{Receiver, Sender};
use std::time::Instant;

use crate::connection::SourcePort;
use crate::endpoint;
use crate::endpoint::{Endpoint, ResolveError};
use crate::event::Event;
use crate::identity;
use crate::identity::IdentityError;
use crate::options::Options;
use crate::portmap;
use crate::probing;
use crate::probing::{EndpointTimetables, ProbePlan, StartError};
use crate::root_handle::{ExportSettings, MountPort};

/// A run whose probing threads have been started.
#[derive(Debug)]
pub struct Run {
    /// Every endpoint that is probed, in the order to show them.
    pub endpoints: Vec<Endpoint>,
    /// Where the probing threads report. The main thread is the only
    /// receiver, and it owns all state built from these events.
    pub events: Receiver<Event>,
    /// The moment from which every probe's scheduled time is counted.
    pub start: Instant,
    /// Number of probing threads. With `--count`, each of them sends one
    /// [`Event::Finished`] when it is done.
    pub thread_count: usize,
    /// When the probes of each endpoint are due, in the order of
    /// `endpoints`.
    pub timetables: Vec<EndpointTimetables>,
}

/// Resolves the targets named in `options` and starts probing them.
///
/// # Errors
///
/// Returns a [`RunError`] if a target cannot be resolved, if a server in
/// reach refuses the export, or if something the run needs from this machine
/// cannot be had.
pub fn start(options: &Options) -> Result<Run, RunError> {
    let endpoints = endpoint::resolve_targets(&options.targets)?;
    let plan = probe_plan(options)?;
    let (sender, events) = mpsc::channel::<Event>();
    let started = probing::start(&endpoints, &plan, &sender)?;
    // The handler is installed only now. Until the probes run there is
    // nothing to summarize, so Ctrl-C during the setup simply ends the
    // program.
    install_interrupt_handler(sender)?;
    Ok(Run {
        endpoints,
        events,
        start: started.start,
        thread_count: started.thread_count,
        timetables: started.timetables,
    })
}

/// Turns the command-line options into the plan for the probing threads.
fn probe_plan(options: &Options) -> Result<ProbePlan, RunError> {
    let source_port = if options.reserved_port {
        SourcePort::Reserved
    } else {
        SourcePort::Ephemeral
    };
    let export = match &options.export {
        Some(path) => Some(ExportSettings {
            path: path.clone(),
            mount_port: match options.mount_port {
                Some(port) => MountPort::Fixed(port),
                None => MountPort::AskPortMapper {
                    port: portmap::PORT,
                },
            },
            // NULL probes carry no credential, so the identity of this
            // process is only looked up when an export is named.
            credential: identity::current_credential()?,
            source_port,
        }),
        None => None,
    };
    Ok(ProbePlan {
        port: options.port,
        interval: options.interval,
        timeout: options.timeout,
        count: options.count,
        source_port,
        export,
    })
}

/// Makes Ctrl-C and a termination signal end the run in an orderly way, with
/// the terminal restored and a summary printed, instead of killing the
/// process.
fn install_interrupt_handler(sender: Sender<Event>) -> Result<(), RunError> {
    ctrlc::set_handler(move || {
        // If the main thread is already gone, the process is exiting anyway.
        let _ = sender.send(Event::Interrupted);
    })
    .map_err(RunError::InterruptHandler)
}

/// Why a run could not be started or carried through.
#[derive(Debug)]
pub enum RunError {
    /// A target on the command line could not be resolved.
    Resolve(ResolveError),
    /// The user and group of this process could not be determined.
    Identity(IdentityError),
    /// The handler for Ctrl-C could not be installed.
    InterruptHandler(ctrlc::Error),
    /// A probing thread could not be started.
    Start(StartError),
    /// The terminal could not be prepared for the UI, or drawing to it
    /// failed.
    Terminal(io::Error),
    /// The JSON lines could not be written to standard output.
    Output(io::Error),
}

impl fmt::Display for RunError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            RunError::Resolve(error) => write!(formatter, "{error}"),
            RunError::Identity(error) => write!(formatter, "{error}"),
            RunError::InterruptHandler(error) => {
                write!(formatter, "cannot install the handler for Ctrl-C: {error}")
            }
            RunError::Start(error) => write!(formatter, "{error}"),
            RunError::Terminal(error) => write!(
                formatter,
                "cannot draw to the terminal: {error}. Use --count for a summary without the \
                 live display"
            ),
            RunError::Output(error) => {
                write!(formatter, "cannot write to standard output: {error}")
            }
        }
    }
}

impl Error for RunError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            RunError::Resolve(error) => Some(error),
            RunError::Identity(error) => Some(error),
            RunError::InterruptHandler(error) => Some(error),
            RunError::Start(error) => Some(error),
            RunError::Terminal(error) => Some(error),
            RunError::Output(error) => Some(error),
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

impl From<IdentityError> for RunError {
    fn from(error: IdentityError) -> Self {
        RunError::Identity(error)
    }
}
