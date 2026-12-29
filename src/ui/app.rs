//! The state of the live display, and how events and keys change it.
//!
//! The main thread owns one [`App`]. It feeds it every event from the
//! probing threads and every key the user presses, and asks it for a
//! [`Screen`] to draw. Nothing here touches the terminal or reads the clock:
//! the caller passes the time in, so every behavior can be tested.

use std::time::{Duration, Instant};

use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};

use crate::endpoint::Endpoint;
use crate::event::{Event, LinkState};
use crate::history;
use crate::history::{History, WINDOW_SECONDS};
use crate::sample::ProbeKind;
use crate::statistics::RunStatistics;
use crate::ui::screen::{EndpointView, Screen};

/// How long a note about an endpoint stays on screen. A note about an
/// endpoint that is down stays for as long as it is down.
const NOTE_DISPLAY_TIME: Duration = Duration::from_secs(10);

/// What the probing threads last said about one endpoint, in words.
#[derive(Debug, Clone)]
struct Note {
    text: String,
    received_at: Instant,
}

/// Everything the display knows about one endpoint.
#[derive(Debug, Clone)]
struct EndpointState {
    label: String,
    address: String,
    history: History,
    link: Option<LinkState>,
    note: Option<Note>,
}

/// The state of the live display.
#[derive(Debug, Clone)]
pub struct App {
    endpoints: Vec<EndpointState>,
    /// The statistics of the whole run, for the summary printed at the end.
    statistics: RunStatistics,
    /// The moment from which the probes' scheduled times are counted.
    start: Instant,
    has_metadata_layer: bool,
    quit_requested: bool,
}

impl App {
    /// Creates the state for a run that probes `endpoints` and counts time
    /// from `start`.
    ///
    /// `deepest_probe` is GETATTR if the run probes an export and NULL
    /// otherwise. `timeout` is the time after which a probe counts as lost.
    pub fn new(
        endpoints: &[Endpoint],
        start: Instant,
        deepest_probe: ProbeKind,
        timeout: Duration,
    ) -> Self {
        let mut states = Vec::with_capacity(endpoints.len());
        for endpoint in endpoints {
            states.push(EndpointState {
                label: endpoint.label(),
                address: endpoint.ip().to_string(),
                history: History::new(deepest_probe),
                link: None,
                note: None,
            });
        }
        Self {
            endpoints: states,
            statistics: RunStatistics::new(endpoints.len(), timeout),
            start,
            has_metadata_layer: deepest_probe == ProbeKind::Getattr,
            quit_requested: false,
        }
    }

    /// Takes in one event from the probing threads, received at `now`.
    ///
    /// # Panics
    ///
    /// Panics if the event names an endpoint that this state was not created
    /// with. Probing threads are started from the same endpoint list, so
    /// that would be a bug.
    pub fn handle_event(&mut self, event: Event, now: Instant) {
        match event {
            Event::Sample(sample) => {
                self.statistics.record(&sample);
                self.endpoints[sample.endpoint.0].history.record(&sample);
            }
            Event::Link { endpoint, state } => {
                self.endpoints[endpoint.0].link = Some(state);
            }
            Event::Note { endpoint, text } => {
                self.endpoints[endpoint.0].note = Some(Note {
                    text,
                    received_at: now,
                });
            }
            // The live display runs until the user ends it, so its probing
            // threads never finish.
            Event::Finished { .. } => {}
            Event::Interrupted => self.quit_requested = true,
        }
    }

    /// Reacts to a key.
    pub fn handle_key(&mut self, key: KeyEvent) {
        if key.kind != KeyEventKind::Press {
            return;
        }
        // The terminal is in raw mode, so Ctrl-C arrives as a key and not
        // as a signal.
        let is_ctrl_c =
            key.code == KeyCode::Char('c') && key.modifiers.contains(KeyModifiers::CONTROL);
        if key.code == KeyCode::Char('q') || is_ctrl_c {
            self.quit_requested = true;
        }
    }

    /// Returns true once the user has asked to leave the display.
    pub fn should_quit(&self) -> bool {
        self.quit_requested
    }

    /// Forgets the samples of seconds that have left the window by `now`.
    pub fn discard_old_seconds(&mut self, now: Instant) {
        let oldest_shown = self.newest_second(now).saturating_sub(WINDOW_SECONDS - 1);
        for endpoint in &mut self.endpoints {
            endpoint.history.discard_before(oldest_shown);
        }
    }

    /// Returns what the display shows at `now`.
    pub fn screen(&self, now: Instant) -> Screen<'_> {
        let mut views = Vec::with_capacity(self.endpoints.len());
        for endpoint in &self.endpoints {
            views.push(EndpointView {
                label: &endpoint.label,
                address: &endpoint.address,
                link: endpoint.link,
                note: note_to_show(endpoint, now),
                history: &endpoint.history,
            });
        }
        Screen {
            endpoints: views,
            newest_second: self.newest_second(now),
            has_metadata_layer: self.has_metadata_layer,
        }
    }

    /// Returns the statistics of the whole run so far.
    pub fn statistics(&self) -> &RunStatistics {
        &self.statistics
    }

    /// Returns the number of the second that is in progress at `now`.
    fn newest_second(&self, now: Instant) -> u64 {
        history::second_of(now.saturating_duration_since(self.start))
    }
}

/// Returns the endpoint's note if it should be on screen at `now`.
fn note_to_show(endpoint: &EndpointState, now: Instant) -> Option<&str> {
    let note = endpoint.note.as_ref()?;
    let is_down = endpoint.link == Some(LinkState::Down);
    let is_recent = now.saturating_duration_since(note.received_at) < NOTE_DISPLAY_TIME;
    if is_down || is_recent {
        Some(&note.text)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::endpoint;
    use crate::endpoint::EndpointId;
    use crate::sample::{ProbeOutcome, Sample};

    const TIMEOUT: Duration = Duration::from_secs(2);

    /// Creates the state for a run with two endpoints that started at the
    /// returned instant.
    fn app() -> (App, Instant) {
        let targets = ["127.0.0.1".to_string(), "127.0.0.2".to_string()];
        let endpoints = endpoint::resolve_targets(&targets).unwrap();
        let start = Instant::now();
        let app = App::new(&endpoints, start, ProbeKind::Getattr, TIMEOUT);
        (app, start)
    }

    fn sample(endpoint: usize, kind: ProbeKind, scheduled_ms: u64, micros: u64) -> Event {
        Event::Sample(Sample {
            endpoint: EndpointId(endpoint),
            kind,
            scheduled_at: Duration::from_millis(scheduled_ms),
            sent_late: false,
            outcome: ProbeOutcome::Answered {
                latency: Duration::from_micros(micros),
            },
        })
    }

    fn key(code: KeyCode, modifiers: KeyModifiers) -> KeyEvent {
        KeyEvent::new(code, modifiers)
    }

    #[test]
    fn a_new_display_shows_every_endpoint_and_knows_nothing_yet() {
        let (app, start) = app();
        let screen = app.screen(start);
        assert_eq!(screen.endpoints.len(), 2);
        assert_eq!(screen.endpoints[0].label, "127.0.0.1");
        assert_eq!(screen.endpoints[1].address, "127.0.0.2");
        assert_eq!(screen.endpoints[0].link, None);
        assert_eq!(screen.endpoints[0].note, None);
        assert_eq!(screen.newest_second, 0);
        assert!(screen.has_metadata_layer);
        assert!(!app.should_quit());
    }

    #[test]
    fn without_an_export_there_is_no_metadata_layer() {
        let targets = ["127.0.0.1".to_string()];
        let endpoints = endpoint::resolve_targets(&targets).unwrap();
        let app = App::new(&endpoints, Instant::now(), ProbeKind::Null, TIMEOUT);
        assert!(!app.screen(Instant::now()).has_metadata_layer);
    }

    #[test]
    fn a_sample_goes_to_its_endpoint_and_to_the_statistics_of_the_run() {
        let (mut app, start) = app();
        app.handle_event(sample(1, ProbeKind::Getattr, 2500, 700), start);

        let screen = app.screen(start + Duration::from_millis(2600));
        assert_eq!(screen.newest_second, 2);
        let columns = screen.endpoints[1].history.columns(2..=2);
        assert_eq!(columns[0].height(), Duration::from_micros(700));
        assert!(screen.endpoints[0].history.columns(2..=2)[0].is_blank());

        let statistics = app.statistics().endpoint(EndpointId(1));
        assert_eq!(statistics.probe(ProbeKind::Getattr).answered(), 1);
    }

    #[test]
    fn the_newest_second_follows_the_clock_and_not_the_samples() {
        // An endpoint that answers nothing still moves through time.
        let (app, start) = app();
        assert_eq!(
            app.screen(start + Duration::from_millis(999)).newest_second,
            0
        );
        assert_eq!(
            app.screen(start + Duration::from_secs(75)).newest_second,
            75
        );
    }

    #[test]
    fn link_events_set_the_state_of_their_endpoint() {
        let (mut app, start) = app();
        app.handle_event(
            Event::Link {
                endpoint: EndpointId(0),
                state: LinkState::Up,
            },
            start,
        );
        app.handle_event(
            Event::Link {
                endpoint: EndpointId(1),
                state: LinkState::Down,
            },
            start,
        );
        let screen = app.screen(start);
        assert_eq!(screen.endpoints[0].link, Some(LinkState::Up));
        assert_eq!(screen.endpoints[1].link, Some(LinkState::Down));
    }

    #[test]
    fn a_note_is_shown_for_a_while_and_then_makes_room_for_the_figures() {
        let (mut app, start) = app();
        app.handle_event(
            Event::Link {
                endpoint: EndpointId(0),
                state: LinkState::Up,
            },
            start,
        );
        app.handle_event(
            Event::Note {
                endpoint: EndpointId(0),
                text: "connected again".to_string(),
            },
            start,
        );
        let soon = app.screen(start + Duration::from_secs(9));
        assert_eq!(soon.endpoints[0].note, Some("connected again"));
        assert_eq!(soon.endpoints[1].note, None);
        let later = app.screen(start + Duration::from_secs(10));
        assert_eq!(later.endpoints[0].note, None);
    }

    #[test]
    fn the_note_of_an_endpoint_that_is_down_stays() {
        let (mut app, start) = app();
        app.handle_event(
            Event::Link {
                endpoint: EndpointId(0),
                state: LinkState::Down,
            },
            start,
        );
        app.handle_event(
            Event::Note {
                endpoint: EndpointId(0),
                text: "cannot connect: timed out".to_string(),
            },
            start,
        );
        let much_later = app.screen(start + Duration::from_secs(600));
        assert_eq!(
            much_later.endpoints[0].note,
            Some("cannot connect: timed out")
        );
    }

    #[test]
    fn seconds_that_left_the_window_are_discarded() {
        let (mut app, start) = app();
        app.handle_event(sample(0, ProbeKind::Getattr, 500, 700), start);
        app.handle_event(sample(0, ProbeKind::Getattr, 30_500, 700), start);

        // At second 60 the window is the seconds 1 to 60.
        app.discard_old_seconds(start + Duration::from_secs(60));
        let screen = app.screen(start + Duration::from_secs(60));
        let columns = screen.endpoints[0].history.columns(0..=30);
        assert!(columns[0].is_blank());
        assert!(!columns[30].is_blank());
        // The summary of the run still has both samples.
        let statistics = app.statistics().endpoint(EndpointId(0));
        assert_eq!(statistics.probe(ProbeKind::Getattr).answered(), 2);
    }

    #[test]
    fn q_and_ctrl_c_leave_the_display() {
        let (mut app, _) = app();
        app.handle_key(key(KeyCode::Char('x'), KeyModifiers::NONE));
        app.handle_key(key(KeyCode::Char('c'), KeyModifiers::NONE));
        assert!(!app.should_quit());
        app.handle_key(key(KeyCode::Char('q'), KeyModifiers::NONE));
        assert!(app.should_quit());

        let (mut app, _) = self::app();
        app.handle_key(key(KeyCode::Char('c'), KeyModifiers::CONTROL));
        assert!(app.should_quit());
    }

    #[test]
    fn a_key_that_is_released_does_nothing() {
        let (mut app, _) = app();
        let mut release = key(KeyCode::Char('q'), KeyModifiers::NONE);
        release.kind = KeyEventKind::Release;
        app.handle_key(release);
        assert!(!app.should_quit());
    }

    #[test]
    fn an_interrupt_from_outside_leaves_the_display() {
        let (mut app, start) = app();
        app.handle_event(Event::Interrupted, start);
        assert!(app.should_quit());
    }
}
