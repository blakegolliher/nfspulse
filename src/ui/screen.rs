//! The layout of the whole display: a title, a legend, the endpoints, and a
//! line of key hints.
//!
//! ```text
//!  nfspulse v3/tcp                          3 endpoints, last 60s
//!  █ network  █ rpc  █ metadata  × no answer  █ unknown
//! ┌ 10.0.0.1 ───────────────────────────── p50 0.31  p99 0.42 ms ┐
//! │ ...                                                          │
//! └ net 0.09  rpc 0.05  meta 0.17                       loss 0.0% ┘
//!  ↑↓ select   enter zoom   s sort   h heatmap   l log   ? help   q quit
//! ```
//!
//! Between the legend and the hints there is one of three things, chosen
//! by [`layout_for`]: a panel for every endpoint, the compact list with the
//! panel of the selected endpoint, or that panel alone. The heatmap is the
//! panel of the selected endpoint alone, with the other graph inside.
//!
//! The help screen keeps the title row. Its text takes the place of the
//! legend and the endpoints, and it has key hints of its own. A terminal
//! that is too small for any of this gets a message that says so.
//!
//! This module draws the title row itself. Every other part is drawn by a
//! module of its own, into the area it is given here: the [`legend`], the
//! [`panel`]s, the [`compact_list`], the [`help`] and the [`hints`].
//!
//! Everything here is computed from the size of the area and plain data, so
//! the same code draws on the terminal and in the tests.

use std::ops::RangeInclusive;
use std::slice;
use std::time::Duration;

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::text::Line;

use crate::event::LinkState;
use crate::history::{Band, Column, History, WINDOW_SECONDS};
use crate::sample::DeepestProbe;
use crate::ui::compact_list;
use crate::ui::compact_list::{List, Row};
use crate::ui::endpoint_title::{EndpointTitle, Selection};
use crate::ui::heatmap;
use crate::ui::heatmap::HeatColumn;
use crate::ui::help;
use crate::ui::hints;
use crate::ui::hints::Hint;
use crate::ui::legend;
use crate::ui::order::SortOrder;
use crate::ui::panel;
use crate::ui::panel::{Graph, Panel};
use crate::ui::scale::{Scale, ScaleKind};
use crate::ui::theme::Theme;

/// Rows of the title, at the top of the display.
const TITLE_HEIGHT: u16 = 1;

/// Rows of the legend, below the title.
const LEGEND_HEIGHT: u16 = 1;

/// Rows above the endpoints: the title and the legend.
const HEADER_HEIGHT: u16 = TITLE_HEIGHT + LEGEND_HEIGHT;

/// Rows of the key hints, at the bottom of the display.
const HINTS_HEIGHT: u16 = 1;

/// Narrowest terminal the display is drawn on. A panel of this width has a
/// graph of 29 seconds. Not every text fits at this width: the figures of
/// the three layers at the foot of a panel need 45 columns, and a narrower
/// panel leaves out the ones that do not fit.
const MIN_WIDTH: u16 = 40;

/// Lowest terminal the display is drawn on: room for the header, one panel
/// and the key hints.
const MIN_HEIGHT: u16 = HEADER_HEIGHT + panel::MIN_HEIGHT + HINTS_HEIGHT;

/// The name of the program and of the protocol it probes, for the title
/// row, and a shorter form for a terminal without room for it.
const TITLES: [&str; 2] = [" nfspulse v3/tcp", " nfspulse"];

/// Columns left empty between the title and the status, which is the text
/// at the right end of the title row.
const TITLE_GAP: usize = 2;

/// Columns left empty between the status and the right end of the title
/// row.
const STATUS_MARGIN: usize = 1;

/// What the display shows about one endpoint.
#[derive(Debug, Clone, Copy)]
pub struct EndpointView<'run> {
    /// The endpoint's full label: its name with its address.
    pub label: &'run str,
    /// The endpoint's address alone.
    pub address: &'run str,
    /// State of the endpoint's RPC connection, or `None` if its prober has
    /// not reported yet.
    pub link: Option<LinkState>,
    /// A sentence about the endpoint that should be on screen now.
    pub note: Option<&'run str>,
    /// The endpoint's recent samples.
    pub history: &'run History,
    /// The layers that stand out from those of the other endpoints; see
    /// [`slowness`](crate::slowness).
    pub slow_layers: &'run [Band],
}

/// Which endpoints the user wants to look at.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Focus {
    /// All of them, as far as the terminal has room.
    AllEndpoints,
    /// The selected one alone, as large as the terminal allows.
    SelectedEndpoint,
}

/// Which of the two graphs the user wants to see.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GraphKind {
    /// The median latency of each second, divided into its layers.
    Layers,
    /// Every sample of the selected endpoint's deepest probe. It is always
    /// shown alone, because a tail needs rows to show in.
    Heatmap,
}

/// Everything the display shows at one moment.
#[derive(Debug, Clone)]
pub struct Screen<'run> {
    /// The endpoints, in the order they are shown in.
    pub endpoints: Vec<EndpointView<'run>>,
    /// The position in `endpoints` of the selected endpoint.
    pub selected: usize,
    /// Number of the second that is in progress, counted from the start of
    /// the run. It is the newest column of every graph.
    pub newest_second: u64,
    /// The deepest probe of the run. Only a run that reaches GETATTR has
    /// a metadata layer.
    pub deepest_probe: DeepestProbe,
    /// Which endpoints the user wants to look at.
    pub focus: Focus,
    /// Which graph the user wants to see.
    pub graph_kind: GraphKind,
    /// The first line of the help text to show, if the help is open.
    pub help_first_line: Option<usize>,
    /// The kind of scale the layer graphs use.
    pub scale_kind: ScaleKind,
    /// The order that `endpoints` is in, to say so in the title row.
    pub sort_order: SortOrder,
}

impl Screen<'_> {
    /// Returns which endpoints are shown. The heatmap is of the selected
    /// endpoint alone, whatever the user looked at before asking for it.
    fn shown_focus(&self) -> Focus {
        match self.graph_kind {
            GraphKind::Layers => self.focus,
            GraphKind::Heatmap => Focus::SelectedEndpoint,
        }
    }
}

/// How the room between the legend and the key hints is used.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Layout {
    /// Every endpoint has a panel.
    Panels {
        /// Rows of each panel.
        panel_height: u16,
    },
    /// There are too many endpoints for a panel each. They are lines of a
    /// list, and only the selected endpoint has a panel, below the list.
    Compact {
        /// Rows of the list, its heading included.
        list_height: u16,
    },
    /// Only the selected endpoint is shown, in one panel.
    Single,
}

impl Layout {
    /// Returns how many of `endpoint_count` endpoints the layout has in
    /// sight at once, as a panel or as a line of the list.
    pub fn endpoints_in_sight(self, endpoint_count: usize) -> usize {
        match self {
            Layout::Panels { .. } => endpoint_count,
            Layout::Compact { list_height } => {
                // Which lines are in sight depends on the selected one.
                // How many there are does not.
                compact_list::rows_in_sight(list_height, 0, endpoint_count).len()
            }
            Layout::Single => 1,
        }
    }
}

/// Decides how a terminal of `width` by `height` cells shows
/// `endpoint_count` endpoints, of which the user wants to see those that
/// `focus` names.
///
/// The answer is the first of these that applies:
///
/// 1. `None`, if the terminal is too small to show anything but a message.
/// 2. [`Layout::Single`], if the user wants the selected endpoint alone, or
///    if there is only one endpoint.
/// 3. [`Layout::Panels`], if a panel for every endpoint fits at a height of
///    [`panel::MIN_HEIGHT`] rows or more.
/// 4. [`Layout::Compact`], if a list of at least one endpoint fits above a
///    panel of that height. The list gets a row for every endpoint if it
///    can, but always leaves the panel below it its smallest height.
/// 5. [`Layout::Single`], because a panel is all there is room for.
pub fn layout_for(width: u16, height: u16, endpoint_count: usize, focus: Focus) -> Option<Layout> {
    if width < MIN_WIDTH || height < MIN_HEIGHT {
        return None;
    }
    if focus == Focus::SelectedEndpoint || endpoint_count <= 1 {
        return Some(Layout::Single);
    }
    let body_height = height - HEADER_HEIGHT - HINTS_HEIGHT;
    // More endpoints than a `u16` can count do not fit on any terminal.
    let count = u16::try_from(endpoint_count).unwrap_or(u16::MAX);
    let panel_height = body_height / count;
    if panel_height >= panel::MIN_HEIGHT {
        return Some(Layout::Panels { panel_height });
    }
    let room_for_list = body_height - panel::MIN_HEIGHT;
    if room_for_list < compact_list::MIN_HEIGHT {
        // Not even a list of one endpoint fits above a panel.
        return Some(Layout::Single);
    }
    let heading_and_all_rows = count.saturating_add(1);
    Some(Layout::Compact {
        list_height: heading_and_all_rows.min(room_for_list),
    })
}

/// Returns the rows the help text has on a terminal `height` rows high:
/// all but the title row and the key hints.
pub fn help_height(height: u16) -> u16 {
    height.saturating_sub(TITLE_HEIGHT + HINTS_HEIGHT)
}

/// Returns how many seconds the graphs show on a terminal of the given
/// width: one for each column there is room for, up to the whole window.
pub fn window_length(width: u16) -> u64 {
    u64::from(panel::graph_width(width)).clamp(1, WINDOW_SECONDS)
}

/// Returns the seconds whose columns the graphs show on a terminal of the
/// given width, ending with the second in progress. While the run is
/// younger than the window, these are all the seconds there are.
pub fn visible_seconds(newest_second: u64, width: u16) -> RangeInclusive<u64> {
    let oldest_second = newest_second.saturating_sub(window_length(width) - 1);
    oldest_second..=newest_second
}

/// Draws the display into `area`.
pub fn render(area: Rect, buffer: &mut Buffer, screen: &Screen<'_>, theme: &Theme) {
    let layout = layout_for(
        area.width,
        area.height,
        screen.endpoints.len(),
        screen.shown_focus(),
    );
    let Some(layout) = layout else {
        render_too_small(area, buffer);
        return;
    };
    match screen.help_first_line {
        Some(first_line) => render_help(area, buffer, first_line, theme),
        None => render_endpoints(area, buffer, screen, layout, theme),
    }
}

/// Says that the terminal is too small, in as much room as there is.
fn render_too_small(area: Rect, buffer: &mut Buffer) {
    if area.is_empty() {
        return;
    }
    let message = format!("nfspulse needs {MIN_WIDTH}x{MIN_HEIGHT}");
    buffer.set_stringn(
        area.x,
        area.y,
        message,
        usize::from(area.width),
        Style::new(),
    );
}

/// Draws the help screen: the title row, the text, and its own key hints.
fn render_help(area: Rect, buffer: &mut Buffer, first_line: usize, theme: &Theme) {
    let (title_area, below_title) = split_rows(area, TITLE_HEIGHT);
    let (text_area, hints_area) = split_rows(below_title, help_height(area.height));

    render_title_row(title_area, buffer, "help", theme);
    help::render(text_area, buffer, first_line, theme);
    let hints = [Hint::Scroll, Hint::HelpBack, Hint::Quit];
    hints::render(hints_area, buffer, &hints, theme);
}

/// Draws the screen that shows the endpoints: the title row, the legend,
/// the endpoints in the given layout, and the key hints.
fn render_endpoints(
    area: Rect,
    buffer: &mut Buffer,
    screen: &Screen<'_>,
    layout: Layout,
    theme: &Theme,
) {
    let (title_area, below_title) = split_rows(area, TITLE_HEIGHT);
    let (legend_area, below_legend) = split_rows(below_title, LEGEND_HEIGHT);
    let body_height = below_legend.height.saturating_sub(HINTS_HEIGHT);
    let (body_area, hints_area) = split_rows(below_legend, body_height);

    let status = status_text(screen, layout, area.width);
    render_title_row(title_area, buffer, &status, theme);
    match screen.graph_kind {
        GraphKind::Layers => {
            legend::render_for_layer_graphs(legend_area, buffer, screen.deepest_probe, theme);
        }
        GraphKind::Heatmap => {
            legend::render_for_heatmap(legend_area, buffer, screen.deepest_probe, theme);
        }
    }
    render_body(body_area, buffer, screen, layout, theme);
    hints::render(hints_area, buffer, &hints_for(screen, layout), theme);
}

/// Divides `area` into its top `top_height` rows and the rest.
fn split_rows(area: Rect, top_height: u16) -> (Rect, Rect) {
    let top_height = top_height.min(area.height);
    let top = Rect {
        height: top_height,
        ..area
    };
    let rest = Rect {
        y: area.y + top_height,
        height: area.height - top_height,
        ..area
    };
    (top, rest)
}

/// Builds the text at the right end of the title row: how many endpoints
/// there are, the settings that differ from the usual, and how much time
/// the graphs cover. `width` is the width of the terminal.
///
/// A terminal too narrow for all of it gets fewer parts, and no part that
/// is cut off; see [`join_parts_that_fit`].
fn status_text(screen: &Screen<'_>, layout: Layout, width: u16) -> String {
    let endpoint_count = screen.endpoints.len();
    let mut parts = Vec::new();
    if endpoint_count == 1 {
        parts.push("1 endpoint".to_string());
    } else if layout == Layout::Single {
        parts.push(format!(
            "endpoint {} of {endpoint_count}",
            screen.selected + 1
        ));
    } else {
        parts.push(format!("{endpoint_count} endpoints"));
    }
    if endpoint_count > 1 && screen.sort_order == SortOrder::WorstFirst {
        parts.push("worst first".to_string());
    }
    match screen.graph_kind {
        GraphKind::Heatmap => parts.push("heatmap".to_string()),
        GraphKind::Layers => {
            if screen.scale_kind == ScaleKind::Logarithmic {
                parts.push("log scale".to_string());
            }
        }
    }
    parts.push(format!("last {}s", window_length(width)));
    let room = usize::from(width).saturating_sub(STATUS_MARGIN);
    join_parts_that_fit(parts, room)
}

/// Joins the parts of the status into a text of at most `room` cells, as
/// long as one part alone fits.
///
/// If they do not all fit, the settings in the middle are left out first,
/// from the left. The endpoints are left out after them, and the time that
/// the graphs cover stays, because nothing else on the display says it.
fn join_parts_that_fit(mut parts: Vec<String>, room: usize) -> String {
    loop {
        let status = parts.join(", ");
        if status.chars().count() <= room || parts.len() <= 1 {
            return status;
        }
        let has_a_setting = parts.len() > 2;
        let position_to_leave_out = if has_a_setting { 1 } else { 0 };
        parts.remove(position_to_leave_out);
    }
}

/// Draws the title row into `area`: the name of the program at the left
/// and `status` at the right.
///
/// The status says something the rest of the display does not, so it is
/// the name that gives way when the row is too short for both.
fn render_title_row(area: Rect, buffer: &mut Buffer, status: &str, theme: &Theme) {
    let status = Line::raw(status);
    let status_width = status.width() + STATUS_MARGIN;
    let status_x = area
        .right()
        .saturating_sub(u16::try_from(status_width).unwrap_or(u16::MAX))
        .max(area.x);
    buffer.set_line(status_x, area.y, &status, area.width);

    let room = usize::from(area.width).saturating_sub(status_width + TITLE_GAP);
    for title in TITLES {
        if title.chars().count() <= room {
            buffer.set_string(area.x, area.y, title, theme.title_style());
            return;
        }
    }
}

/// Draws the endpoints into `area`, the room between the legend and the
/// key hints, in the given layout.
///
/// Only the layout of a single endpoint has to ask which graph is wanted.
/// The heatmap is always of the selected endpoint alone, so
/// [`Screen::shown_focus`] has seen to it that the layout is that one
/// whenever the heatmap is wanted.
fn render_body(
    area: Rect,
    buffer: &mut Buffer,
    screen: &Screen<'_>,
    layout: Layout,
    theme: &Theme,
) {
    let seconds = visible_seconds(screen.newest_second, area.width);
    match layout {
        Layout::Panels { panel_height } => {
            render_panels(area, buffer, screen, panel_height, &seconds, theme);
        }
        Layout::Compact { list_height } => {
            let (list_area, panel_area) = split_rows(area, list_height);
            render_list(list_area, buffer, screen, &seconds, theme);
            render_selected_panel(panel_area, buffer, screen, &seconds, theme);
        }
        Layout::Single => match screen.graph_kind {
            GraphKind::Layers => render_selected_panel(area, buffer, screen, &seconds, theme),
            GraphKind::Heatmap => {
                render_selected_heatmap(area, buffer, screen, &seconds, theme);
            }
        },
    }
}

/// Draws a panel for every endpoint, one below the other.
fn render_panels(
    area: Rect,
    buffer: &mut Buffer,
    screen: &Screen<'_>,
    panel_height: u16,
    seconds: &RangeInclusive<u64>,
    theme: &Theme,
) {
    let mut columns_of_each = Vec::with_capacity(screen.endpoints.len());
    for endpoint in &screen.endpoints {
        columns_of_each.push(endpoint.history.columns(seconds.clone()));
    }
    // One scale for all panels, and every panel has the same height. A
    // column of the same height then means the same latency everywhere.
    let scale = scale_for(screen.scale_kind, &columns_of_each);

    let mut y = area.y;
    for (position, columns) in columns_of_each.iter().enumerate() {
        let endpoint = &screen.endpoints[position];
        let panel = Panel {
            title: title_of(screen, position, SelectionMarks::Shown),
            note: endpoint.note,
            graph: Graph::Layers(columns),
            summary: endpoint.history.summarize(seconds.clone()),
            deepest_probe: screen.deepest_probe,
        };
        let panel_area = Rect {
            x: area.x,
            y,
            width: area.width,
            height: panel_height,
        };
        panel::render(panel_area, buffer, &panel, scale, theme);
        y += panel_height;
    }
}

/// Draws the compact list: the lines of the endpoints there is room for,
/// the selected one among them.
///
/// Only those lines are worked out. A run may have hundreds of endpoints,
/// and the display is drawn several times a second.
fn render_list(
    area: Rect,
    buffer: &mut Buffer,
    screen: &Screen<'_>,
    seconds: &RangeInclusive<u64>,
    theme: &Theme,
) {
    let endpoint_count = screen.endpoints.len();
    let in_sight = compact_list::rows_in_sight(area.height, screen.selected, endpoint_count);
    let graph_width = compact_list::graph_width(area.width, screen.deepest_probe);
    let graph_seconds = latest_seconds(seconds, graph_width);

    let mut columns_of_each = Vec::with_capacity(in_sight.len());
    for endpoint in &screen.endpoints[in_sight.clone()] {
        columns_of_each.push(endpoint.history.columns(graph_seconds.clone()));
    }
    // One scale for the graphs of all lines in sight, as for panels: a
    // block of the same height then means the same latency in every line.
    let scale = scale_for(screen.scale_kind, &columns_of_each);

    let mut rows = Vec::with_capacity(in_sight.len());
    for (position, columns) in in_sight.clone().zip(columns_of_each) {
        rows.push(Row {
            title: title_of(screen, position, SelectionMarks::Shown),
            columns,
            summary: screen.endpoints[position]
                .history
                .summarize(seconds.clone()),
        });
    }
    let list = List {
        rows,
        first_position: in_sight.start,
        endpoint_count,
        scale,
        deepest_probe: screen.deepest_probe,
    };
    compact_list::render(area, buffer, &list, theme);
}

/// Returns the latest `count` of the given seconds, or all of them if
/// they are fewer.
fn latest_seconds(seconds: &RangeInclusive<u64>, count: u16) -> RangeInclusive<u64> {
    let newest = *seconds.end();
    // With a count of zero the range begins after it ends, which is how a
    // range of this type is empty.
    let oldest = (newest + 1)
        .saturating_sub(u64::from(count))
        .max(*seconds.start());
    oldest..=newest
}

/// Draws the panel of the selected endpoint into the whole of `area`.
///
/// It is the only panel in sight, so its scale is its own. Below a list
/// that means it does not share the scale of the list's graphs. Those are
/// there to compare the endpoints, and the panel is there to show one of
/// them as large as it can.
fn render_selected_panel(
    area: Rect,
    buffer: &mut Buffer,
    screen: &Screen<'_>,
    seconds: &RangeInclusive<u64>,
    theme: &Theme,
) {
    let Some(endpoint) = screen.endpoints.get(screen.selected) else {
        return;
    };
    let columns = endpoint.history.columns(seconds.clone());
    let scale = scale_for(screen.scale_kind, slice::from_ref(&columns));
    let panel = Panel {
        title: title_of(screen, screen.selected, SelectionMarks::Hidden),
        note: endpoint.note,
        graph: Graph::Layers(&columns),
        summary: endpoint.history.summarize(seconds.clone()),
        deepest_probe: screen.deepest_probe,
    };
    panel::render(area, buffer, &panel, scale, theme);
}

/// Draws the panel of the selected endpoint into the whole of `area`, with
/// the heatmap of its deepest probe inside.
///
/// The frame and its figures are those of the layer graph. The median and
/// the 99th percentile in the title are of the same samples that the
/// heatmap shows one by one.
fn render_selected_heatmap(
    area: Rect,
    buffer: &mut Buffer,
    screen: &Screen<'_>,
    seconds: &RangeInclusive<u64>,
    theme: &Theme,
) {
    let Some(endpoint) = screen.endpoints.get(screen.selected) else {
        return;
    };
    // The history says which probe is its deepest. The figures of its
    // summary are of that probe as well, so the frame and the heatmap
    // cannot disagree.
    let deepest_probe = endpoint.history.deepest_probe();
    let mut columns = Vec::new();
    for number in seconds.clone() {
        let column = match endpoint.history.second(number) {
            Some(second) => HeatColumn::from_probe_second(second.probe(deepest_probe.kind())),
            None => HeatColumn::default(),
        };
        columns.push(column);
    }
    let panel = Panel {
        title: title_of(screen, screen.selected, SelectionMarks::Hidden),
        note: endpoint.note,
        graph: Graph::Heatmap(&columns),
        summary: endpoint.history.summarize(seconds.clone()),
        deepest_probe: screen.deepest_probe,
    };
    panel::render(area, buffer, &panel, heatmap::scale_for(&columns), theme);
}

/// Whether the selected endpoint is marked. Where only one endpoint is in
/// sight, there is nothing to tell it apart from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SelectionMarks {
    Shown,
    Hidden,
}

/// Returns the title of an endpoint. `position` is its place in the
/// screen's list, which decides whether it carries the mark of the
/// selection.
fn title_of<'run>(
    screen: &Screen<'run>,
    position: usize,
    selection_marks: SelectionMarks,
) -> EndpointTitle<'run> {
    let endpoint = &screen.endpoints[position];
    let is_selected = position == screen.selected;
    let selection = match (selection_marks, is_selected) {
        (SelectionMarks::Shown, true) => Selection::Selected,
        _ => Selection::NotSelected,
    };
    EndpointTitle {
        label: endpoint.label,
        address: endpoint.address,
        link: endpoint.link,
        slow_layers: endpoint.slow_layers,
        selection,
    }
}

/// Returns the scale for graphs that show the given columns.
fn scale_for(kind: ScaleKind, columns_of_each: &[Vec<Column>]) -> Scale {
    let mut tallest: Option<Duration> = None;
    let mut lowest_band_top: Option<Duration> = None;
    for columns in columns_of_each {
        for column in columns {
            let Some(lowest_segment) = column.segments.first() else {
                continue;
            };
            let height = column.height();
            if tallest.is_none_or(|tallest| height > tallest) {
                tallest = Some(height);
            }
            let band_top = lowest_segment.thickness;
            if lowest_band_top.is_none_or(|lowest_band_top| band_top < lowest_band_top) {
                lowest_band_top = Some(band_top);
            }
        }
    }
    Scale::for_columns(kind, lowest_band_top, tallest)
}

/// Returns the hints for the keys that do something in the present state
/// of the display, in the order they are shown.
fn hints_for(screen: &Screen<'_>, layout: Layout) -> Vec<Hint> {
    let has_several_endpoints = screen.endpoints.len() > 1;
    let mut hints = Vec::new();
    if has_several_endpoints {
        hints.push(Hint::Select);
    }
    // Only a list has more endpoints than are in sight, and so a use for
    // the keys that move by a page.
    if matches!(layout, Layout::Compact { .. }) {
        hints.push(Hint::Page);
    }
    match screen.graph_kind {
        GraphKind::Layers => {
            if has_several_endpoints {
                // Where the terminal shows one endpoint for lack of room,
                // the key changes nothing that can be seen.
                if layout != Layout::Single || screen.focus == Focus::SelectedEndpoint {
                    hints.push(match screen.focus {
                        Focus::AllEndpoints => Hint::Zoom,
                        Focus::SelectedEndpoint => Hint::ZoomBack,
                    });
                }
                hints.push(Hint::Sort);
            }
            hints.push(Hint::Heatmap);
            hints.push(Hint::Scale);
        }
        GraphKind::Heatmap => {
            // The heatmap has a scale of its own, so the key for the scale
            // of the layer graphs is not offered here.
            hints.push(Hint::HeatmapBack);
            if has_several_endpoints {
                hints.push(Hint::Sort);
            }
        }
    }
    hints.push(Hint::Help);
    hints.push(Hint::Quit);
    hints
}

#[cfg(test)]
mod tests {
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;
    use ratatui::style::Color;

    use super::*;
    use crate::endpoint::EndpointId;
    use crate::sample::{ProbeKind, ProbeOutcome, Sample};
    use crate::ui::theme::ColorMode;

    /// The column in which the graph of a panel begins when the panel is as
    /// wide as the terminal: after the line of the frame, a space, the five
    /// characters of a label of the axis, another space and the tick mark.
    const GRAPH_X: u16 = 9;

    fn sample(kind: ProbeKind, second: u64, outcome: ProbeOutcome) -> Sample {
        Sample {
            endpoint: EndpointId(0),
            kind,
            scheduled_at: Duration::from_secs(second),
            sent_late: false,
            outcome,
        }
    }

    fn answered(micros: u64) -> ProbeOutcome {
        ProbeOutcome::Answered {
            latency: Duration::from_micros(micros),
        }
    }

    /// Builds a history in which every one of the given seconds has the
    /// same three medians, in microseconds.
    fn steady_history(
        seconds: RangeInclusive<u64>,
        handshake: u64,
        null: u64,
        getattr: u64,
    ) -> History {
        let mut history = History::new(DeepestProbe::Getattr);
        for second in seconds {
            history.record(&sample(ProbeKind::Handshake, second, answered(handshake)));
            history.record(&sample(ProbeKind::Null, second, answered(null)));
            history.record(&sample(ProbeKind::Getattr, second, answered(getattr)));
        }
        history
    }

    fn view<'run>(
        label: &'run str,
        address: &'run str,
        history: &'run History,
    ) -> EndpointView<'run> {
        EndpointView {
            label,
            address,
            link: Some(LinkState::Up),
            note: None,
            history,
            slow_layers: &[],
        }
    }

    /// Returns a screen of the given endpoints in the state the display
    /// starts in: the first endpoint is selected, all endpoints are in view
    /// as layer graphs on a linear scale, and they are in the order given.
    /// The run reaches GETATTR.
    fn screen_of(endpoints: Vec<EndpointView<'_>>, newest_second: u64) -> Screen<'_> {
        Screen {
            endpoints,
            selected: 0,
            newest_second,
            deepest_probe: DeepestProbe::Getattr,
            focus: Focus::AllEndpoints,
            graph_kind: GraphKind::Layers,
            help_first_line: None,
            scale_kind: ScaleKind::Linear,
            sort_order: SortOrder::AsGiven,
        }
    }

    /// Draws the screen on a test terminal of the given size and returns
    /// what the terminal shows.
    fn draw(screen: &Screen<'_>, width: u16, height: u16, mode: ColorMode) -> Buffer {
        let mut terminal =
            Terminal::new(TestBackend::new(width, height)).expect("a test terminal has no errors");
        let theme = Theme::new(mode);
        terminal
            .draw(|frame| render(frame.area(), frame.buffer_mut(), screen, &theme))
            .expect("a test terminal has no errors");
        terminal.backend().buffer().clone()
    }

    fn rows_of(buffer: &Buffer) -> Vec<String> {
        let area = *buffer.area();
        let mut rows = Vec::new();
        for y in 0..area.height {
            let mut row = String::new();
            for x in 0..area.width {
                row.push_str(buffer[(x, y)].symbol());
            }
            rows.push(row);
        }
        rows
    }

    #[test]
    fn a_slow_rpc_layer_stands_out_next_to_two_healthy_endpoints() {
        // Thirty seconds of data. Two endpoints are healthy: handshake
        // 0.09 ms, NULL 0.14 ms, GETATTR 0.31 ms. On the third, the RPC
        // layer has been slow for the last ten seconds: NULL 0.92 ms and
        // GETATTR 1.10 ms.
        let healthy_one = steady_history(0..=29, 90, 140, 310);
        let healthy_two = steady_history(0..=29, 90, 140, 310);
        let mut slow = steady_history(0..=19, 90, 140, 310);
        for second in 20..=29 {
            slow.record(&sample(ProbeKind::Handshake, second, answered(90)));
            slow.record(&sample(ProbeKind::Null, second, answered(920)));
            slow.record(&sample(ProbeKind::Getattr, second, answered(1100)));
        }
        let mut slow_view = view("10.0.0.3", "10.0.0.3", &slow);
        slow_view.slow_layers = &[Band::Rpc];
        let screen = screen_of(
            vec![
                view("10.0.0.1", "10.0.0.1", &healthy_one),
                view("10.0.0.2", "10.0.0.2", &healthy_two),
                slow_view,
            ],
            29,
        );
        let buffer = draw(&screen, 80, 21, ColorMode::TrueColor);
        let rows = rows_of(&buffer);

        // 18 rows are left for three panels of six rows. The tallest column
        // is 1.10 ms, so the scale tops out at 2 ms and each of the four
        // graph rows is 0.5 ms.
        assert_eq!(
            rows,
            [
                " nfspulse v3/tcp                                          3 endpoints, last 60s ",
                " █ network  █ rpc  █ metadata  × no answer  █ unknown                           ",
                "┏ ▶ 10.0.0.1 ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━ p50 0.31  p99 0.31 ms ┓",
                "┃  1.50 ┤                                                                      ┃",
                "┃  1.00 ┤                                                                      ┃",
                "┃  0.50 ┤                                                                      ┃",
                "┃  0.00 ┤▅▅▅▅▅▅▅▅▅▅▅▅▅▅▅▅▅▅▅▅▅▅▅▅▅▅▅▅▅▅                                        ┃",
                "┗ net 0.09  rpc 0.05  meta 0.17 ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━ loss 0.0% ┛",
                "┌ 10.0.0.2 ───────────────────────────────────────────── p50 0.31  p99 0.31 ms ┐",
                "│  1.50 ┤                                                                      │",
                "│  1.00 ┤                                                                      │",
                "│  0.50 ┤                                                                      │",
                "│  0.00 ┤▅▅▅▅▅▅▅▅▅▅▅▅▅▅▅▅▅▅▅▅▅▅▅▅▅▅▅▅▅▅                                        │",
                "└ net 0.09  rpc 0.05  meta 0.17 ──────────────────────────────────── loss 0.0% ┘",
                "┌ 10.0.0.3 ▲ rpc slow ────────────────────────────────── p50 0.31  p99 1.10 ms ┐",
                "│  1.50 ┤                                                                      │",
                "│  1.00 ┤                    ▂▂▂▂▂▂▂▂▂▂                                        │",
                "│  0.50 ┤                    ▇▇▇▇▇▇▇▇▇▇                                        │",
                "│  0.00 ┤▅▅▅▅▅▅▅▅▅▅▅▅▅▅▅▅▅▅▅▅▁▁▁▁▁▁▁▁▁▁                                        │",
                "└ net 0.09  rpc 0.05  meta 0.17 ──────────────────────────────────── loss 0.0% ┘",
                " ↑↓ select   enter zoom   s sort   h heatmap   l log   ? help   q quit          ",
            ]
        );

        // The slow seconds are mostly RPC color. In the lowest row the
        // network band, 0.09 of 0.5 ms, is the eighth at the bottom and the
        // RPC band is behind it. The row above is RPC up to 0.92 ms, seven
        // eighths, with metadata behind. The top of the column, up to
        // 1.10 ms, is metadata.
        //
        // The panels are six rows high and begin in the rows 2, 8 and 14.
        // The lowest of a panel's four graph rows is four rows below its
        // top. Second 25 is one of the slow ones.
        let theme = Theme::new(ColorMode::TrueColor);
        let (first_top, second_top, third_top): (u16, u16, u16) = (2, 8, 14);
        let slow_x = GRAPH_X + 25;
        let lowest = &buffer[(slow_x, third_top + 4)];
        assert_eq!(lowest.fg, theme.band_color(Band::Network));
        assert_eq!(lowest.bg, theme.band_color(Band::Rpc));
        let middle = &buffer[(slow_x, third_top + 3)];
        assert_eq!(middle.fg, theme.band_color(Band::Rpc));
        assert_eq!(middle.bg, theme.band_color(Band::Metadata));
        let top = &buffer[(slow_x, third_top + 2)];
        assert_eq!(top.fg, theme.band_color(Band::Metadata));
        assert_eq!(top.bg, Color::Reset);

        // The healthy endpoints, drawn on the same scale, stay in the
        // lowest row.
        let healthy = &buffer[(slow_x, first_top + 4)];
        assert_eq!(healthy.symbol(), "▅");
        assert_eq!(healthy.fg, theme.band_color(Band::Metadata));

        // The label and the frame of the slow endpoint have the color of a
        // warning, and the frames of the others have not. The label stands
        // after the corner of the frame, a space, the eight characters of
        // the address and another space.
        let warning = theme.warning_style().fg;
        let label_x = 11;
        assert_eq!(buffer[(label_x, third_top)].symbol(), "▲");
        assert_eq!(Some(buffer[(label_x, third_top)].fg), warning);
        assert_eq!(Some(buffer[(0, third_top)].fg), warning);
        assert_ne!(Some(buffer[(0, second_top)].fg), warning);
    }

    #[test]
    fn a_terminal_that_is_too_small_says_so_instead_of_drawing_garbage() {
        let history = steady_history(0..=5, 90, 140, 310);
        let screen = screen_of(vec![view("10.0.0.1", "10.0.0.1", &history)], 5);
        // One row too low.
        let rows = rows_of(&draw(&screen, 80, 8, ColorMode::TrueColor));
        assert_eq!(rows[0].trim_end(), "nfspulse needs 40x9");
        assert!(rows[1..].iter().all(|row| row.trim().is_empty()));
        // One column too narrow.
        let rows = rows_of(&draw(&screen, 39, 20, ColorMode::TrueColor));
        assert_eq!(rows[0].trim_end(), "nfspulse needs 40x9");
        // Too narrow even for the message.
        let rows = rows_of(&draw(&screen, 8, 2, ColorMode::TrueColor));
        assert_eq!(rows, ["nfspulse", "        "]);
    }

    #[test]
    fn every_terminal_size_is_drawn_without_a_panic() {
        let history = steady_history(0..=70, 90, 140, 310);
        let screen = screen_of(
            vec![
                view("vip (10.0.0.1)", "10.0.0.1", &history),
                view("vip (10.0.0.2)", "10.0.0.2", &history),
            ],
            70,
        );
        for width in 0..90 {
            for height in 0..30 {
                let area = Rect::new(0, 0, width, height);
                let mut buffer = Buffer::empty(area);
                render(area, &mut buffer, &screen, &Theme::new(ColorMode::Ansi16));
            }
        }
    }

    #[test]
    fn the_smallest_supported_terminal_shows_one_whole_panel() {
        let history = steady_history(0..=5, 90, 140, 310);
        let screen = screen_of(vec![view("vip (10.0.0.1)", "10.0.0.1", &history)], 5);
        // The scale tops out at 0.5 ms, so each row is 0.125 ms. The lowest
        // cell is network up to 0.09 ms, six eighths, with RPC behind it.
        // The next is RPC up to 0.14 ms, one eighth, with metadata behind
        // it. The third is metadata up to 0.31 ms, four eighths.
        let rows = rows_of(&draw(&screen, 40, 9, ColorMode::TrueColor));
        assert_eq!(
            rows,
            [
                " nfspulse v3/tcp   1 endpoint, last 29s ",
                " █ net  █ rpc  █ meta  × no answer      ",
                "┌ 10.0.0.1 ───── p50 0.31  p99 0.31 ms ┐",
                "│ 0.375 ┤                              │",
                "│ 0.250 ┤▄▄▄▄▄▄                        │",
                "│ 0.125 ┤▁▁▁▁▁▁                        │",
                "│ 0.000 ┤▆▆▆▆▆▆                        │",
                "└ net 0.09  rpc 0.05 ─────── loss 0.0% ┘",
                " h heatmap   l log   ? help   q quit    ",
            ]
        );
    }

    #[test]
    fn too_many_endpoints_become_a_list_with_the_selected_panel_below() {
        let healthy = steady_history(0..=5, 90, 140, 310);
        let slow = steady_history(0..=5, 90, 920, 1_100);
        let mut endpoints = vec![
            view("10.0.0.1", "10.0.0.1", &healthy),
            view("10.0.0.2", "10.0.0.2", &slow),
            view("10.0.0.3", "10.0.0.3", &healthy),
            view("10.0.0.4", "10.0.0.4", &healthy),
            view("10.0.0.5", "10.0.0.5", &healthy),
        ];
        endpoints[1].slow_layers = &[Band::Rpc];
        let screen = Screen {
            selected: 1,
            ..screen_of(endpoints, 5)
        };
        // 20 rows leave 17 between the legend and the hints. Five panels
        // would need 30. The list takes a row for its heading and one for
        // each endpoint, and the panel of the selected endpoint the rest.
        //
        // The graphs of the list share a scale of 2 ms, on which 0.31 ms
        // is one eighth of a row and 1.10 ms is four.
        //
        // The panel is alone, so its scale is its own: 2 ms on nine rows.
        // The column ends at 1.10 ms, at the top of the fifth row. That
        // row is metadata but for a sliver of RPC, which ends at 0.92 ms.
        let rows = rows_of(&draw(&screen, 80, 20, ColorMode::TrueColor));
        assert_eq!(
            rows,
            [
                " nfspulse v3/tcp                                          5 endpoints, last 60s ",
                " █ network  █ rpc  █ metadata  × no answer  █ unknown                           ",
                "  endpoint                 last 10s       p50    p99    net    rpc   meta   loss",
                "  10.0.0.1                 ▁▁▁▁▁▁        0.31   0.31   0.09   0.05   0.17   0.0%",
                "▶ 10.0.0.2 ▲ rpc slow      ▄▄▄▄▄▄        1.10   1.10   0.09   0.83   0.18   0.0%",
                "  10.0.0.3                 ▁▁▁▁▁▁        0.31   0.31   0.09   0.05   0.17   0.0%",
                "  10.0.0.4                 ▁▁▁▁▁▁        0.31   0.31   0.09   0.05   0.17   0.0%",
                "  10.0.0.5                 ▁▁▁▁▁▁        0.31   0.31   0.09   0.05   0.17   0.0%",
                "┌ 10.0.0.2 ▲ rpc slow ────────────────────────────────── p50 1.10  p99 1.10 ms ┐",
                "│  1.78 ┤                                                                      │",
                "│  1.56 ┤                                                                      │",
                "│  1.33 ┤                                                                      │",
                "│  1.11 ┤                                                                      │",
                "│  0.89 ┤▁▁▁▁▁▁                                                                │",
                "│  0.67 ┤██████                                                                │",
                "│  0.44 ┤██████                                                                │",
                "│  0.22 ┤██████                                                                │",
                "│  0.00 ┤▃▃▃▃▃▃                                                                │",
                "└ net 0.09  rpc 0.83  meta 0.18 ──────────────────────────────────── loss 0.0% ┘",
                " ↑↓ select   enter zoom   s sort   h heatmap   l log   ? help   q quit          ",
            ]
        );
    }

    #[test]
    fn the_graphs_of_the_list_show_the_latest_seconds_on_one_scale_for_the_lines_in_sight() {
        // GETATTR on the first endpoint took 0.31 ms for 25 seconds and has
        // taken 0.45 ms for the last five.
        let mut changing = steady_history(0..=24, 90, 140, 310);
        for second in 25..=29 {
            changing.record(&sample(ProbeKind::Handshake, second, answered(90)));
            changing.record(&sample(ProbeKind::Null, second, answered(140)));
            changing.record(&sample(ProbeKind::Getattr, second, answered(450)));
        }
        let healthy = steady_history(0..=29, 90, 140, 310);
        let very_slow = steady_history(0..=29, 90, 140, 10_000);
        let mut endpoints = vec![view("10.0.0.1", "10.0.0.1", &changing)];
        for _ in 0..7 {
            endpoints.push(view("10.0.0.2", "10.0.0.2", &healthy));
        }
        endpoints.push(view("10.0.0.9", "10.0.0.9", &very_slow));
        let screen = screen_of(endpoints, 29);

        // 13 rows leave ten between the legend and the hints: six for the
        // panel, one for the heading of the list and three for its lines.
        let rows = rows_of(&draw(&screen, 80, 13, ColorMode::TrueColor));
        assert_eq!(
            rows[2],
            "  endpoints 1 to 3 of 9    last 10s       p50    p99    net    rpc   meta   loss"
        );
        // A list of 80 cells has graphs of ten, which begin after the 27
        // cells of the names. They show the last ten of the thirty seconds.
        //
        // The slowest of the three lines in sight reaches 0.45 ms, so the
        // scale of their graphs ends at 0.5 ms: 0.31 ms is five eighths of
        // a row and 0.45 ms is seven. The endpoint that takes 10 ms is not
        // in sight and does not flatten them.
        let graph_of = |row: &str| -> String { row.chars().skip(27).take(10).collect() };
        assert_eq!(graph_of(&rows[3]), "▅▅▅▅▅▇▇▇▇▇");
        assert_eq!(graph_of(&rows[4]), "▅▅▅▅▅▅▅▅▅▅");
        assert_eq!(graph_of(&rows[5]), "▅▅▅▅▅▅▅▅▅▅");
    }

    #[test]
    fn only_a_list_offers_the_page_keys() {
        let history = steady_history(0..=5, 90, 140, 310);
        let endpoints = |count: usize| vec![view("10.0.0.1", "10.0.0.1", &history); count];
        let hints_of = |count: usize, height: u16| -> String {
            let screen = screen_of(endpoints(count), 5);
            let rows = rows_of(&draw(&screen, 100, height, ColorMode::TrueColor));
            rows[usize::from(height) - 1].trim_end().to_string()
        };
        // Nine endpoints on 13 rows are a list.
        assert_eq!(
            hints_of(9, 13),
            " ↑↓ select   pgup/pgdn page   enter zoom   s sort   h heatmap   l log   ? help   q quit"
        );
        // Two endpoints on 15 rows have a panel each, and all are in sight.
        assert_eq!(
            hints_of(2, 15),
            " ↑↓ select   enter zoom   s sort   h heatmap   l log   ? help   q quit"
        );
    }

    #[test]
    fn the_latest_seconds_are_the_end_of_the_seconds_on_screen() {
        assert_eq!(latest_seconds(&(0..=59), 10), 50..=59);
        assert_eq!(latest_seconds(&(100..=159), 60), 100..=159);
        // A run that is younger has fewer seconds.
        assert_eq!(latest_seconds(&(0..=5), 10), 0..=5);
        // A graph without cells shows none of them.
        assert!(latest_seconds(&(0..=59), 0).is_empty());
        assert!(latest_seconds(&(0..=0), 0).is_empty());
    }

    #[test]
    fn the_layout_follows_the_room_there_is() {
        let all = Focus::AllEndpoints;
        // Three endpoints need 18 rows for panels, and 3 more around them.
        assert_eq!(
            layout_for(80, 21, 3, all),
            Some(Layout::Panels { panel_height: 6 })
        );
        assert_eq!(
            layout_for(80, 30, 3, all),
            Some(Layout::Panels { panel_height: 9 })
        );
        // One row less: a list of a heading and three rows, and 8 rows for
        // the panel.
        assert_eq!(
            layout_for(80, 20, 3, all),
            Some(Layout::Compact { list_height: 4 })
        );
        // A long list leaves the panel its six rows and no more.
        assert_eq!(
            layout_for(80, 24, 100, all),
            Some(Layout::Compact { list_height: 15 })
        );
        // 11 rows have room for the panel and a list of one endpoint.
        assert_eq!(
            layout_for(80, 11, 3, all),
            Some(Layout::Compact { list_height: 2 })
        );
        // 10 rows have not, so the selected endpoint is shown alone.
        assert_eq!(layout_for(80, 10, 3, all), Some(Layout::Single));
        assert_eq!(layout_for(80, 9, 3, all), Some(Layout::Single));
        // A row or a column less is too small for anything.
        assert_eq!(layout_for(80, 8, 3, all), None);
        assert_eq!(layout_for(39, 30, 3, all), None);
        // One endpoint always has the whole room, and so has the selected
        // one when the user asks for it.
        assert_eq!(layout_for(80, 30, 1, all), Some(Layout::Single));
        assert_eq!(
            layout_for(80, 30, 3, Focus::SelectedEndpoint),
            Some(Layout::Single)
        );
    }

    #[test]
    fn zooming_shows_the_selected_endpoint_alone_on_its_own_scale() {
        let fast = steady_history(0..=5, 90, 140, 310);
        let slow = steady_history(0..=5, 2_000, 30_000, 73_000);
        let mut screen = Screen {
            focus: Focus::SelectedEndpoint,
            ..screen_of(
                vec![
                    view("fast", "10.0.0.1", &fast),
                    view("slow", "10.0.0.2", &slow),
                ],
                5,
            )
        };
        let rows = rows_of(&draw(&screen, 80, 9, ColorMode::TrueColor));
        assert!(
            rows[0].ends_with("endpoint 1 of 2, last 60s "),
            "{}",
            rows[0]
        );
        // The only panel needs no mark of selection. Next to the slow
        // endpoint the scale would top out at 100 ms. Alone it is 0.5 ms.
        assert!(rows[2].starts_with("┌ fast ──"), "{}", rows[2]);
        assert!(rows[3].starts_with("│ 0.375 ┤"), "{}", rows[3]);
        assert_eq!(
            rows[8].trim_end(),
            " ↑↓ select   enter back   s sort   h heatmap   l log   ? help   q quit"
        );

        screen.selected = 1;
        let rows = rows_of(&draw(&screen, 80, 9, ColorMode::TrueColor));
        assert!(
            rows[0].ends_with("endpoint 2 of 2, last 60s "),
            "{}",
            rows[0]
        );
        assert!(rows[2].starts_with("┌ slow ──"), "{}", rows[2]);
        assert!(rows[3].starts_with("│    75 ┤"), "{}", rows[3]);
    }

    #[test]
    fn a_logarithmic_scale_keeps_a_fast_endpoint_readable_next_to_a_slow_one() {
        let fast = steady_history(0..=5, 90, 140, 310);
        let slow = steady_history(0..=5, 2_000, 30_000, 73_000);
        let screen = Screen {
            scale_kind: ScaleKind::Logarithmic,
            ..screen_of(
                vec![
                    view("fast", "10.0.0.1", &fast),
                    view("slow", "10.0.0.2", &slow),
                ],
                5,
            )
        };
        let rows = rows_of(&draw(&screen, 80, 15, ColorMode::TrueColor));
        assert!(
            rows[0].ends_with("2 endpoints, log scale, last 60s "),
            "{}",
            rows[0]
        );
        // The lowest band ends at 0.09 ms and the tallest column at 73 ms,
        // so the scale runs from 0.01 ms to 100 ms: four powers of ten on
        // four rows. The fast endpoint, a sliver on the linear scale, is a
        // row and a half high. Its lowest row is network, which ends just
        // below 0.1 ms. The row above holds RPC and metadata up to 0.31 ms,
        // which is half a power of ten above 0.1 ms.
        assert!(rows[3].starts_with("┃  10.0 ┤       "), "{}", rows[3]);
        assert!(rows[4].starts_with("┃  1.00 ┤       "), "{}", rows[4]);
        assert!(rows[5].starts_with("┃ 0.100 ┤▄▄▄▄▄▄ "), "{}", rows[5]);
        assert!(rows[6].starts_with("┃ 0.010 ┤██████ "), "{}", rows[6]);
        // The slow endpoint reaches 73 ms, most of the way up the top row.
        // RPC ends at 30 ms, about half way up that row, and metadata is
        // above it. The little that is empty at the top is the smallest of
        // the three and is not drawn.
        assert!(rows[9].starts_with("│  10.0 ┤▄▄▄▄▄▄ "), "{}", rows[9]);
        assert!(rows[12].starts_with("│ 0.010 ┤██████ "), "{}", rows[12]);
    }

    #[test]
    fn the_help_takes_the_place_of_the_endpoints() {
        let history = steady_history(0..=5, 90, 140, 310);
        let mut screen = Screen {
            help_first_line: Some(0),
            ..screen_of(vec![view("vip", "10.0.0.1", &history)], 5)
        };
        let rows = rows_of(&draw(&screen, 80, 12, ColorMode::TrueColor));
        assert_eq!(
            rows[0].trim_end(),
            format!("{:<75}help", " nfspulse v3/tcp")
        );
        assert_eq!(rows[1].trim_end(), " Keys");
        assert_eq!(
            rows[2].trim_end(),
            "   ↑ ↓  or  k j   select the endpoint above or below"
        );
        assert_eq!(rows[11].trim_end(), " ↑↓ scroll   ? back   q quit");
        assert!(rows.iter().all(|row| !row.starts_with('┌')));

        // Scrolled down by thirteen lines, the text starts at its second
        // part.
        screen.help_first_line = Some(13);
        let rows = rows_of(&draw(&screen, 80, 12, ColorMode::TrueColor));
        assert_eq!(rows[1].trim_end(), " The graph");
    }

    #[test]
    fn all_panels_share_the_scale_of_the_tallest_column() {
        let fast = steady_history(0..=5, 90, 140, 310);
        let slow = steady_history(0..=5, 2_000, 30_000, 73_000);
        let screen = screen_of(
            vec![
                view("fast", "10.0.0.1", &fast),
                view("slow", "10.0.0.2", &slow),
            ],
            5,
        );
        let rows = rows_of(&draw(&screen, 80, 15, ColorMode::TrueColor));
        // 73 ms rounds up to a scale of 100 ms, in both panels.
        assert!(rows[3].starts_with("┃    75 ┤"), "{}", rows[3]);
        assert!(rows[9].starts_with("│    75 ┤"), "{}", rows[9]);
        // On that scale the fast endpoint is a sliver, but it is not blank.
        assert!(rows[6].starts_with("┃     0 ┤▁▁▁▁▁▁ "), "{}", rows[6]);
        assert!(rows[10].starts_with("│    50 ┤▇▇▇▇▇▇ "), "{}", rows[10]);
    }

    #[test]
    fn the_graph_fills_from_the_left_and_then_scrolls() {
        // An 80-column terminal has room for the whole window of 60
        // seconds. Only the seconds 100 to 104 have data.
        let history = steady_history(100..=104, 90, 140, 310);
        let screen_at =
            |newest_second: u64| screen_of(vec![view("vip", "10.0.0.1", &history)], newest_second);
        // At second 104 the window is 45 to 104, and the data is at its
        // right end, columns 55 to 59 of the graph.
        let rows = rows_of(&draw(&screen_at(104), 80, 9, ColorMode::TrueColor));
        let graph: String = rows[6]
            .chars()
            .skip(usize::from(GRAPH_X))
            .take(60)
            .collect();
        assert_eq!(graph, format!("{}{}", " ".repeat(55), "▆".repeat(5)));
        // Ten seconds later it has moved ten columns to the left.
        let rows = rows_of(&draw(&screen_at(114), 80, 9, ColorMode::TrueColor));
        let graph: String = rows[6]
            .chars()
            .skip(usize::from(GRAPH_X))
            .take(60)
            .collect();
        assert_eq!(
            graph,
            format!("{}{}{}", " ".repeat(45), "▆".repeat(5), " ".repeat(10))
        );
    }

    #[test]
    fn a_narrow_terminal_shows_fewer_seconds_and_says_how_many() {
        let history = steady_history(0..=59, 90, 140, 310);
        let screen = screen_of(vec![view("vip", "10.0.0.1", &history)], 59);
        // 50 columns less the frame, the axis and the margin leave 39.
        let rows = rows_of(&draw(&screen, 50, 9, ColorMode::TrueColor));
        assert!(rows[0].ends_with("1 endpoint, last 39s "), "{}", rows[0]);
        let columns = rows[6].chars().filter(|&symbol| symbol == '▆').count();
        assert_eq!(columns, 39);
    }

    #[test]
    fn a_title_row_too_short_for_everything_keeps_the_status_whole() {
        let history = steady_history(0..=5, 90, 140, 310);
        let screen = Screen {
            sort_order: SortOrder::WorstFirst,
            ..screen_of(vec![view("vip", "10.0.0.1", &history); 3], 5)
        };
        let title_row =
            |width: u16| rows_of(&draw(&screen, width, 9, ColorMode::TrueColor))[0].clone();
        // Nine rows have room for one endpoint. The status is 39 cells
        // wide, and the title needs 16 and a gap of two.
        assert_eq!(
            title_row(57),
            " nfspulse v3/tcp  endpoint 1 of 3, worst first, last 46s "
        );
        // One column less, and the title is shortened.
        assert_eq!(
            title_row(56),
            " nfspulse        endpoint 1 of 3, worst first, last 45s "
        );
        // Without room for the short title either, there is none.
        assert_eq!(
            title_row(49),
            format!("{:>49}", "endpoint 1 of 3, worst first, last 38s ")
        );
    }

    #[test]
    fn a_status_too_long_for_the_title_row_leaves_out_parts_and_cuts_none() {
        let history = steady_history(0..=5, 90, 140, 310);
        let screen = Screen {
            sort_order: SortOrder::WorstFirst,
            scale_kind: ScaleKind::Logarithmic,
            ..screen_of(vec![view("vip", "10.0.0.1", &history); 3], 5)
        };
        let title_row = rows_of(&draw(&screen, 40, 9, ColorMode::TrueColor))[0].clone();
        // All four parts take 49 cells. The sort order is the first to go.
        assert_eq!(
            title_row,
            format!("{:>40}", "endpoint 1 of 3, log scale, last 29s ")
        );
    }

    #[test]
    fn the_time_that_the_graphs_cover_is_the_last_part_of_the_status_to_go() {
        let parts = || {
            ["3 endpoints", "worst first", "log scale", "last 29s"]
                .map(str::to_string)
                .to_vec()
        };
        assert_eq!(
            join_parts_that_fit(parts(), 45),
            "3 endpoints, worst first, log scale, last 29s"
        );
        assert_eq!(
            join_parts_that_fit(parts(), 44),
            "3 endpoints, log scale, last 29s"
        );
        assert_eq!(join_parts_that_fit(parts(), 31), "3 endpoints, last 29s");
        assert_eq!(join_parts_that_fit(parts(), 20), "last 29s");
    }

    #[test]
    fn without_an_export_the_legend_has_no_metadata() {
        let mut history = History::new(DeepestProbe::Null);
        history.record(&sample(ProbeKind::Handshake, 0, answered(90)));
        history.record(&sample(ProbeKind::Null, 0, answered(140)));
        let screen = Screen {
            deepest_probe: DeepestProbe::Null,
            ..screen_of(vec![view("vip", "10.0.0.1", &history)], 0)
        };
        let rows = rows_of(&draw(&screen, 80, 9, ColorMode::TrueColor));
        assert_eq!(
            rows[1].trim_end(),
            " █ network  █ rpc  × no answer  █ unknown"
        );
        assert!(rows[7].starts_with("└ net 0.09  rpc 0.05 ─"), "{}", rows[7]);
    }

    #[test]
    fn without_color_the_legend_shows_the_character_of_each_band() {
        let history = steady_history(0..=5, 90, 140, 310);
        let screen = screen_of(vec![view("vip", "10.0.0.1", &history)], 5);
        let buffer = draw(&screen, 80, 9, ColorMode::Monochrome);
        let rows = rows_of(&buffer);
        assert_eq!(
            rows[1].trim_end(),
            " ░ network  ▒ rpc  ▓ metadata  × no answer  ? unknown"
        );
        // Four rows over a scale of 0.5 ms are 0.125 ms each. Network ends
        // at 0.09 ms and fills most of the lowest row. The second row is
        // nearly all metadata. The third row is a little less than half
        // metadata, which is not enough to show it.
        assert!(rows[6].starts_with("│ 0.000 ┤░░░░░░ "), "{}", rows[6]);
        assert!(rows[5].starts_with("│ 0.125 ┤▓▓▓▓▓▓ "), "{}", rows[5]);
        for cell in buffer.content() {
            assert_eq!(cell.fg, Color::Reset);
            assert_eq!(cell.bg, Color::Reset);
        }
    }

    /// Builds the history of an endpoint whose GETATTR probes take about
    /// 0.3 ms, ten in each of the seconds 0 to 5. One probe of second 3
    /// took 45 ms, and half the probes of second 4 were lost.
    fn history_with_a_tail() -> History {
        let mut history = History::new(DeepestProbe::Getattr);
        for second in 0..=5 {
            history.record(&sample(ProbeKind::Handshake, second, answered(90)));
            for probe in 0..10 {
                history.record(&sample(ProbeKind::Null, second, answered(140)));
                let outcome = match (second, probe) {
                    (3, 9) => answered(45_000),
                    (4, 5..) => ProbeOutcome::Lost,
                    _ => answered(300 + probe),
                };
                history.record(&sample(ProbeKind::Getattr, second, outcome));
            }
        }
        history
    }

    /// Returns a row of a panel without the right side of its frame and
    /// the empty cells before it.
    fn without_frame_end(row: &str) -> &str {
        row.trim_end_matches('│').trim_end()
    }

    fn heatmap_screen<'run>(history: &'run History, other: &'run History) -> Screen<'run> {
        Screen {
            graph_kind: GraphKind::Heatmap,
            ..screen_of(
                vec![
                    view("vip1", "10.0.0.1", history),
                    view("vip2", "10.0.0.2", other),
                ],
                5,
            )
        }
    }

    #[test]
    fn the_heatmap_shows_one_slow_probe_that_the_medians_hide() {
        let history = history_with_a_tail();
        let other = steady_history(0..=5, 90, 140, 310);
        let screen = heatmap_screen(&history, &other);
        let buffer = draw(&screen, 80, 12, ColorMode::TrueColor);
        let rows = rows_of(&buffer);

        // The selected endpoint is alone, though the user had all in view.
        assert_eq!(
            rows[0],
            format!(
                "{:<45}{}",
                " nfspulse v3/tcp", "endpoint 1 of 2, heatmap, last 60s "
            )
        );
        assert_eq!(
            rows[1].trim_end(),
            " ░▒▓█ few to many GETATTR probes in a second  × no answer"
        );
        // The median of the minute is that of a healthy endpoint. The slow
        // probe is in the 99th percentile, and in a cell of its own.
        assert_eq!(
            rows[2],
            "┌ vip1 ──────────────────────────────────────────────── p50 0.30  p99 45.00 ms ┐"
        );
        // The samples lie between 0.3 and 45 ms, so the scale runs from 0.1
        // to 100 ms: three powers of ten on six rows, half a power to a row.
        let mut graph = Vec::new();
        for row in &rows[3..10] {
            graph.push(without_frame_end(row));
        }
        assert_eq!(
            graph,
            [
                "│     × ┤    ▒", // second 4: five probes without an answer
                "│  31.6 ┤   ░",  // second 3: the probe that took 45 ms
                "│  10.0 ┤",
                "│  3.16 ┤",
                "│  1.00 ┤",
                "│ 0.316 ┤",
                "│ 0.100 ┤████▒█", // ten probes, nine in second 3, five in 4
            ]
        );
        assert_eq!(
            rows[11].trim_end(),
            " ↑↓ select   h back   s sort   ? help   q quit"
        );

        // The probes without an answer have the color of a lost probe, and
        // the cells of the scale the terminal's own color. Row 3 counts the
        // probes without an answer, and row 4 holds the slow probe. The
        // mark on the axis is the last character of its label, with a space
        // and the tick mark between it and the graph.
        let theme = Theme::new(ColorMode::TrueColor);
        let mark_x = GRAPH_X - 3;
        assert_eq!(buffer[(mark_x, 3)].symbol(), "×");
        assert_eq!(Some(buffer[(mark_x, 3)].fg), theme.lost_style().fg);
        let (second_3_x, second_4_x) = (GRAPH_X + 3, GRAPH_X + 4);
        assert_eq!(Some(buffer[(second_4_x, 3)].fg), theme.lost_style().fg);
        assert_eq!(buffer[(second_3_x, 4)].fg, Color::Reset);
    }

    #[test]
    fn the_heatmap_looks_the_same_without_color() {
        let history = history_with_a_tail();
        let other = steady_history(0..=5, 90, 140, 310);
        let screen = heatmap_screen(&history, &other);
        let colored = draw(&screen, 80, 12, ColorMode::TrueColor);
        let plain = draw(&screen, 80, 12, ColorMode::Monochrome);
        assert_eq!(rows_of(&colored), rows_of(&plain));
        for cell in plain.content() {
            assert_eq!(cell.fg, Color::Reset);
        }
    }

    #[test]
    fn the_heatmap_of_a_run_without_an_export_is_of_the_null_probes() {
        let mut history = History::new(DeepestProbe::Null);
        for second in 0..=5 {
            history.record(&sample(ProbeKind::Handshake, second, answered(90)));
            history.record(&sample(ProbeKind::Null, second, answered(140)));
        }
        let screen = Screen {
            deepest_probe: DeepestProbe::Null,
            graph_kind: GraphKind::Heatmap,
            ..screen_of(vec![view("vip1", "10.0.0.1", &history)], 5)
        };
        let rows = rows_of(&draw(&screen, 60, 9, ColorMode::TrueColor));
        assert_eq!(
            rows[0],
            format!(
                "{:<30}{}",
                " nfspulse v3/tcp", "1 endpoint, heatmap, last 49s "
            )
        );
        assert_eq!(
            rows[1].trim_end(),
            " ░▒▓█ few to many NULL probes in a second  × no answer"
        );
        // One probe a second at 0.14 ms: a scale of one power of ten, on
        // the three rows a panel of the smallest height has for it.
        assert_eq!(without_frame_end(&rows[3]), "│     × ┤");
        assert_eq!(without_frame_end(&rows[4]), "│ 0.464 ┤");
        assert_eq!(without_frame_end(&rows[5]), "│ 0.215 ┤");
        assert_eq!(without_frame_end(&rows[6]), "│ 0.100 ┤██████");
        // With one endpoint there is nothing to select or to sort.
        assert_eq!(rows[8].trim_end(), " h back   ? help   q quit");
    }
}
