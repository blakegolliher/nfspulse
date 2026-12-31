//! The mode without a terminal UI: probe, then print a summary.
//!
//! The main thread starts the probing threads, then does nothing but receive
//! their events, add each sample to the statistics, and print the summary
//! once every thread has finished or the user interrupts the run.

use std::sync::mpsc::Receiver;

use crate::endpoint::Endpoint;
use crate::event::Event;
use crate::options::Options;
use crate::output::Summary;
use crate::run;
use crate::run::RunError;
use crate::statistics::RunStatistics;

/// Probes every target named in `options`, then prints the summary to
/// standard output. Notes about single endpoints go to standard error while
/// the run is in progress.
///
/// # Errors
///
/// Returns a [`RunError`] if the run cannot be started. See [`run::start`].
pub fn run(options: &Options) -> Result<(), RunError> {
    let run = run::start(options)?;
    let mut statistics = RunStatistics::new(run.endpoints.len(), options.timeout);
    collect_events(
        &run.events,
        &run.endpoints,
        run.thread_count,
        &mut statistics,
    );

    let summary = Summary {
        endpoints: &run.endpoints,
        statistics: &statistics,
        deepest_probe: options.deepest_probe(),
        interval: options.interval,
        timeout: options.timeout,
    };
    print!("{summary}");
    Ok(())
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
