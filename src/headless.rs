//! The mode that shows nothing while the run lasts and prints a summary at
//! its end.
//!
//! The main thread starts the probing threads, then does nothing but take in
//! their samples and add each one to the statistics. It prints the summary
//! once every thread has finished or the user interrupts the run.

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
    let mut started = run::start(options)?;
    let mut statistics = RunStatistics::new(started.endpoints.len(), options.timeout);
    while let Some(sample) = started.next_sample() {
        statistics.record(&sample);
    }

    let summary = Summary {
        endpoints: &started.endpoints,
        statistics: &statistics,
        deepest_probe: options.deepest_probe(),
        interval: options.interval,
        timeout: options.timeout,
    };
    print!("{summary}");
    Ok(())
}
