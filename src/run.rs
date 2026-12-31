//! Starting a run: what every way of showing one has in common.
//!
//! The terminal UI, the headless summary and the JSON lines all resolve the
//! targets, start the probing threads and then receive events until the run
//! is over. They differ only in what they do with the events, so the common
//! beginning lives here.

use std::error::Error;
use std::fmt;
use std::io;
use std::panic;
use std::process;
use std::sync::mpsc;
use std::sync::mpsc::{Receiver, Sender};
use std::time::Instant;

use crate::connection::SourcePort;
use crate::endpoint;
use crate::endpoint::{Endpoint, ResolveError};
use crate::event::Event;
use crate::identity;
use crate::identity::IdentityError;
use crate::mount::ExportPath;
use crate::options::Options;
use crate::portmap;
use crate::probing;
use crate::probing::{EndpointTimetables, ProbePlan, StartError};
use crate::root_handle::{ExportSettings, MountPort};
use crate::sample::Sample;

/// The exit status of a Rust program that panics. The panic hook ends the
/// process itself and keeps this status.
const PANIC_EXIT_STATUS: i32 = 101;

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
    /// When the probes of each endpoint are due, in the order of
    /// `endpoints`.
    pub timetables: Vec<EndpointTimetables>,
    /// Number of probing threads that have not said that they are finished.
    /// With `--count`, each of them sends one [`Event::Finished`] when it
    /// is done.
    running_threads: usize,
}

impl Run {
    /// Waits for the next sample and returns it. Returns `None` once the run
    /// is over: every probing thread has finished, as happens with
    /// `--count`, or the user has interrupted the run.
    ///
    /// The modes without a display take the run in through this. A note
    /// about an endpoint that arrives on the way is printed to standard
    /// error.
    pub fn next_sample(&mut self) -> Option<Sample> {
        while self.running_threads > 0 {
            // The interrupt handler keeps a sender for as long as the
            // process lives, so the channel cannot close while this waits.
            let Ok(event) = self.events.recv() else {
                break;
            };
            match event {
                Event::Sample(sample) => return Some(sample),
                Event::Note { endpoint, text } => {
                    eprintln!("{}: {text}", self.endpoints[endpoint.0].label());
                }
                // The notes already say in words what happened to a
                // connection.
                Event::Link { .. } => {}
                Event::Finished { .. } => self.running_threads -= 1,
                Event::Interrupted => break,
            }
        }
        // The run stays over, also if this is called again.
        self.running_threads = 0;
        None
    }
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
    end_the_process_on_panic();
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
        timetables: started.timetables,
        running_threads: started.thread_count,
    })
}

/// Makes a panic in any thread end the whole process, after its message has
/// been printed.
///
/// A panic is a bug, and by default it ends only the thread it happens in.
/// A run that has lost a probing thread would go on without ever hearing
/// from it again: the summary would wait for ever for the thread to say
/// that it is finished, and the live display would show an endpoint that
/// nothing probes any more. Ending at once, with the message, is the
/// honest outcome.
fn end_the_process_on_panic() {
    let print_panic_message = panic::take_hook();
    panic::set_hook(Box::new(move |panic_info| {
        print_panic_message(panic_info);
        process::exit(PANIC_EXIT_STATUS);
    }));
}

/// Turns the command-line options into the plan for the probing threads.
fn probe_plan(options: &Options) -> Result<ProbePlan, RunError> {
    let source_port = if options.reserved_port {
        SourcePort::Reserved
    } else {
        SourcePort::Ephemeral
    };
    let export = match &options.export {
        Some(path) => Some(export_settings(path, options.mount_port, source_port)?),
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

/// Returns what the probing threads need in order to ask a server for the
/// root handle of the export at `path`, and to send GETATTR probes for it.
///
/// `mount_port` is the value of `--mount-port`, or `None` if the option was
/// not given.
fn export_settings(
    path: &ExportPath,
    mount_port: Option<u16>,
    source_port: SourcePort,
) -> Result<ExportSettings, RunError> {
    let mount_port = match mount_port {
        Some(port) => MountPort::Fixed(port),
        None => MountPort::AskPortMapper {
            port: portmap::PORT,
        },
    };
    // NULL probes carry no credential, so the identity of this process is
    // only looked up for a run that names an export.
    let credential = identity::current_credential()?;
    Ok(ExportSettings {
        path: path.clone(),
        mount_port,
        credential,
        source_port,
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
