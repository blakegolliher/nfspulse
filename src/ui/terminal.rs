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
use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};

use ratatui::Terminal;
use ratatui::backend::CrosstermBackend;
use ratatui::crossterm;
use ratatui::crossterm::cursor::{Hide, Show};
use ratatui::crossterm::terminal::{EnterAlternateScreen, LeaveAlternateScreen};

use crate::event::Event;
use crate::options::Options;
use crate::output::Summary;
use crate::run;
use crate::run::RunError;
use crate::ui::app::App;
use crate::ui::screen;
use crate::ui::theme::{ColorMode, Theme};

/// Shortest time between two redraws. Ten pictures a second are plenty for
/// a graph that gains a column once a second, and cost the terminal little.
const FRAME_INTERVAL: Duration = Duration::from_millis(100);

/// Probes every target named in `options` and shows the results live until
/// the user quits. Then prints the summary of the run to standard output.
///
/// # Errors
///
/// Returns a [`RunError`] if the run cannot be started, or if the terminal
/// cannot be drawn on. The terminal is restored in either case.
pub fn run(options: &Options) -> Result<(), RunError> {
    let started = run::start(options)?;
    let mut app = App::new(
        &started.endpoints,
        started.start,
        options.deepest_probe(),
        options.timeout,
    );
    let theme = Theme::new(ColorMode::from_environment());

    restore_terminal_on_panic();
    let mut session = TerminalSession::try_new().map_err(RunError::Terminal)?;
    let outcome = show_until_quit(&mut session, &mut app, &started.events, &theme);
    // The terminal must be back to normal before anything else is printed.
    drop(session);
    outcome.map_err(RunError::Terminal)?;

    let summary = Summary {
        endpoints: &started.endpoints,
        statistics: app.statistics(),
        deepest_probe: options.deepest_probe(),
        interval: options.interval,
        timeout: options.timeout,
    };
    print!("{summary}");
    Ok(())
}

/// Makes a panic in any thread restore the terminal before anything else
/// happens.
///
/// A panic ends the process, as [`run::start`] has arranged, and prints its
/// message first. Without this, the message would be written onto the
/// alternate screen and vanish with it, and the shell would be left in raw
/// mode.
///
/// This wraps the hook that is installed when it is called, so it must be
/// called after [`run::start`]. It is not undone when the display ends:
/// all the process does after that is print the summary.
fn restore_terminal_on_panic() {
    let print_message_and_end_the_process = panic::take_hook();
    panic::set_hook(Box::new(move |panic_info| {
        restore_terminal();
        print_message_and_end_the_process(panic_info);
    }));
}

/// The terminal while the display is on it: in raw mode, on the alternate
/// screen, with the cursor hidden. Dropping the session undoes all three.
struct TerminalSession {
    terminal: Terminal<CrosstermBackend<Stdout>>,
}

impl TerminalSession {
    /// Puts the terminal into the state the display needs.
    ///
    /// # Errors
    ///
    /// Returns the error of the step that failed. The terminal is then back
    /// as it was.
    fn try_new() -> io::Result<Self> {
        crossterm::terminal::enable_raw_mode()?;
        // From here on the terminal is changed. If a later step fails, the
        // caller gets the error, and the terminal must be put back first.
        match enter_alternate_screen() {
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

/// Switches to the alternate screen, hides the cursor, and returns the
/// terminal to draw on.
fn enter_alternate_screen() -> io::Result<Terminal<CrosstermBackend<Stdout>>> {
    use ratatui::crossterm::ExecutableCommand;

    io::stdout().execute(EnterAlternateScreen)?;
    io::stdout().execute(Hide)?;
    Terminal::new(CrosstermBackend::new(io::stdout()))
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
    let _ = crossterm::terminal::disable_raw_mode();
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
        if !crossterm::event::poll(remaining)? {
            return Ok(());
        }
        if let crossterm::event::Event::Key(key) = crossterm::event::read()? {
            app.handle_key(key);
        }
    }
    Ok(())
}
