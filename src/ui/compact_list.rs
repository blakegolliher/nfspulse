//! The compact list: one line for each endpoint, with its name, its last
//! seconds as a graph of one row, and its figures.
//!
//! ```text
//!   endpoint             last 20s                p50    p99    net    rpc   meta   loss
//! ▶ 10.0.0.3 ▲ rpc slow  ▂▂▂▂▂▂▂▂▂▂▇▇█▇▇▇▇█▇▇   1.10   4.80   0.09   0.83   0.18   0.0%
//!   10.0.0.1             ▂▂▂▂▂▂▂▂▂▂▂▂▂▂▂▂▂▂▂▂   0.31   0.42   0.09   0.05   0.17   0.0%
//! ```
//!
//! The display switches to this list when there are too many endpoints to
//! give each a panel. The panel of the selected endpoint is drawn below it.
//! The line of that endpoint is lit up: its name and its figures have their
//! two colors exchanged.
//!
//! The graph of a line is a [`sparkline`]. All of them share one scale, so
//! that a slow endpoint looks slow next to the others. The figures of a line
//! cover all the time on screen. Its graph shows the latest of those
//! seconds, as many as it has cells, and the heading above the graphs says
//! how many that is.
//!
//! A list with more lines than rows scrolls. Its caller asks
//! [`rows_in_sight`] which lines there is room for and passes only those,
//! so drawing costs the same however many endpoints there are.

use std::ops::Range;

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Style;

use crate::history::{Band, Column, WINDOW_SECONDS, WindowSummary};
use crate::output::NOT_AVAILABLE;
use crate::sample::DeepestProbe;
use crate::ui::endpoint_title;
use crate::ui::endpoint_title::{EndpointTitle, Selection};
use crate::ui::panel;
use crate::ui::scale::Scale;
use crate::ui::sparkline;
use crate::ui::theme::{SELECTED_LINE_MODIFIER, Theme};

/// Width of one column of figures: six characters, as in `123.45` or
/// `100.0%`, and a space before them.
const FIGURE_WIDTH: u16 = 7;

/// Width the name of an endpoint should have at least. An IPv4 address with
/// the mark of the selection and the mark of a state fits.
const MIN_NAME_WIDTH: u16 = 20;

/// Width the names get before the graphs get more than their smallest
/// width. An IPv4 address with the mark of the selection and one slow layer
/// named in words fits, as in `▶ 255.255.255.255 ▲ meta slow`.
const NAME_WIDTH_WITH_STATE: u16 = 30;

/// Fewest seconds a graph is drawn for. A list with less room has none.
const MIN_GRAPH_WIDTH: u16 = 10;

/// Most seconds a graph shows: as many as the display keeps, which are
/// few enough for a `u16`.
const MAX_GRAPH_WIDTH: u16 = WINDOW_SECONDS as u16;

/// Cells left empty between a graph and the figures. Left of the graph,
/// the name ends with an empty cell of its own.
const GRAPH_MARGIN: u16 = 1;

/// Rows the heading takes at the top of the list.
const HEADING_HEIGHT: u16 = 1;

/// Rows the list needs at least: its heading and one endpoint.
pub const MIN_HEIGHT: u16 = HEADING_HEIGHT + 1;

/// One line of the list.
#[derive(Debug, Clone)]
pub struct Row<'run> {
    /// The endpoint's name and state.
    pub title: EndpointTitle<'run>,
    /// The latest seconds of the endpoint, oldest first, for the graph of
    /// the line: no more of them than [`graph_width`] has cells.
    pub columns: Vec<Column>,
    /// The endpoint's figures for the time on screen.
    pub summary: WindowSummary,
}

/// Everything the list shows.
#[derive(Debug, Clone)]
pub struct List<'run> {
    /// The lines in sight, from the top; see [`rows_in_sight`].
    pub rows: Vec<Row<'run>>,
    /// The position of the first of `rows` among the lines of all
    /// endpoints.
    pub first_position: usize,
    /// How many endpoints there are, in sight or not.
    pub endpoint_count: usize,
    /// Which latencies the bottom and the top of every graph stand for.
    pub scale: Scale,
    /// The deepest probe of the run. Only a run that reaches GETATTR has
    /// a column for the metadata layer.
    pub deepest_probe: DeepestProbe,
}

/// A column of figures.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Figure {
    Median,
    Percentile99,
    Network,
    Rpc,
    Metadata,
    Loss,
}

impl Figure {
    fn heading(self) -> &'static str {
        match self {
            Self::Median => "p50",
            Self::Percentile99 => "p99",
            Self::Network => Band::Network.short_name(),
            Self::Rpc => Band::Rpc.short_name(),
            Self::Metadata => Band::Metadata.short_name(),
            Self::Loss => "loss",
        }
    }

    fn value(self, summary: &WindowSummary) -> String {
        match self {
            Self::Median => panel::format_latency(summary.median),
            Self::Percentile99 => panel::format_latency(summary.percentile_99),
            Self::Network => panel::format_latency(summary.layers.network),
            Self::Rpc => panel::format_latency(summary.layers.rpc),
            Self::Metadata => panel::format_latency(summary.layers.metadata),
            Self::Loss => match summary.loss_percent() {
                Some(percent) => format!("{percent:.1}%"),
                None => NOT_AVAILABLE.to_string(),
            },
        }
    }
}

/// How the width of the list is divided. From the left, a line has the
/// name, the graph, an empty margin if there is a graph, and the figures.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Division {
    /// Width of the names, with the empty cell that ends them.
    name_width: u16,
    /// Width of the graphs. It is zero if there is no room for them.
    graph_width: u16,
    /// The columns of figures.
    figures: Vec<Figure>,
}

impl Division {
    /// Divides a list `width` cells wide.
    ///
    /// The figures are settled first, and the graphs get what the figures
    /// and the shortest name leave. So a graph never costs a figure.
    fn of(width: u16, deepest_probe: DeepestProbe) -> Self {
        let figures = figures_for(width, deepest_probe);
        let left_of_figures = width.saturating_sub(figures_width(&figures));
        let graph_width = graph_width_beside_names(left_of_figures);
        let margin = if graph_width > 0 { GRAPH_MARGIN } else { 0 };
        Self {
            name_width: left_of_figures.saturating_sub(graph_width + margin),
            graph_width,
            figures,
        }
    }

    /// Returns the cells of the graph in the row `y` of a list drawn into
    /// `area`.
    fn graph_area(&self, area: Rect, y: u16) -> Rect {
        Rect {
            x: area.x + self.name_width,
            y,
            width: self.graph_width,
            height: 1,
        }
    }

    /// Returns the column in which the figures begin in a list drawn into
    /// `area`.
    fn figures_x(&self, area: Rect) -> u16 {
        area.right()
            .saturating_sub(figures_width(&self.figures))
            .max(area.x)
    }
}

/// Returns the columns of figures for a list `width` cells wide.
///
/// A narrow list drops the layers first, because a slow layer is also named
/// in words next to the endpoint, and then the 99th percentile. The median
/// and the loss are what the list is sorted by, so they stay.
fn figures_for(width: u16, deepest_probe: DeepestProbe) -> Vec<Figure> {
    let leaves_room_for_the_name =
        |figures: &[Figure]| width >= MIN_NAME_WIDTH + figures_width(figures);

    let mut everything = vec![
        Figure::Median,
        Figure::Percentile99,
        Figure::Network,
        Figure::Rpc,
    ];
    if deepest_probe == DeepestProbe::Getattr {
        everything.push(Figure::Metadata);
    }
    everything.push(Figure::Loss);
    if leaves_room_for_the_name(&everything) {
        return everything;
    }

    let without_layers = vec![Figure::Median, Figure::Percentile99, Figure::Loss];
    if leaves_room_for_the_name(&without_layers) {
        return without_layers;
    }
    vec![Figure::Median, Figure::Loss]
}

/// Returns the width that the given columns of figures take together.
fn figures_width(figures: &[Figure]) -> u16 {
    // There are six columns at most.
    FIGURE_WIDTH * u16::try_from(figures.len()).unwrap_or(u16::MAX)
}

/// Returns the width of the graphs when names and graphs have `room` cells
/// between them.
///
/// The room goes to whichever needs it most, in this order:
///
/// 1. The names, up to [`MIN_NAME_WIDTH`]. Below that and the smallest
///    graph, there are no graphs.
/// 2. The graphs, up to [`MIN_GRAPH_WIDTH`].
/// 3. The names, up to [`NAME_WIDTH_WITH_STATE`].
/// 4. The graphs, up to [`MAX_GRAPH_WIDTH`].
/// 5. The names.
fn graph_width_beside_names(room: u16) -> u16 {
    let beside_shortest_name = room.saturating_sub(MIN_NAME_WIDTH + GRAPH_MARGIN);
    if beside_shortest_name < MIN_GRAPH_WIDTH {
        return 0;
    }
    let beside_name_with_state = room.saturating_sub(NAME_WIDTH_WITH_STATE + GRAPH_MARGIN);
    beside_name_with_state
        .clamp(MIN_GRAPH_WIDTH, MAX_GRAPH_WIDTH)
        .min(beside_shortest_name)
}

/// Returns how many seconds the graph of each line shows in a list `width`
/// cells wide: one for each of its cells. It is zero if the list has no
/// room for graphs.
pub fn graph_width(width: u16, deepest_probe: DeepestProbe) -> u16 {
    Division::of(width, deepest_probe).graph_width
}

/// Returns the positions of the lines that a list `height` rows high shows
/// of `row_count` lines, so that the line at `selected` is among them.
pub fn rows_in_sight(height: u16, selected: usize, row_count: usize) -> Range<usize> {
    let visible = usize::from(height.saturating_sub(HEADING_HEIGHT));
    let first = first_visible_row(selected, row_count, visible);
    first..(first + visible).min(row_count)
}

/// Returns the position of the first row to show, so that the selected row
/// is in sight when only `visible` of `row_count` rows fit. The selected
/// row is kept near the middle, and the list never scrolls past its ends.
fn first_visible_row(selected: usize, row_count: usize, visible: usize) -> usize {
    let last_possible_start = row_count.saturating_sub(visible);
    selected
        .saturating_sub(visible / 2)
        .min(last_possible_start)
}

/// Draws the list into `area`: a heading, then the lines.
///
/// If the list holds fewer lines than there are endpoints, the heading
/// says which ones these are.
pub fn render(area: Rect, buffer: &mut Buffer, list: &List<'_>, theme: &Theme) {
    if area.height < MIN_HEIGHT || area.width == 0 {
        return;
    }
    let division = Division::of(area.width, list.deepest_probe);
    render_heading(area, buffer, list, &division, theme);

    let rows_below_heading = area.y + HEADING_HEIGHT..area.bottom();
    for (y, row) in rows_below_heading.zip(&list.rows) {
        render_row(area, y, buffer, row, &division, list.scale, theme);
    }
}

/// Returns the words of the heading that stand above the names, for a
/// room of `room` cells. If the list holds fewer lines than there are
/// endpoints, the words say which ones these are.
///
/// A number that is cut off reads as another number. So where the room is
/// too short, the heading gives up its word first and keeps the numbers,
/// and where it is too short for them, it says nothing about them.
fn heading_text(list: &List<'_>, room: u16) -> String {
    // The heading starts in the column of the names, which leave room in
    // front for the mark of the selection.
    let indent = " ".repeat(usize::from(endpoint_title::SELECTED_MARK_WIDTH));
    let plain = format!("{indent}endpoint");
    let endpoint_count = list.endpoint_count;
    if list.rows.len() >= endpoint_count {
        return plain;
    }
    let first = list.first_position + 1;
    let last = list.first_position + list.rows.len();
    let numbers = format!("{first} to {last} of {endpoint_count}");
    let candidates = [
        format!("{indent}endpoints {numbers}"),
        format!("{indent}{numbers}"),
    ];
    for candidate in candidates {
        if candidate.chars().count() <= usize::from(room) {
            return candidate;
        }
    }
    plain
}

/// Draws the heading in the top row of `area`: above the names which
/// endpoints these are, above the graphs how many seconds they show, and
/// above each column of figures what the column holds.
fn render_heading(
    area: Rect,
    buffer: &mut Buffer,
    list: &List<'_>,
    division: &Division,
    theme: &Theme,
) {
    buffer.set_stringn(
        area.x,
        area.y,
        heading_text(list, division.name_width),
        usize::from(division.name_width),
        theme.muted_style(),
    );

    if division.graph_width > 0 {
        let graph_area = division.graph_area(area, area.y);
        buffer.set_stringn(
            graph_area.x,
            graph_area.y,
            format!("last {}s", division.graph_width),
            usize::from(graph_area.width),
            theme.muted_style(),
        );
    }

    let mut x = division.figures_x(area);
    for figure in &division.figures {
        write_figure(buffer, x, area.y, figure.heading(), theme.muted_style());
        x += FIGURE_WIDTH;
    }
}

/// Draws one endpoint in row `y`: its title, its graph on `scale`, and its
/// value in each column of figures.
fn render_row(
    area: Rect,
    y: u16,
    buffer: &mut Buffer,
    row: &Row<'_>,
    division: &Division,
    scale: Scale,
    theme: &Theme,
) {
    // The title of the selected row begins with the mark. The other rows
    // are indented by its width, so that all names start in the same column.
    let indent = match row.title.selection {
        Selection::Selected => 0,
        Selection::NotSelected => endpoint_title::SELECTED_MARK_WIDTH,
    };
    // One cell stays free between the name and what follows it.
    let room = division.name_width.saturating_sub(indent + 1);
    let title = row.title.line(room, theme);
    buffer.set_line(area.x + indent, y, &title, room);

    let graph_area = division.graph_area(area, y);
    sparkline::render(graph_area, buffer, &row.columns, scale, theme);

    let mut x = division.figures_x(area);
    for figure in &division.figures {
        let style = if *figure == Figure::Loss && row.summary.lost > 0 {
            theme.lost_style()
        } else {
            Style::new()
        };
        write_figure(buffer, x, y, &figure.value(&row.summary), style);
        x += FIGURE_WIDTH;
    }

    if row.title.is_selected() {
        light_up_row(area, y, buffer, division);
    }
}

/// Lights up the line of the selected endpoint in row `y`: the name and
/// the figures, and with them the whole row if there is no graph.
///
/// A graph and the empty cell on either side of it are left as they are.
/// With its two colors exchanged, a block would show the latency as a gap
/// that hangs from the top of the row.
fn light_up_row(area: Rect, y: u16, buffer: &mut Buffer, division: &Division) {
    let lit = Style::new().add_modifier(SELECTED_LINE_MODIFIER);
    let row = Rect {
        y,
        height: 1,
        ..area
    };
    if division.graph_width == 0 {
        buffer.set_style(row, lit);
        return;
    }
    let name = Rect {
        width: division.name_width.saturating_sub(1),
        ..row
    };
    let figures_x = division.figures_x(area);
    let figures = Rect {
        x: figures_x,
        width: area.right().saturating_sub(figures_x),
        ..row
    };
    buffer.set_style(name, lit);
    buffer.set_style(figures, lit);
}

/// Writes a heading or a value at the right edge of the column of figures
/// that begins at `x`.
fn write_figure(buffer: &mut Buffer, x: u16, y: u16, text: &str, style: Style) {
    let width = usize::from(FIGURE_WIDTH);
    buffer.set_string(x, y, format!("{text:>width$}"), style);
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;
    use crate::event::LinkState;
    use crate::history::{Band, Segment};
    use crate::statistics::Layers;
    use crate::ui::theme::ColorMode;

    /// The scale of the graphs in these tests: linear, from zero to 2 ms.
    const SCALE: Scale = Scale::Linear {
        top: Duration::from_millis(2),
    };

    fn micros(value: u64) -> Duration {
        Duration::from_micros(value)
    }

    fn summary(network: u64, rpc: u64, metadata: u64, percentile_99: u64) -> WindowSummary {
        WindowSummary {
            median: Some(micros(network + rpc + metadata)),
            percentile_99: Some(micros(percentile_99)),
            layers: Layers {
                network: Some(micros(network)),
                rpc: Some(micros(rpc)),
                metadata: Some(micros(metadata)),
            },
            probes: 1000,
            lost: 0,
            error_replies: 0,
        }
    }

    /// A line without seconds to draw, so its graph stays empty.
    fn row<'run>(address: &'run str, summary: WindowSummary) -> Row<'run> {
        Row {
            title: EndpointTitle {
                label: address,
                address,
                link: Some(LinkState::Up),
                slow_layers: &[],
                selection: Selection::NotSelected,
            },
            columns: Vec::new(),
            summary,
        }
    }

    /// The column of a second with the given layers, in microseconds.
    fn column(network: u64, rpc: u64, metadata: u64) -> Column {
        let segment = |band: Band, thickness: u64| Segment {
            band,
            thickness: micros(thickness),
        };
        Column {
            segments: vec![
                segment(Band::Network, network),
                segment(Band::Rpc, rpc),
                segment(Band::Metadata, metadata),
            ],
            is_unanswered: false,
        }
    }

    /// Draws the list as [`draw_buffer`] does and returns the rows of text.
    fn draw(rows: &[Row<'_>], selected: usize, width: u16, height: u16) -> Vec<String> {
        rows_of(&draw_buffer(
            rows,
            selected,
            width,
            height,
            DeepestProbe::Getattr,
        ))
    }

    /// Draws the list of a run whose endpoints have the lines `rows` into a
    /// buffer of the given size, as the display does: the line at
    /// `selected` carries the mark of the selection, and the list is given
    /// the lines that [`rows_in_sight`] names.
    fn draw_buffer(
        rows: &[Row<'_>],
        selected: usize,
        width: u16,
        height: u16,
        deepest_probe: DeepestProbe,
    ) -> Buffer {
        let area = Rect::new(0, 0, width, height);
        let mut buffer = Buffer::empty(area);
        let mut rows = rows.to_vec();
        rows[selected].title.selection = Selection::Selected;
        let in_sight = rows_in_sight(height, selected, rows.len());
        let list = List {
            rows: rows[in_sight.clone()].to_vec(),
            first_position: in_sight.start,
            endpoint_count: rows.len(),
            scale: SCALE,
            deepest_probe,
        };
        render(area, &mut buffer, &list, &Theme::new(ColorMode::TrueColor));
        buffer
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
    fn each_endpoint_is_one_line_of_figures_under_a_heading() {
        let mut slow = row("10.0.0.3", summary(90, 830, 180, 4_800));
        slow.title.slow_layers = &[Band::Rpc];
        let rows = [slow, row("10.0.0.1", summary(90, 50, 170, 420))];
        assert_eq!(
            draw(&rows, 0, 72, 3),
            [
                "  endpoint                        p50    p99    net    rpc   meta   loss",
                "▶ 10.0.0.3 ▲ rpc slow            1.10   4.80   0.09   0.83   0.18   0.0%",
                "  10.0.0.1                       0.31   0.42   0.09   0.05   0.17   0.0%",
            ]
        );
    }

    #[test]
    fn a_list_with_room_shows_the_last_seconds_of_each_endpoint_as_a_graph() {
        // The RPC layer of one endpoint became slow five seconds ago.
        let mut slow = row("10.0.0.3", summary(90, 830, 180, 4_800));
        slow.title.slow_layers = &[Band::Rpc];
        slow.columns = [vec![column(90, 50, 170); 5], vec![column(90, 830, 180); 5]].concat();
        let mut healthy = row("10.0.0.1", summary(90, 50, 170, 420));
        healthy.columns = vec![column(90, 50, 170); 10];

        // 80 cells are 42 of figures, 27 for the names, 10 of graph and
        // one between the graph and the figures. On a scale of 2 ms,
        // 0.31 ms is one eighth of a row and 1.10 ms is four.
        let buffer = draw_buffer(&[slow, healthy], 0, 80, 3, DeepestProbe::Getattr);
        assert_eq!(
            rows_of(&buffer),
            [
                "  endpoint                 last 10s       p50    p99    net    rpc   meta   loss",
                "▶ 10.0.0.3 ▲ rpc slow      ▁▁▁▁▁▄▄▄▄▄    1.10   4.80   0.09   0.83   0.18   0.0%",
                "  10.0.0.1                 ▁▁▁▁▁▁▁▁▁▁    0.31   0.42   0.09   0.05   0.17   0.0%",
            ]
        );

        // A block has the color of the band that is most of its second.
        let theme = Theme::new(ColorMode::TrueColor);
        assert_eq!(buffer[(27, 1)].fg, theme.band_color(Band::Metadata));
        assert_eq!(buffer[(36, 1)].fg, theme.band_color(Band::Rpc));
    }

    #[test]
    fn a_young_run_fills_the_graphs_from_the_left() {
        let mut young = row("10.0.0.1", summary(90, 50, 170, 420));
        young.columns = vec![column(90, 50, 170); 3];
        let lines = draw(&[young], 0, 80, 2);
        assert_eq!(
            lines[1],
            "▶ 10.0.0.1                 ▁▁▁           0.31   0.42   0.09   0.05   0.17   0.0%"
        );
    }

    #[test]
    fn names_and_graphs_take_the_room_in_turn() {
        // No graph until the shortest name, the margin and the smallest
        // graph fit.
        assert_eq!(graph_width_beside_names(0), 0);
        assert_eq!(graph_width_beside_names(30), 0);
        assert_eq!(graph_width_beside_names(31), 10);
        // The names grow to the width that holds a state in words.
        assert_eq!(graph_width_beside_names(41), 10);
        // Then the graphs grow until they show every second there is.
        assert_eq!(graph_width_beside_names(42), 11);
        assert_eq!(graph_width_beside_names(91), 60);
        // What is left after that is for the names.
        assert_eq!(graph_width_beside_names(200), 60);

        let name_width_of = |width: u16| Division::of(width + 42, DeepestProbe::Getattr).name_width;
        assert_eq!(name_width_of(30), 30);
        assert_eq!(name_width_of(31), 20);
        assert_eq!(name_width_of(41), 30);
        assert_eq!(name_width_of(91), 30);
        assert_eq!(name_width_of(200), 139);
    }

    #[test]
    fn the_caller_learns_how_many_seconds_a_graph_shows() {
        // With an export there are six columns of figures, 42 cells.
        assert_eq!(graph_width(72, DeepestProbe::Getattr), 0);
        assert_eq!(graph_width(80, DeepestProbe::Getattr), 10);
        assert_eq!(graph_width(120, DeepestProbe::Getattr), 47);
        assert_eq!(graph_width(200, DeepestProbe::Getattr), 60);
        // Without one there are five, and the graph gets the seven cells.
        assert_eq!(graph_width(120, DeepestProbe::Null), 54);
    }

    #[test]
    fn a_narrow_list_drops_the_layers_and_then_the_high_percentile() {
        let rows = [row("10.0.0.1", summary(90, 50, 170, 420))];
        // Six columns of figures, seven cells each, and a name of 20 need
        // 62 cells.
        assert_eq!(
            draw(&rows, 0, 62, 2)[0],
            format!(
                "{:<20}{:>7}{:>7}{:>7}{:>7}{:>7}{:>7}",
                "  endpoint", "p50", "p99", "net", "rpc", "meta", "loss"
            )
        );
        // With one cell less the layers go. Their room is enough for the
        // smallest graph, and the name gets the rest.
        assert_eq!(
            draw(&rows, 0, 61, 2),
            [
                format!(
                    "{:<29}{:<11}{:>7}{:>7}{:>7}",
                    "  endpoint", "last 10s", "p50", "p99", "loss"
                ),
                format!(
                    "{:<29}{:<11}{:>7}{:>7}{:>7}",
                    "▶ 10.0.0.1", "", "0.31", "0.42", "0.0%"
                ),
            ]
        );
        // Three columns and a name of 20 need 41 cells.
        assert_eq!(
            draw(&rows, 0, 40, 2),
            [
                format!("{:<26}{:>7}{:>7}", "  endpoint", "p50", "loss"),
                format!("{:<26}{:>7}{:>7}", "▶ 10.0.0.1", "0.31", "0.0%"),
            ]
        );
    }

    #[test]
    fn without_an_export_there_is_no_metadata_column() {
        let rows = [row("10.0.0.1", summary(90, 50, 0, 200))];
        let buffer = draw_buffer(&rows, 0, 60, 2, DeepestProbe::Null);
        assert_eq!(
            rows_of(&buffer)[0],
            format!(
                "{:<25}{:>7}{:>7}{:>7}{:>7}{:>7}",
                "  endpoint", "p50", "p99", "net", "rpc", "loss"
            )
        );
    }

    #[test]
    fn a_long_list_scrolls_to_keep_the_selected_endpoint_in_sight() {
        let addresses: Vec<String> = (1..=9).map(|last| format!("10.0.0.{last}")).collect();
        let mut rows = Vec::new();
        for address in &addresses {
            rows.push(row(address, summary(90, 50, 170, 420)));
        }
        // A list of 40 cells has two columns of figures, which leave 26
        // cells for the names.
        let names = |selected: usize| -> Vec<String> {
            let mut names = Vec::new();
            for line in draw(&rows, selected, 40, 4) {
                let name: String = line.chars().take(26).collect();
                names.push(name.trim_end().to_string());
            }
            names
        };
        // Three of nine rows fit. At the top the list starts with the first.
        assert_eq!(
            names(0),
            [
                "  endpoints 1 to 3 of 9",
                "▶ 10.0.0.1",
                "  10.0.0.2",
                "  10.0.0.3"
            ]
        );
        // Further down, the selected endpoint is in the middle.
        assert_eq!(
            names(4),
            [
                "  endpoints 4 to 6 of 9",
                "  10.0.0.4",
                "▶ 10.0.0.5",
                "  10.0.0.6"
            ]
        );
        // At the end the list stops with the last.
        assert_eq!(
            names(8),
            [
                "  endpoints 7 to 9 of 9",
                "  10.0.0.7",
                "  10.0.0.8",
                "▶ 10.0.0.9"
            ]
        );
    }

    #[test]
    fn a_heading_too_long_for_its_room_gives_up_its_word_and_cuts_no_number() {
        let addresses: Vec<String> = (1..=100).map(|last| format!("10.0.0.{last}")).collect();
        let mut rows = Vec::new();
        for address in &addresses {
            rows.push(row(address, summary(90, 50, 170, 420)));
        }
        let heading_above_the_names = |selected: usize, width: u16, name_width: usize| {
            let heading = &draw(&rows, selected, width, 11)[0];
            let text: String = heading.chars().take(name_width).collect();
            text.trim_end().to_string()
        };
        // A list of 80 cells has 27 for the names.
        assert_eq!(
            heading_above_the_names(0, 80, 27),
            "  endpoints 1 to 10 of 100"
        );
        assert_eq!(heading_above_the_names(99, 80, 27), "  91 to 100 of 100");
        // A list of 62 cells has 20.
        assert_eq!(heading_above_the_names(99, 62, 20), "  91 to 100 of 100");

        // Ten thousand endpoints are more than 20 cells can count.
        let many = List {
            rows: vec![row("10.0.0.1", summary(90, 50, 170, 420)); 10],
            first_position: 9_990,
            endpoint_count: 10_000,
            scale: SCALE,
            deepest_probe: DeepestProbe::Getattr,
        };
        assert_eq!(heading_text(&many, 30), "  9991 to 10000 of 10000");
        assert_eq!(heading_text(&many, 20), "  endpoint");
    }

    #[test]
    fn the_rows_in_sight_are_those_around_the_selected_one() {
        // A list of four rows has a heading and three lines.
        assert_eq!(rows_in_sight(4, 0, 9), 0..3);
        assert_eq!(rows_in_sight(4, 4, 9), 3..6);
        assert_eq!(rows_in_sight(4, 8, 9), 6..9);
        // Everything fits.
        assert_eq!(rows_in_sight(10, 2, 3), 0..3);
        // No line fits under the heading, or not even the heading does.
        assert_eq!(rows_in_sight(1, 0, 5), 0..0);
        assert_eq!(rows_in_sight(0, 0, 5), 0..0);
    }

    #[test]
    fn the_first_visible_row_keeps_the_selection_near_the_middle() {
        assert_eq!(first_visible_row(0, 9, 3), 0);
        assert_eq!(first_visible_row(1, 9, 3), 0);
        assert_eq!(first_visible_row(2, 9, 3), 1);
        assert_eq!(first_visible_row(8, 9, 3), 6);
        // Everything fits: nothing to scroll.
        assert_eq!(first_visible_row(2, 3, 10), 0);
        assert_eq!(first_visible_row(0, 0, 4), 0);
    }

    #[test]
    fn an_endpoint_that_is_down_and_lost_probes_says_so_in_words_and_color() {
        let mut lossy = summary(90, 50, 170, 420);
        lossy.lost = 573;
        let mut down = row("10.0.0.6", lossy);
        down.title.link = Some(LinkState::Down);
        let buffer = draw_buffer(&[down], 0, 72, 2, DeepestProbe::Getattr);
        assert_eq!(
            rows_of(&buffer)[1],
            "▶ 10.0.0.6 ▼ down                0.31   0.42   0.09   0.05   0.17  57.3%"
        );
        let lost = Theme::new(ColorMode::TrueColor).lost_style().fg;
        assert_eq!(Some(buffer[(11, 1)].fg), lost);
        assert_eq!(Some(buffer[(71, 1)].fg), lost);
        assert_ne!(Some(buffer[(40, 1)].fg), lost);
    }

    /// Returns for each cell of row `y` whether its two colors are
    /// exchanged, as `#` or `.`.
    fn lit_cells(buffer: &Buffer, y: u16) -> String {
        let mut cells = String::new();
        for x in 0..buffer.area().width {
            let is_lit = buffer[(x, y)].modifier.contains(SELECTED_LINE_MODIFIER);
            cells.push(if is_lit { '#' } else { '.' });
        }
        cells
    }

    #[test]
    fn the_line_of_the_selected_endpoint_is_lit_up_around_its_graph() {
        let mut selected = row("10.0.0.3", summary(90, 830, 180, 4_800));
        selected.columns = vec![column(90, 830, 180); 10];
        let other = row("10.0.0.1", summary(90, 50, 170, 420));
        let buffer = draw_buffer(&[other, selected], 1, 80, 3, DeepestProbe::Getattr);

        // The 27 cells of the name end with an empty one. Then come the
        // ten cells of the graph, an empty one, and 42 cells of figures.
        let name = "#".repeat(26);
        let graph_and_the_cell_on_either_side = ".".repeat(12);
        let figures = "#".repeat(42);
        assert_eq!(
            lit_cells(&buffer, 2),
            format!("{name}{graph_and_the_cell_on_either_side}{figures}")
        );
        // The heading and the other line stay as they are.
        assert_eq!(lit_cells(&buffer, 0), ".".repeat(80));
        assert_eq!(lit_cells(&buffer, 1), ".".repeat(80));
        // The blocks of the graph keep the color of their band.
        let theme = Theme::new(ColorMode::TrueColor);
        assert_eq!(buffer[(27, 2)].symbol(), "▄");
        assert_eq!(buffer[(27, 2)].fg, theme.band_color(Band::Rpc));
    }

    #[test]
    fn a_line_without_a_graph_is_lit_up_from_end_to_end() {
        let rows = [
            row("10.0.0.3", summary(90, 830, 180, 4_800)),
            row("10.0.0.1", summary(90, 50, 170, 420)),
        ];
        let buffer = draw_buffer(&rows, 0, 72, 3, DeepestProbe::Getattr);
        assert_eq!(lit_cells(&buffer, 0), ".".repeat(72));
        assert_eq!(lit_cells(&buffer, 1), "#".repeat(72));
        assert_eq!(lit_cells(&buffer, 2), ".".repeat(72));
    }

    #[test]
    fn an_area_without_room_for_a_row_is_left_alone() {
        let rows = [row("10.0.0.1", summary(90, 50, 170, 420))];
        let buffer = draw_buffer(&rows, 0, 40, 1, DeepestProbe::Getattr);
        assert_eq!(buffer, Buffer::empty(Rect::new(0, 0, 40, 1)));
    }
}
