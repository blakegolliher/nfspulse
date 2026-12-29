//! The live display on the real terminal.
//!
//! This is the only part of the UI that touches the terminal and the clock.
//! It puts the terminal into the state the display needs, runs the loop
//! that receives events, reads keys and redraws, and puts the terminal back
//! however the loop ends.
//!
//! The probing threads never wait for this loop. They report through a
//! channel without a limit, so sending never blocks, and they take their
//! times themselves. A slow terminal delays the picture and nothing else.

use std::io;
use std::io::Stdout;
use std::panic;
use std::process;
use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};

use ratatui::Terminal;
use ratatui::backend::CrosstermBackend;
use ratatui::crossterm::cursor::{Hide, Show};
use ratatui::crossterm::event;
use ratatui::crossterm::terminal;
use ratatui::crossterm::terminal::{EnterAlternateScreen, LeaveAlternateScreen};

use crate::event::Event;
use crate::options::Options;
use crate::output::Summary;
use crate::run;
use crate::run::RunError;
use crate::sample::ProbeKind;
use crate::ui::app::App;
use crate::ui::screen;
use crate::ui::theme::{ColorMode, Theme};

/// Shortest time between two redraws. Ten pictures a second are plenty for
/// a graph that gains a column once a second, and cost the terminal little.
const FRAME_INTERVAL: Duration = Duration::from_millis(100);

/// The exit status of a Rust program that panics, kept when the panic hook
/// ends the process itself.
const PANIC_EXIT_STATUS: i32 = 101;

/// Probes every target named in `options` and shows the results live until
/// the user quits. Then prints the summary of the run to standard output.
///
/// # Errors
///
/// Returns a [`RunError`] if the run cannot be started, or if the terminal
/// cannot be drawn on. The terminal is restored in either case.
pub fn run(options: &Options) -> Result<(), RunError> {
    let run = run::start(options)?;
    let deepest_probe = match options.export {
        Some(_) => ProbeKind::Getattr,
        None => ProbeKind::Null,
    };
    let mut app = App::new(&run.endpoints, run.start, deepest_probe, options.timeout);
    let theme = Theme::new(ColorMode::from_environment());

    let mut session = TerminalSession::try_new().map_err(RunError::Terminal)?;
    let outcome = show_until_quit(&mut session, &mut app, &run.events, &theme);
    // The terminal must be back to normal before anything else is printed.
    drop(session);
    outcome.map_err(RunError::Terminal)?;

    let summary = Summary {
        endpoints: &run.endpoints,
        statistics: app.statistics(),
        interval: options.interval,
        timeout: options.timeout,
    };
    print!("{summary}");
    Ok(())
}

/// The terminal while the display is on it: in raw mode, on the alternate
/// screen, with the cursor hidden. Dropping the session undoes all three.
struct TerminalSession {
    terminal: Terminal<CrosstermBackend<Stdout>>,
}

impl TerminalSession {
    fn try_new() -> io::Result<Self> {
        use ratatui::crossterm::ExecutableCommand;

        restore_terminal_on_panic();
        terminal::enable_raw_mode()?;
        // From here on the terminal is changed. If a later step fails, the
        // caller gets the error, and the terminal must be put back first.
        let prepared = io::stdout()
            .execute(EnterAlternateScreen)
            .and_then(|stdout| stdout.execute(Hide))
            .and_then(|_| Terminal::new(CrosstermBackend::new(io::stdout())));
        match prepared {
            Ok(terminal) => Ok(Self { terminal }),
            Err(error) => {
                restore_terminal();
                Err(error)
            }
        }
    }
}

impl Drop for TerminalSession {
    fn drop(&mut self) {
        restore_terminal();
    }
}

/// Puts the terminal back as it was before the display: the normal screen,
/// a visible cursor, and no raw mode.
///
/// Errors are ignored. This runs when the program is on its way out, often
/// because of an earlier error, and there is nothing left to do about a
/// terminal that cannot be written to.
fn restore_terminal() {
    use ratatui::crossterm::ExecutableCommand;

    let _ = io::stdout().execute(LeaveAlternateScreen);
    let _ = io::stdout().execute(Show);
    let _ = terminal::disable_raw_mode();
}

/// Makes a panic in any thread restore the terminal, print its message and
/// end the process.
///
/// Without this, the message of a panic would be written onto the alternate
/// screen and vanish with it, and the shell would be left in raw mode. The
/// process must end even if the panic is in a probing thread: the display
/// would otherwise go on drawing over the restored terminal, showing an
/// endpoint whose prober no longer exists.
fn restore_terminal_on_panic() {
    let print_panic_message = panic::take_hook();
    panic::set_hook(Box::new(move |panic_info| {
        restore_terminal();
        print_panic_message(panic_info);
        process::exit(PANIC_EXIT_STATUS);
    }));
}

/// Runs the display until the user quits.
fn show_until_quit(
    session: &mut TerminalSession,
    app: &mut App,
    events: &Receiver<Event>,
    theme: &Theme,
) -> io::Result<()> {
    while !app.should_quit() {
        let frame_start = Instant::now();
        receive_events(app, events, frame_start);
        let size = session.terminal.size()?;
        app.tick(frame_start, size.width, size.height);
        let screen = app.screen(frame_start);
        session.terminal.draw(|frame| {
            screen::render(frame.area(), frame.buffer_mut(), &screen, theme);
        })?;
        handle_keys_until(frame_start + FRAME_INTERVAL, app)?;
    }
    Ok(())
}

/// Takes in every event that has arrived, without waiting for more.
fn receive_events(app: &mut App, events: &Receiver<Event>, now: Instant) {
    while let Ok(event) = events.try_recv() {
        app.handle_event(event, now);
    }
}

/// Waits until `deadline`, reacting to keys as they are pressed.
///
/// A change of the terminal's size also ends a wait in `poll`. Nothing needs
/// to be done about it here: the next redraw uses the new size.
fn handle_keys_until(deadline: Instant, app: &mut App) -> io::Result<()> {
    while !app.should_quit() {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if !event::poll(remaining)? {
            return Ok(());
        }
        if let event::Event::Key(key) = event::read()? {
            app.handle_key(key);
        }
    }
    Ok(())
}
