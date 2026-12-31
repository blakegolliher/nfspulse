//! The state of the live display, and how events and keys change it.
//!
//! The main thread owns one [`App`]. It feeds it every event from the
//! probing threads and every key the user presses, and asks it for a
//! [`Screen`] to draw. Nothing here touches the terminal or reads the clock:
//! the caller passes the time and the size of the terminal in, so every
//! behavior can be tested.

use std::ops::Range;
use std::time::{Duration, Instant};

use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};

use crate::endpoint::{Endpoint, EndpointId};
use crate::event::{Event, LinkState};
use crate::history;
use crate::history::{Band, History, WINDOW_SECONDS};
use crate::sample::DeepestProbe;
use crate::slowness;
use crate::slowness::SLOW_SECONDS;
use crate::statistics::RunStatistics;
use crate::ui::help;
use crate::ui::order;
use crate::ui::order::SortOrder;
use crate::ui::scale::ScaleKind;
use crate::ui::screen;
use crate::ui::screen::{EndpointView, Focus, GraphKind, Layout, Screen};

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
    /// The layers that stand out from those of the other endpoints.
    slow_layers: Vec<Band>,
}

/// A step of the selection through the endpoints, in the order they are
/// shown in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Step {
    /// To the endpoint above.
    Up,
    /// To the endpoint below.
    Down,
    /// Up by as many endpoints as are in sight at once.
    PageUp,
    /// Down by as many endpoints as are in sight at once.
    PageDown,
    /// To the first endpoint.
    First,
    /// To the last endpoint.
    Last,
}

/// The state of the live display.
#[derive(Debug, Clone)]
pub struct App {
    /// The endpoints, in the order they were given in. The position of an
    /// endpoint here is its [`EndpointId`].
    endpoints: Vec<EndpointState>,
    /// The statistics of the whole run, for the summary printed at the end.
    statistics: RunStatistics,
    /// The moment from which the probes' scheduled times are counted.
    start: Instant,
    /// The time after which a probe counts as lost.
    timeout: Duration,
    deepest_probe: DeepestProbe,
    quit_requested: bool,

    /// The size of the terminal at the latest [`App::tick`].
    width: u16,
    height: u16,
    /// The endpoint the user selected. `None` until the user moves the
    /// selection or opens a view of one endpoint, which means the endpoint
    /// that is shown first. In a list that starts with the worst endpoint,
    /// the graph below it then shows the worst one without a key pressed.
    chosen_endpoint: Option<EndpointId>,
    focus: Focus,
    graph_kind: GraphKind,
    /// The first line of the help text in sight, if the help is open.
    help_first_line: Option<usize>,
    /// The order the user asked for with the sort key. `None` until then,
    /// which means the order that suits the layout.
    sort_choice: Option<SortOrder>,
    scale_kind: ScaleKind,
    /// The endpoints, worst first.
    worst_first: Vec<EndpointId>,
    /// The second in which `worst_first` and the slow layers were last
    /// worked out. Both are refreshed once a second and not for every
    /// frame, so that the list does not reshuffle ten times a second.
    refreshed_in: Option<u64>,
}

impl App {
    /// Creates the state for a run that probes `endpoints` and counts time
    /// from `start`.
    ///
    /// `timeout` is the time after which a probe counts as lost.
    pub fn new(
        endpoints: &[Endpoint],
        start: Instant,
        deepest_probe: DeepestProbe,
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
                slow_layers: Vec::new(),
            });
        }
        Self {
            endpoints: states,
            statistics: RunStatistics::new(endpoints.len(), timeout),
            start,
            timeout,
            deepest_probe,
            quit_requested: false,
            width: 0,
            height: 0,
            chosen_endpoint: None,
            focus: Focus::AllEndpoints,
            graph_kind: GraphKind::Layers,
            help_first_line: None,
            sort_choice: None,
            scale_kind: ScaleKind::Linear,
            worst_first: (0..endpoints.len()).map(EndpointId).collect(),
            refreshed_in: None,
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

    /// Brings the state up to date with the clock and with the size of the
    /// terminal. The caller does this before it asks for a [`Screen`].
    pub fn tick(&mut self, now: Instant, width: u16, height: u16) {
        self.width = width;
        self.height = height;
        self.clamp_help();

        let newest_second = self.newest_second(now);
        if self.refreshed_in != Some(newest_second) {
            self.refreshed_in = Some(newest_second);
            self.refresh_once_a_second(now);
        }
    }

    /// Keeps the help text from being scrolled past its end.
    ///
    /// This is done after every key, so that the next key scrolls from the
    /// line that is in sight, and at every tick, because the end moves when
    /// the terminal becomes taller.
    fn clamp_help(&mut self) {
        if let Some(first_line) = self.help_first_line {
            let height = screen::help_height(self.height);
            self.help_first_line = Some(help::clamp_first_line(
                first_line,
                help::line_count(),
                height,
            ));
        }
    }

    /// Does the work that is due once a second and not for every frame:
    /// works out the slow layers and the order from worst to best, and
    /// discards the seconds that nothing needs any more.
    fn refresh_once_a_second(&mut self, now: Instant) {
        let newest_second = self.newest_second(now);
        let first_unsettled_second = self.first_unsettled_second(now);
        self.refresh_slow_layers(first_unsettled_second);
        self.refresh_worst_first(newest_second);
        self.discard_unneeded_seconds(newest_second, first_unsettled_second);
    }

    /// Returns the number of the second that is in progress at `now`.
    fn newest_second(&self, now: Instant) -> u64 {
        history::second_of(now.saturating_duration_since(self.start))
    }

    /// Returns the number of the first second of the run that is not
    /// settled at `now`. A second is settled when it is over, and over for
    /// long enough that each of its probes has been answered or given up as
    /// lost. The settled seconds are those numbered below the result.
    fn first_unsettled_second(&self, now: Instant) -> u64 {
        let elapsed = now.saturating_duration_since(self.start);
        history::second_of(elapsed.saturating_sub(self.timeout))
    }

    /// Works out which layers of which endpoints are slow, from the latest
    /// settled seconds.
    ///
    /// A second that is not settled can still gain samples: the answers to
    /// its last probes may be on their way. An endpoint whose answers take
    /// more than a second has no median at all in the newest seconds, and
    /// judged by those it would never be called slow. The settled seconds
    /// do not change any more, at the price that the label follows the
    /// graph by the length of the timeout.
    fn refresh_slow_layers(&mut self, first_unsettled_second: u64) {
        let Some(judged_seconds) = Self::judged_seconds(first_unsettled_second) else {
            return;
        };
        let mut recent = Vec::with_capacity(self.endpoints.len());
        for endpoint in &self.endpoints {
            let mut layers = Vec::with_capacity(SLOW_SECONDS);
            for second in judged_seconds.clone() {
                layers.push(endpoint.history.layers_of(second));
            }
            recent.push(layers);
        }
        let slow = slowness::slow_layers(&recent);
        for (endpoint, slow_layers) in self.endpoints.iter_mut().zip(slow) {
            endpoint.slow_layers = slow_layers;
        }
    }

    /// Returns the seconds by which the slow layers are judged: the latest
    /// [`SLOW_SECONDS`] settled ones. Returns `None` as long as the run has
    /// fewer settled seconds than that.
    fn judged_seconds(first_unsettled_second: u64) -> Option<Range<u64>> {
        let oldest_judged = first_unsettled_second.checked_sub(SLOW_SECONDS as u64)?;
        Some(oldest_judged..first_unsettled_second)
    }

    /// Works out the order of the endpoints from worst to best, from the
    /// seconds that the graphs show.
    fn refresh_worst_first(&mut self, newest_second: u64) {
        let seconds = screen::visible_seconds(newest_second, self.width);
        let mut summaries = Vec::with_capacity(self.endpoints.len());
        for endpoint in &self.endpoints {
            summaries.push(endpoint.history.summarize(seconds.clone()));
        }
        self.worst_first = order::worst_first(&summaries);
    }

    /// Discards the seconds that nothing needs any more. The graphs need
    /// the last minute. The slow layers need the seconds they are judged
    /// by, which lie further back if the timeout is long.
    fn discard_unneeded_seconds(&mut self, newest_second: u64, first_unsettled_second: u64) {
        let Some(judged_seconds) = Self::judged_seconds(first_unsettled_second) else {
            // The first seconds to be judged are the first of the run, so
            // until they are settled every second is needed.
            return;
        };
        let oldest_shown = newest_second.saturating_sub(WINDOW_SECONDS - 1);
        let oldest_needed = oldest_shown.min(judged_seconds.start);
        for endpoint in &mut self.endpoints {
            endpoint.history.discard_before(oldest_needed);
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
            return;
        }
        if let Some(first_line) = self.help_first_line {
            self.handle_key_in_help(key.code, first_line);
            return;
        }
        match key.code {
            KeyCode::Char('?') => self.help_first_line = Some(0),
            KeyCode::Up | KeyCode::Char('k') => self.move_selection(Step::Up),
            KeyCode::Down | KeyCode::Char('j') => self.move_selection(Step::Down),
            KeyCode::PageUp => self.move_selection(Step::PageUp),
            KeyCode::PageDown => self.move_selection(Step::PageDown),
            KeyCode::Home => self.move_selection(Step::First),
            KeyCode::End => self.move_selection(Step::Last),
            KeyCode::Char('s') => {
                self.sort_choice = Some(self.sort_order().toggled());
            }
            code => match self.graph_kind {
                GraphKind::Layers => self.handle_key_at_layer_graphs(code),
                GraphKind::Heatmap => self.handle_key_at_heatmap(code),
            },
        }
    }

    /// Reacts to a key while the help is open, with `first_line` as the
    /// first line of its text in sight: the keys that move the selection
    /// elsewhere scroll the text, and the keys that mean "back" close it.
    fn handle_key_in_help(&mut self, code: KeyCode, first_line: usize) {
        let page = usize::from(screen::help_height(self.height)).max(1);
        self.help_first_line = match code {
            KeyCode::Char('?') | KeyCode::Esc | KeyCode::Enter => None,
            KeyCode::Up | KeyCode::Char('k') => Some(first_line.saturating_sub(1)),
            KeyCode::Down | KeyCode::Char('j') => Some(first_line + 1),
            KeyCode::PageUp => Some(first_line.saturating_sub(page)),
            KeyCode::PageDown => Some(first_line + page),
            KeyCode::Home => Some(0),
            // This is past the last line that can be the first in sight,
            // and `clamp_help` brings it back to that one.
            KeyCode::End => Some(help::line_count()),
            _ => Some(first_line),
        };
        self.clamp_help();
    }

    /// Reacts to the keys that only mean something while the layer graphs
    /// are shown.
    fn handle_key_at_layer_graphs(&mut self, code: KeyCode) {
        match code {
            KeyCode::Char('h') => {
                self.pin_selection();
                self.graph_kind = GraphKind::Heatmap;
            }
            KeyCode::Enter => match self.focus {
                Focus::AllEndpoints => {
                    self.pin_selection();
                    self.focus = Focus::SelectedEndpoint;
                }
                Focus::SelectedEndpoint => self.focus = Focus::AllEndpoints,
            },
            KeyCode::Esc => self.focus = Focus::AllEndpoints,
            KeyCode::Char('l') => {
                self.scale_kind = match self.scale_kind {
                    ScaleKind::Linear => ScaleKind::Logarithmic,
                    ScaleKind::Logarithmic => ScaleKind::Linear,
                };
            }
            _ => {}
        }
    }

    /// Reacts to the keys that only mean something while the heatmap is
    /// shown: those that lead back to what was shown before it.
    ///
    /// The key for the scale does nothing here. The heatmap is always
    /// logarithmic, and a key should not change what cannot be seen.
    fn handle_key_at_heatmap(&mut self, code: KeyCode) {
        if matches!(code, KeyCode::Char('h') | KeyCode::Enter | KeyCode::Esc) {
            self.graph_kind = GraphKind::Layers;
        }
    }

    /// Moves the selection by one step through the endpoints, in the order
    /// they are shown in. A step that would lead past either end stops at
    /// that end.
    fn move_selection(&mut self, step: Step) {
        let order = self.display_order();
        if order.is_empty() {
            return;
        }
        let position = self.selected_position(&order);
        let last = order.len() - 1;
        let page = self.page_length();
        let moved_to = match step {
            Step::Up => position.saturating_sub(1),
            Step::Down => (position + 1).min(last),
            Step::PageUp => position.saturating_sub(page),
            Step::PageDown => (position + page).min(last),
            Step::First => 0,
            Step::Last => last,
        };
        self.chosen_endpoint = Some(order[moved_to]);
    }

    /// Returns how many endpoints the selection moves by with a page key:
    /// as many as are in sight at once when all endpoints are shown.
    ///
    /// In the compact list these are the lines of the list. Where every
    /// endpoint has a panel, all are in sight, so a page leads to the first
    /// or the last. A terminal with room for one panel and nothing else has
    /// pages of one endpoint.
    ///
    /// A page is as long while one endpoint is shown alone, so that the
    /// keys do the same there as in the list the user came from.
    fn page_length(&self) -> usize {
        match self.layout_of_all_endpoints() {
            Some(layout) => layout.endpoints_in_sight(self.endpoints.len()),
            None => 1,
        }
    }

    /// Returns the layout in which the terminal shows all endpoints,
    /// whatever the user is looking at now, or `None` if the terminal is
    /// too small to show anything.
    fn layout_of_all_endpoints(&self) -> Option<Layout> {
        screen::layout_for(
            self.width,
            self.height,
            self.endpoints.len(),
            Focus::AllEndpoints,
        )
    }

    /// Makes the endpoint that is selected now the user's choice.
    ///
    /// A view of one endpoint must go on showing that endpoint when the
    /// order of the list changes, also if the user opened it without ever
    /// moving the selection.
    fn pin_selection(&mut self) {
        let order = self.display_order();
        if let Some(&selected) = order.get(self.selected_position(&order)) {
            self.chosen_endpoint = Some(selected);
        }
    }

    /// Returns what the display shows at `now`.
    pub fn screen(&self, now: Instant) -> Screen<'_> {
        let order = self.display_order();
        let mut views = Vec::with_capacity(order.len());
        for &id in &order {
            let endpoint = &self.endpoints[id.0];
            views.push(EndpointView {
                label: &endpoint.label,
                address: &endpoint.address,
                link: endpoint.link,
                note: note_to_show(endpoint, now),
                history: &endpoint.history,
                slow_layers: &endpoint.slow_layers,
            });
        }
        let selected = self.selected_position(&order);
        Screen {
            endpoints: views,
            selected,
            newest_second: self.newest_second(now),
            deepest_probe: self.deepest_probe,
            focus: self.focus,
            graph_kind: self.graph_kind,
            help_first_line: self.help_first_line,
            scale_kind: self.scale_kind,
            sort_order: self.sort_order(),
        }
    }

    /// Returns the endpoints in the sequence they are shown in, which
    /// follows the rule that [`App::sort_order`] returns.
    fn display_order(&self) -> Vec<EndpointId> {
        match self.sort_order() {
            SortOrder::AsGiven => (0..self.endpoints.len()).map(EndpointId).collect(),
            SortOrder::WorstFirst => self.worst_first.clone(),
        }
    }

    /// Returns the rule by which the endpoints are put in order.
    ///
    /// Until the user chooses, panels are in the order the endpoints were
    /// given in, which is the order the user expects to find them in. The
    /// compact list is for runs with many endpoints, where the one that
    /// needs a look would be hard to find, so it starts with the worst.
    fn sort_order(&self) -> SortOrder {
        if let Some(order) = self.sort_choice {
            return order;
        }
        // The order should not change when the user zooms into an endpoint
        // and back, so the layout asked about is the one that shows all.
        match self.layout_of_all_endpoints() {
            Some(Layout::Compact { .. }) => SortOrder::WorstFirst,
            Some(Layout::Panels { .. } | Layout::Single) | None => SortOrder::AsGiven,
        }
    }

    /// Returns the place in `order` of the selected endpoint: the one the
    /// user chose, or the first as long as the user has not chosen.
    fn selected_position(&self, order: &[EndpointId]) -> usize {
        let Some(chosen) = self.chosen_endpoint else {
            return 0;
        };
        order.iter().position(|&id| id == chosen).unwrap_or(0)
    }

    /// Returns true once the user has asked to leave the display.
    pub fn should_quit(&self) -> bool {
        self.quit_requested
    }

    /// Returns the statistics of the whole run so far.
    pub fn statistics(&self) -> &RunStatistics {
        &self.statistics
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
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;
    use ratatui::buffer::Buffer;

    use super::*;
    use crate::endpoint;
    use crate::sample::{ProbeKind, ProbeOutcome, Sample};
    use crate::ui::theme::{ColorMode, Theme};

    const TIMEOUT: Duration = Duration::from_secs(2);

    /// The column in which the graph of a panel begins when the panel is as
    /// wide as the terminal: after the line of the frame, a space, the five
    /// characters of a label of the axis, another space and the tick mark.
    const GRAPH_X: u16 = 9;

    /// Creates the state for a run with `count` endpoints, 127.0.0.1 and
    /// up, that started at the returned instant.
    fn app_with(count: usize, timeout: Duration) -> (App, Instant) {
        let mut targets = Vec::new();
        for last in 1..=count {
            targets.push(format!("127.0.0.{last}"));
        }
        let endpoints = endpoint::resolve_targets(&targets).unwrap();
        let start = Instant::now();
        let app = App::new(&endpoints, start, DeepestProbe::Getattr, timeout);
        (app, start)
    }

    /// Creates the state for a run with two endpoints and the usual
    /// timeout, for the tests in which neither matters.
    fn new_app() -> (App, Instant) {
        app_with(2, TIMEOUT)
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

    /// Presses a key without a modifier.
    fn press(app: &mut App, code: KeyCode) {
        app.handle_key(key(code, KeyModifiers::NONE));
    }

    /// Records one second of probes for an endpoint: one handshake, one
    /// NULL and one GETATTR with the given latencies in microseconds.
    fn record_second(
        app: &mut App,
        start: Instant,
        endpoint: usize,
        second: u64,
        latencies: (u64, u64, u64),
    ) {
        let scheduled_ms = second * 1000;
        let (handshake, null, getattr) = latencies;
        app.handle_event(
            sample(endpoint, ProbeKind::Handshake, scheduled_ms, handshake),
            start,
        );
        app.handle_event(sample(endpoint, ProbeKind::Null, scheduled_ms, null), start);
        app.handle_event(
            sample(endpoint, ProbeKind::Getattr, scheduled_ms, getattr),
            start,
        );
    }

    const HEALTHY: (u64, u64, u64) = (90, 140, 310);
    const SLOW_RPC: (u64, u64, u64) = (90, 920, 1_100);

    /// The addresses of the endpoints on a screen, in the order shown.
    fn addresses<'run>(screen: &Screen<'run>) -> Vec<&'run str> {
        let mut addresses = Vec::new();
        for endpoint in &screen.endpoints {
            addresses.push(endpoint.address);
        }
        addresses
    }

    /// Draws the screen of `app` at `now` on a test terminal.
    fn draw(app: &App, now: Instant, width: u16, height: u16) -> Buffer {
        let mut terminal =
            Terminal::new(TestBackend::new(width, height)).expect("a test terminal has no errors");
        let theme = Theme::new(ColorMode::TrueColor);
        let screen = app.screen(now);
        terminal
            .draw(|frame| screen::render(frame.area(), frame.buffer_mut(), &screen, &theme))
            .expect("a test terminal has no errors");
        terminal.backend().buffer().clone()
    }

    fn row_of(buffer: &Buffer, y: u16) -> String {
        let mut row = String::new();
        for x in 0..buffer.area().width {
            row.push_str(buffer[(x, y)].symbol());
        }
        row
    }

    #[test]
    fn a_new_display_shows_every_endpoint_and_knows_nothing_yet() {
        let (app, start) = app_with(2, TIMEOUT);
        let screen = app.screen(start);
        assert_eq!(screen.endpoints.len(), 2);
        assert_eq!(screen.endpoints[0].label, "127.0.0.1");
        assert_eq!(screen.endpoints[1].address, "127.0.0.2");
        assert_eq!(screen.endpoints[0].link, None);
        assert_eq!(screen.endpoints[0].note, None);
        assert_eq!(screen.newest_second, 0);
        assert_eq!(screen.deepest_probe, DeepestProbe::Getattr);
        assert!(!app.should_quit());
    }

    #[test]
    fn without_an_export_there_is_no_metadata_layer() {
        let targets = ["127.0.0.1".to_string()];
        let endpoints = endpoint::resolve_targets(&targets).unwrap();
        let app = App::new(&endpoints, Instant::now(), DeepestProbe::Null, TIMEOUT);
        assert_eq!(app.screen(Instant::now()).deepest_probe, DeepestProbe::Null);
    }

    #[test]
    fn a_sample_goes_to_its_endpoint_and_to_the_statistics_of_the_run() {
        let (mut app, start) = new_app();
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
        let (app, start) = new_app();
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
        let (mut app, start) = new_app();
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
        let (mut app, start) = new_app();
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
        let (mut app, start) = new_app();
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
        let (mut app, start) = new_app();
        app.handle_event(sample(0, ProbeKind::Getattr, 500, 700), start);
        app.handle_event(sample(0, ProbeKind::Getattr, 30_500, 700), start);

        // At second 60 the window is the seconds 1 to 60.
        app.tick(start + Duration::from_secs(60), 80, 24);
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
        let (mut app, _) = new_app();
        app.handle_key(key(KeyCode::Char('x'), KeyModifiers::NONE));
        app.handle_key(key(KeyCode::Char('c'), KeyModifiers::NONE));
        assert!(!app.should_quit());
        app.handle_key(key(KeyCode::Char('q'), KeyModifiers::NONE));
        assert!(app.should_quit());

        let (mut app, _) = new_app();
        app.handle_key(key(KeyCode::Char('c'), KeyModifiers::CONTROL));
        assert!(app.should_quit());
    }

    #[test]
    fn a_key_that_is_released_does_nothing() {
        let (mut app, _) = new_app();
        let mut release = key(KeyCode::Char('q'), KeyModifiers::NONE);
        release.kind = KeyEventKind::Release;
        app.handle_key(release);
        assert!(!app.should_quit());
    }

    #[test]
    fn an_interrupt_from_outside_leaves_the_display() {
        let (mut app, start) = new_app();
        app.handle_event(Event::Interrupted, start);
        assert!(app.should_quit());
    }

    #[test]
    fn a_slow_rpc_layer_shows_in_the_graph_and_in_the_label() {
        // Two healthy endpoints and one whose RPC layer turns slow after
        // twenty seconds: NULL goes from 0.14 ms to 0.92 ms and GETATTR
        // with it.
        let (mut app, start) = app_with(3, TIMEOUT);
        for second in 0..30 {
            record_second(&mut app, start, 0, second, HEALTHY);
            record_second(&mut app, start, 1, second, HEALTHY);
            let third = if second < 20 { HEALTHY } else { SLOW_RPC };
            record_second(&mut app, start, 2, second, third);
        }
        let now = start + Duration::from_millis(29_900);
        app.tick(now, 80, 21);
        let buffer = draw(&app, now, 80, 21);

        // The three panels are six rows high and begin in the rows 2, 8
        // and 14. The lowest of a panel's four graph rows is four rows
        // below its top.
        let (first_top, second_top, third_top): (u16, u16, u16) = (2, 8, 14);

        // The label names the layer, and the figures agree with it.
        assert_eq!(
            row_of(&buffer, third_top),
            "┌ 127.0.0.3 ▲ rpc slow ───────────────────────────────── p50 0.31  p99 1.10 ms ┐"
        );
        assert!(
            row_of(&buffer, first_top).starts_with("┏ ▶ 127.0.0.1 ━━━━"),
            "a healthy endpoint has no label"
        );
        assert!(row_of(&buffer, second_top).starts_with("┌ 127.0.0.2 ────"));

        // The graph shows it: the slow seconds stand three rows high next
        // to healthy seconds that stay in the lowest row, and what makes
        // them high has the color of the RPC layer.
        assert_eq!(
            row_of(&buffer, third_top + 2),
            "│  1.00 ┤                    ▂▂▂▂▂▂▂▂▂▂                                        │"
        );
        assert_eq!(
            row_of(&buffer, third_top + 3),
            "│  0.50 ┤                    ▇▇▇▇▇▇▇▇▇▇                                        │"
        );
        assert_eq!(
            row_of(&buffer, third_top + 4),
            "│  0.00 ┤▅▅▅▅▅▅▅▅▅▅▅▅▅▅▅▅▅▅▅▅▁▁▁▁▁▁▁▁▁▁                                        │"
        );
        let theme = Theme::new(ColorMode::TrueColor);
        let rpc = theme.band_color(Band::Rpc);
        // Second 25 is one of the slow ones.
        let slow_x = GRAPH_X + 25;
        assert_eq!(buffer[(slow_x, third_top + 3)].fg, rpc);
        assert_eq!(buffer[(slow_x, third_top + 4)].bg, rpc);
        // The frame of the slow endpoint has the color of a warning.
        assert_eq!(Some(buffer[(0, third_top)].fg), theme.warning_style().fg);
        assert_eq!(Some(buffer[(0, second_top)].fg), theme.muted_style().fg);
    }

    #[test]
    fn a_layer_is_called_slow_after_five_settled_seconds_and_no_sooner() {
        let (mut app, start) = app_with(3, TIMEOUT);
        let slow_layers_at = |app: &mut App, elapsed_ms: u64| -> Vec<Band> {
            let now = start + Duration::from_millis(elapsed_ms);
            app.tick(now, 80, 24);
            app.screen(now).endpoints[2].slow_layers.to_vec()
        };
        // The third endpoint is slow from the tenth second on.
        for second in 0..40 {
            record_second(&mut app, start, 0, second, HEALTHY);
            record_second(&mut app, start, 1, second, HEALTHY);
            let third = if second < 10 { HEALTHY } else { SLOW_RPC };
            record_second(&mut app, start, 2, second, third);
        }
        // With a timeout of two seconds, the seconds 10 to 14 are settled
        // when second 17 begins. Until then only four slow seconds count.
        assert_eq!(slow_layers_at(&mut app, 16_900), []);
        assert_eq!(slow_layers_at(&mut app, 17_000), [Band::Rpc]);
        assert_eq!(slow_layers_at(&mut app, 39_000), [Band::Rpc]);
    }

    #[test]
    fn the_slow_label_goes_when_the_layer_is_normal_for_a_second() {
        let (mut app, start) = app_with(3, TIMEOUT);
        for second in 0..40 {
            record_second(&mut app, start, 0, second, HEALTHY);
            record_second(&mut app, start, 1, second, HEALTHY);
            let third = if second < 20 { SLOW_RPC } else { HEALTHY };
            record_second(&mut app, start, 2, second, third);
        }
        let slow_layers_at = |app: &mut App, elapsed_ms: u64| -> Vec<Band> {
            let now = start + Duration::from_millis(elapsed_ms);
            app.tick(now, 80, 24);
            app.screen(now).endpoints[2].slow_layers.to_vec()
        };
        // Second 20 is the first normal one. It is settled, and one of the
        // five that are judged, when second 23 begins.
        assert_eq!(slow_layers_at(&mut app, 22_900), [Band::Rpc]);
        assert_eq!(slow_layers_at(&mut app, 23_000), []);
    }

    #[test]
    fn two_endpoints_are_never_called_slow() {
        let (mut app, start) = app_with(2, TIMEOUT);
        for second in 0..30 {
            record_second(&mut app, start, 0, second, HEALTHY);
            record_second(&mut app, start, 1, second, SLOW_RPC);
        }
        let now = start + Duration::from_secs(29);
        app.tick(now, 80, 24);
        assert!(app.screen(now).endpoints[1].slow_layers.is_empty());
    }

    #[test]
    fn the_arrows_move_the_selection_and_stop_at_the_ends() {
        let (mut app, start) = app_with(3, TIMEOUT);
        app.tick(start, 80, 24);
        assert_eq!(app.screen(start).selected, 0);

        press(&mut app, KeyCode::Up);
        assert_eq!(app.screen(start).selected, 0);
        press(&mut app, KeyCode::Down);
        assert_eq!(app.screen(start).selected, 1);
        press(&mut app, KeyCode::Char('j'));
        assert_eq!(app.screen(start).selected, 2);
        press(&mut app, KeyCode::Down);
        assert_eq!(app.screen(start).selected, 2);
        press(&mut app, KeyCode::Char('k'));
        assert_eq!(app.screen(start).selected, 1);
    }

    #[test]
    fn the_page_keys_move_the_selection_by_the_lines_of_the_list() {
        let (mut app, start) = app_with(30, TIMEOUT);
        // 19 rows leave 16 between the legend and the hints: six for the
        // panel, one for the heading of the list and nine for its lines.
        app.tick(start, 80, 19);

        press(&mut app, KeyCode::PageDown);
        assert_eq!(app.screen(start).selected, 9);
        press(&mut app, KeyCode::PageDown);
        press(&mut app, KeyCode::PageDown);
        assert_eq!(app.screen(start).selected, 27);
        // A page that would lead past the end stops at the end.
        press(&mut app, KeyCode::PageDown);
        assert_eq!(app.screen(start).selected, 29);
        press(&mut app, KeyCode::PageUp);
        assert_eq!(app.screen(start).selected, 20);

        press(&mut app, KeyCode::Home);
        assert_eq!(app.screen(start).selected, 0);
        press(&mut app, KeyCode::PageUp);
        assert_eq!(app.screen(start).selected, 0);
        press(&mut app, KeyCode::End);
        assert_eq!(app.screen(start).selected, 29);
    }

    #[test]
    fn a_page_is_as_long_while_one_endpoint_is_shown_alone() {
        let (mut app, start) = app_with(30, TIMEOUT);
        app.tick(start, 80, 19);
        press(&mut app, KeyCode::Enter);
        press(&mut app, KeyCode::PageDown);
        assert_eq!(app.screen(start).selected, 9);

        press(&mut app, KeyCode::Char('h'));
        press(&mut app, KeyCode::PageDown);
        assert_eq!(app.screen(start).selected, 18);
    }

    #[test]
    fn where_every_endpoint_is_in_sight_a_page_leads_to_the_first_or_the_last() {
        let (mut app, start) = app_with(3, TIMEOUT);
        // 24 rows have room for three panels.
        app.tick(start, 80, 24);
        press(&mut app, KeyCode::PageDown);
        assert_eq!(app.screen(start).selected, 2);
        press(&mut app, KeyCode::PageUp);
        assert_eq!(app.screen(start).selected, 0);
    }

    #[test]
    fn a_terminal_with_room_for_one_panel_has_pages_of_one_endpoint() {
        let (mut app, start) = app_with(3, TIMEOUT);
        app.tick(start, 80, 9);
        press(&mut app, KeyCode::PageDown);
        assert_eq!(app.screen(start).selected, 1);
        press(&mut app, KeyCode::End);
        assert_eq!(app.screen(start).selected, 2);
        // A terminal too small to show anything has them as well.
        app.tick(start, 20, 4);
        press(&mut app, KeyCode::PageUp);
        assert_eq!(app.screen(start).selected, 1);
    }

    #[test]
    fn enter_zooms_into_the_selected_endpoint_and_back() {
        let (mut app, start) = app_with(3, TIMEOUT);
        app.tick(start, 80, 24);
        press(&mut app, KeyCode::Down);
        assert_eq!(app.screen(start).focus, Focus::AllEndpoints);

        press(&mut app, KeyCode::Enter);
        let screen = app.screen(start);
        assert_eq!(screen.focus, Focus::SelectedEndpoint);
        assert_eq!(screen.endpoints[screen.selected].address, "127.0.0.2");
        // The arrows still change the endpoint.
        press(&mut app, KeyCode::Down);
        let screen = app.screen(start);
        assert_eq!(screen.endpoints[screen.selected].address, "127.0.0.3");

        press(&mut app, KeyCode::Enter);
        assert_eq!(app.screen(start).focus, Focus::AllEndpoints);
        // Escape goes back as well, and does nothing when there is nothing
        // to go back from.
        press(&mut app, KeyCode::Enter);
        press(&mut app, KeyCode::Esc);
        assert_eq!(app.screen(start).focus, Focus::AllEndpoints);
        press(&mut app, KeyCode::Esc);
        assert_eq!(app.screen(start).focus, Focus::AllEndpoints);
        assert!(!app.should_quit());
    }

    #[test]
    fn sorting_puts_the_worst_endpoint_first_and_the_selection_stays_with_its_endpoint() {
        let (mut app, start) = app_with(3, TIMEOUT);
        for second in 0..10 {
            record_second(&mut app, start, 0, second, HEALTHY);
            record_second(&mut app, start, 1, second, HEALTHY);
            record_second(&mut app, start, 2, second, SLOW_RPC);
        }
        let now = start + Duration::from_secs(10);
        // 24 rows have room for three panels, which are in the order given.
        app.tick(now, 80, 24);
        let screen = app.screen(now);
        assert_eq!(screen.sort_order, SortOrder::AsGiven);
        assert_eq!(addresses(&screen), ["127.0.0.1", "127.0.0.2", "127.0.0.3"]);
        assert_eq!(screen.selected, 0);

        // The user picks the first endpoint by going down and up again.
        press(&mut app, KeyCode::Down);
        press(&mut app, KeyCode::Up);

        press(&mut app, KeyCode::Char('s'));
        let screen = app.screen(now);
        assert_eq!(screen.sort_order, SortOrder::WorstFirst);
        assert_eq!(addresses(&screen), ["127.0.0.3", "127.0.0.1", "127.0.0.2"]);
        // The first endpoint is still the selected one, now in second place.
        assert_eq!(screen.selected, 1);
        // The arrows follow the order on screen.
        press(&mut app, KeyCode::Up);
        let screen = app.screen(now);
        assert_eq!(screen.endpoints[screen.selected].address, "127.0.0.3");

        press(&mut app, KeyCode::Char('s'));
        let screen = app.screen(now);
        assert_eq!(screen.sort_order, SortOrder::AsGiven);
        assert_eq!(screen.selected, 2);
    }

    #[test]
    fn until_the_user_chooses_the_first_endpoint_shown_is_the_selected_one() {
        let (mut app, start) = app_with(5, TIMEOUT);
        for second in 0..10 {
            for endpoint in 0..5 {
                let latencies = if endpoint == 3 { SLOW_RPC } else { HEALTHY };
                record_second(&mut app, start, endpoint, second, latencies);
            }
        }
        // The compact list starts with the worst endpoint, and the graph
        // below it is that endpoint's.
        let now = start + Duration::from_secs(10);
        app.tick(now, 80, 24);
        let screen = app.screen(now);
        assert_eq!(screen.selected, 0);
        assert_eq!(screen.endpoints[0].address, "127.0.0.4");

        // Another endpoint becomes the worst, and the selection goes with
        // the top of the list.
        for second in 10..80 {
            for endpoint in 0..5 {
                let latencies = if endpoint == 1 { SLOW_RPC } else { HEALTHY };
                record_second(&mut app, start, endpoint, second, latencies);
            }
        }
        let later = start + Duration::from_secs(80);
        app.tick(later, 80, 24);
        let screen = app.screen(later);
        assert_eq!(screen.selected, 0);
        assert_eq!(screen.endpoints[0].address, "127.0.0.2");

        // Once the user has moved the selection, it stays with its
        // endpoint wherever that is in the list.
        press(&mut app, KeyCode::Down);
        let screen = app.screen(later);
        let chosen = screen.endpoints[screen.selected].address.to_string();
        assert_eq!(screen.selected, 1);
        press(&mut app, KeyCode::Char('s'));
        let screen = app.screen(later);
        assert_eq!(screen.endpoints[screen.selected].address, chosen);
    }

    #[test]
    fn a_view_of_one_endpoint_stays_with_it_when_another_becomes_the_worst() {
        for key_that_opens_the_view in [KeyCode::Enter, KeyCode::Char('h')] {
            let (mut app, start) = app_with(5, TIMEOUT);
            for second in 0..10 {
                for endpoint in 0..5 {
                    let latencies = if endpoint == 3 { SLOW_RPC } else { HEALTHY };
                    record_second(&mut app, start, endpoint, second, latencies);
                }
            }
            // The worst endpoint is at the top of the list and selected,
            // and the user opens it without moving the selection first.
            let now = start + Duration::from_secs(10);
            app.tick(now, 80, 24);
            press(&mut app, key_that_opens_the_view);
            let screen = app.screen(now);
            assert_eq!(screen.endpoints[screen.selected].address, "127.0.0.4");

            for second in 10..80 {
                for endpoint in 0..5 {
                    let latencies = if endpoint == 1 { SLOW_RPC } else { HEALTHY };
                    record_second(&mut app, start, endpoint, second, latencies);
                }
            }
            let later = start + Duration::from_secs(80);
            app.tick(later, 80, 24);
            let screen = app.screen(later);
            assert_eq!(screen.endpoints[0].address, "127.0.0.2");
            assert_eq!(
                screen.endpoints[screen.selected].address, "127.0.0.4",
                "after {key_that_opens_the_view:?}"
            );
        }
    }

    #[test]
    fn the_compact_list_starts_worst_first_until_the_user_chooses() {
        let (mut app, start) = app_with(5, TIMEOUT);
        for second in 0..10 {
            for endpoint in 0..5 {
                let latencies = if endpoint == 3 { SLOW_RPC } else { HEALTHY };
                record_second(&mut app, start, endpoint, second, latencies);
            }
        }
        let now = start + Duration::from_secs(10);
        // 24 rows have no room for five panels.
        app.tick(now, 80, 24);
        let screen = app.screen(now);
        assert_eq!(screen.sort_order, SortOrder::WorstFirst);
        assert_eq!(screen.endpoints[0].address, "127.0.0.4");
        // Zooming into an endpoint and back does not reorder the list.
        press(&mut app, KeyCode::Enter);
        assert_eq!(app.screen(now).sort_order, SortOrder::WorstFirst);
        press(&mut app, KeyCode::Enter);

        press(&mut app, KeyCode::Char('s'));
        let screen = app.screen(now);
        assert_eq!(screen.sort_order, SortOrder::AsGiven);
        assert_eq!(screen.endpoints[0].address, "127.0.0.1");
        // A terminal tall enough for panels keeps what the user chose.
        press(&mut app, KeyCode::Char('s'));
        app.tick(now, 80, 60);
        assert_eq!(app.screen(now).sort_order, SortOrder::WorstFirst);
    }

    #[test]
    fn the_order_changes_once_a_second_and_not_with_every_frame() {
        let (mut app, start) = app_with(3, TIMEOUT);
        press(&mut app, KeyCode::Char('s'));
        record_second(&mut app, start, 0, 0, HEALTHY);
        record_second(&mut app, start, 1, 0, HEALTHY);
        record_second(&mut app, start, 2, 0, HEALTHY);
        let first_frame = start + Duration::from_millis(1_000);
        app.tick(first_frame, 80, 24);
        assert_eq!(app.screen(first_frame).endpoints[0].address, "127.0.0.1");

        // The second endpoint turns slow: two slow probes against the one
        // healthy probe before them move its median. A frame later in the
        // same second still shows the old order.
        record_second(&mut app, start, 1, 1, SLOW_RPC);
        record_second(&mut app, start, 1, 1, SLOW_RPC);
        let next_frame = start + Duration::from_millis(1_100);
        app.tick(next_frame, 80, 24);
        assert_eq!(app.screen(next_frame).endpoints[0].address, "127.0.0.1");

        let next_second = start + Duration::from_millis(2_000);
        app.tick(next_second, 80, 24);
        assert_eq!(app.screen(next_second).endpoints[0].address, "127.0.0.2");
    }

    #[test]
    fn l_switches_between_the_linear_and_the_logarithmic_scale() {
        let (mut app, start) = new_app();
        assert_eq!(app.screen(start).scale_kind, ScaleKind::Linear);
        press(&mut app, KeyCode::Char('l'));
        assert_eq!(app.screen(start).scale_kind, ScaleKind::Logarithmic);
        press(&mut app, KeyCode::Char('l'));
        assert_eq!(app.screen(start).scale_kind, ScaleKind::Linear);
    }

    #[test]
    fn the_help_opens_scrolls_and_closes() {
        let (mut app, start) = new_app();
        app.tick(start, 80, 12);
        assert_eq!(app.screen(start).help_first_line, None);
        press(&mut app, KeyCode::Char('?'));
        assert_eq!(app.screen(start).help_first_line, Some(0));

        // While the help is open the arrows scroll it and select nothing.
        press(&mut app, KeyCode::Down);
        press(&mut app, KeyCode::Down);
        press(&mut app, KeyCode::Up);
        let screen = app.screen(start);
        assert_eq!(screen.help_first_line, Some(1));
        assert_eq!(screen.selected, 0);
        // Other keys of the display do nothing here.
        press(&mut app, KeyCode::Char('l'));
        assert_eq!(app.screen(start).scale_kind, ScaleKind::Linear);

        // Ten of the text's lines fit in twelve rows. Paging down goes to
        // the end and not past it, however often the key is pressed.
        let last_first_line = help::line_count() - 10;
        for _ in 0..help::line_count() {
            press(&mut app, KeyCode::PageDown);
        }
        assert_eq!(app.screen(start).help_first_line, Some(last_first_line));
        press(&mut app, KeyCode::PageUp);
        assert_eq!(
            app.screen(start).help_first_line,
            Some(last_first_line - 10)
        );
        // Home and end lead to the two ends of the text.
        press(&mut app, KeyCode::End);
        assert_eq!(app.screen(start).help_first_line, Some(last_first_line));
        press(&mut app, KeyCode::Home);
        assert_eq!(app.screen(start).help_first_line, Some(0));
        assert_eq!(app.screen(start).selected, 0);

        press(&mut app, KeyCode::Char('?'));
        assert_eq!(app.screen(start).help_first_line, None);
        press(&mut app, KeyCode::Char('?'));
        press(&mut app, KeyCode::Esc);
        assert_eq!(app.screen(start).help_first_line, None);
        assert!(!app.should_quit());
    }

    #[test]
    fn a_taller_terminal_pulls_the_scrolled_help_back_into_sight() {
        let (mut app, start) = new_app();
        app.tick(start, 80, 12);
        press(&mut app, KeyCode::Char('?'));
        press(&mut app, KeyCode::PageDown);
        assert_eq!(app.screen(start).help_first_line, Some(10));
        // In 60 rows the whole text fits, so nothing is scrolled away.
        app.tick(start, 80, 60);
        assert_eq!(app.screen(start).help_first_line, Some(0));
    }

    #[test]
    fn q_quits_from_the_help_as_from_anywhere() {
        let (mut app, start) = new_app();
        app.tick(start, 80, 24);
        press(&mut app, KeyCode::Char('?'));
        press(&mut app, KeyCode::Char('q'));
        assert!(app.should_quit());
    }

    #[test]
    fn a_long_timeout_keeps_the_seconds_that_the_slow_rule_still_needs() {
        // With a timeout of 30 seconds, the seconds judged at second 100
        // are 65 to 69, which the graphs no longer show.
        let (mut app, start) = app_with(3, Duration::from_secs(30));
        for second in 0..100 {
            record_second(&mut app, start, 0, second, HEALTHY);
            record_second(&mut app, start, 1, second, HEALTHY);
            record_second(&mut app, start, 2, second, SLOW_RPC);
            let now = start + Duration::from_secs(second + 1);
            app.tick(now, 80, 24);
        }
        let now = start + Duration::from_secs(100);
        assert_eq!(app.screen(now).endpoints[2].slow_layers, [Band::Rpc]);
    }

    #[test]
    fn h_shows_the_heatmap_of_the_selected_endpoint_and_leads_back() {
        let (mut app, start) = app_with(3, TIMEOUT);
        app.tick(start, 80, 24);
        press(&mut app, KeyCode::Down);
        assert_eq!(app.screen(start).graph_kind, GraphKind::Layers);

        press(&mut app, KeyCode::Char('h'));
        let screen = app.screen(start);
        assert_eq!(screen.graph_kind, GraphKind::Heatmap);
        assert_eq!(screen.endpoints[screen.selected].address, "127.0.0.2");
        // The arrows still change the endpoint.
        press(&mut app, KeyCode::Down);
        let screen = app.screen(start);
        assert_eq!(screen.graph_kind, GraphKind::Heatmap);
        assert_eq!(screen.endpoints[screen.selected].address, "127.0.0.3");

        // Back to all endpoints, which is what was shown before.
        press(&mut app, KeyCode::Char('h'));
        let screen = app.screen(start);
        assert_eq!(screen.graph_kind, GraphKind::Layers);
        assert_eq!(screen.focus, Focus::AllEndpoints);
    }

    #[test]
    fn enter_and_escape_leave_the_heatmap_for_what_was_shown_before() {
        let (mut app, start) = app_with(3, TIMEOUT);
        app.tick(start, 80, 24);
        // From the zoomed panel into the heatmap and back to the panel.
        press(&mut app, KeyCode::Enter);
        press(&mut app, KeyCode::Char('h'));
        assert_eq!(app.screen(start).graph_kind, GraphKind::Heatmap);
        press(&mut app, KeyCode::Enter);
        let screen = app.screen(start);
        assert_eq!(screen.graph_kind, GraphKind::Layers);
        assert_eq!(screen.focus, Focus::SelectedEndpoint);

        press(&mut app, KeyCode::Char('h'));
        press(&mut app, KeyCode::Esc);
        let screen = app.screen(start);
        assert_eq!(screen.graph_kind, GraphKind::Layers);
        assert_eq!(screen.focus, Focus::SelectedEndpoint);
        assert!(!app.should_quit());
    }

    #[test]
    fn the_key_for_the_scale_does_nothing_while_the_heatmap_is_shown() {
        let (mut app, start) = new_app();
        press(&mut app, KeyCode::Char('h'));
        press(&mut app, KeyCode::Char('l'));
        press(&mut app, KeyCode::Char('h'));
        assert_eq!(app.screen(start).scale_kind, ScaleKind::Linear);
        // The key for the order works everywhere: the title row shows it.
        press(&mut app, KeyCode::Char('h'));
        press(&mut app, KeyCode::Char('s'));
        assert_eq!(app.screen(start).sort_order, SortOrder::WorstFirst);
    }

    #[test]
    fn the_heatmap_of_a_run_drawn_from_its_events_shows_the_slow_probe() {
        // Thirty seconds of probes at ten a second. One GETATTR probe of
        // second 20 takes 80 ms, and the median of no second shows it.
        let (mut app, start) = new_app();
        for second in 0..30 {
            for tenth in 0..10 {
                let scheduled_ms = second * 1000 + tenth * 100;
                let getattr = if (second, tenth) == (20, 4) {
                    80_000
                } else {
                    310
                };
                app.handle_event(sample(0, ProbeKind::Null, scheduled_ms, 140), start);
                app.handle_event(sample(0, ProbeKind::Getattr, scheduled_ms, getattr), start);
            }
        }
        let now = start + Duration::from_millis(29_900);
        app.tick(now, 80, 12);
        // The rows inside the frame of the panel, each without the right
        // side of the frame and the empty cells before it.
        let graph_rows = |app: &App| {
            let buffer = draw(app, now, 80, 12);
            let mut rows = Vec::new();
            for y in 3..10 {
                let row = row_of(&buffer, y);
                rows.push(row.trim_end_matches('│').trim_end().to_string());
            }
            rows
        };
        // The layer graph of the first endpoint alone: in every row, the
        // column of second 20 looks like all the others.
        press(&mut app, KeyCode::Enter);
        let layers = graph_rows(&app);
        assert_eq!(layers[6].chars().count(), usize::from(GRAPH_X) + 30);
        for row in &layers {
            let cells: Vec<char> = row.chars().skip(usize::from(GRAPH_X)).collect();
            for &cell in &cells {
                assert_eq!(cell, cells[0], "{row}");
            }
        }

        press(&mut app, KeyCode::Char('h'));
        let heatmap = graph_rows(&app);
        assert_eq!(
            heatmap,
            [
                "│     × ┤".to_string(),
                format!("│  31.6 ┤{}░", " ".repeat(20)),
                "│  10.0 ┤".to_string(),
                "│  3.16 ┤".to_string(),
                "│  1.00 ┤".to_string(),
                "│ 0.316 ┤".to_string(),
                format!("│ 0.100 ┤{}", "█".repeat(30)),
            ]
        );
    }
}
