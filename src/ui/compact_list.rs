//! The compact list: one line of figures for each endpoint.
//!
//! ```text
//!   endpoint                        p50    p99    net    rpc   meta   loss
//! ▶ 10.0.0.3 ▲ rpc slow            1.10   4.80   0.09   0.83   0.18   0.0%
//!   10.0.0.1                       0.31   0.42   0.09   0.05   0.17   0.0%
//! ```
//!
//! The display switches to this list when there are too many endpoints to
//! give each a panel. The graph of the selected endpoint is drawn below it.

use std::ops::Range;

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Style;

use crate::history::{Band, WindowSummary};
use crate::output::NOT_AVAILABLE;
use crate::sample::DeepestProbe;
use crate::ui::endpoint_title;
use crate::ui::endpoint_title::{EndpointTitle, Selection};
use crate::ui::panel;
use crate::ui::theme::Theme;

/// Width of one column of figures: six characters, as in `123.45` or
/// `100.0%`, and a space before them.
const FIGURE_WIDTH: u16 = 7;

/// Width the name of an endpoint should have at least. An IPv4 address with
/// the mark of the selection and the mark of a state fits.
const MIN_NAME_WIDTH: u16 = 20;

/// Rows the heading takes at the top of the list.
const HEADING_HEIGHT: u16 = 1;

/// Rows the list needs at least: its heading and one endpoint.
pub const MIN_HEIGHT: u16 = HEADING_HEIGHT + 1;

/// One line of the list.
#[derive(Debug, Clone)]
pub struct Row<'run> {
    /// The endpoint's name and state.
    pub title: EndpointTitle<'run>,
    /// The endpoint's figures for the time on screen.
    pub summary: WindowSummary,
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

/// Returns the position of the first row to show, so that the selected row
/// is in sight when only `visible` of `row_count` rows fit. The selected
/// row is kept near the middle, and the list never scrolls past its ends.
fn first_visible_row(selected: usize, row_count: usize, visible: usize) -> usize {
    let last_possible_start = row_count.saturating_sub(visible);
    selected
        .saturating_sub(visible / 2)
        .min(last_possible_start)
}

/// Returns the position of the row whose title says that it is selected, or
/// of the first row if none does.
fn selected_row(rows: &[Row<'_>]) -> usize {
    for (position, row) in rows.iter().enumerate() {
        if row.title.selection == Selection::Selected {
            return position;
        }
    }
    0
}

/// Draws the list into `area`: a heading, then the rows.
///
/// If not all rows fit, the row whose title says that it is selected is
/// kept in sight, and the heading says which rows are in sight.
pub fn render(
    area: Rect,
    buffer: &mut Buffer,
    rows: &[Row<'_>],
    deepest_probe: DeepestProbe,
    theme: &Theme,
) {
    if area.height < MIN_HEIGHT || area.width == 0 {
        return;
    }
    let figures = figures_for(area.width, deepest_probe);
    let name_width = area.width.saturating_sub(figures_width(&figures));

    let visible = usize::from(area.height - HEADING_HEIGHT);
    let first = first_visible_row(selected_row(rows), rows.len(), visible);
    let in_sight: Range<usize> = first..(first + visible).min(rows.len());

    let heading = heading_text(&in_sight, rows.len());
    render_heading(area, buffer, &heading, &figures, name_width, theme);

    let rows_below_heading = area.y + HEADING_HEIGHT..area.bottom();
    for (y, row) in rows_below_heading.zip(&rows[in_sight]) {
        render_row(area, y, buffer, row, &figures, name_width, theme);
    }
}

/// Returns the words of the heading that stand above the names. If only
/// the rows at the positions `in_sight` of all `row_count` rows fit, the
/// words say which ones these are.
fn heading_text(in_sight: &Range<usize>, row_count: usize) -> String {
    // The heading starts in the column of the names, which leave room in
    // front for the mark of the selection.
    let indent = " ".repeat(usize::from(endpoint_title::SELECTED_MARK_WIDTH));
    if in_sight.len() < row_count {
        let first = in_sight.start + 1;
        let last = in_sight.end;
        format!("{indent}endpoints {first} to {last} of {row_count}")
    } else {
        format!("{indent}endpoint")
    }
}

/// Draws the heading in the top row of `area`: `text` above the names, and
/// above each column of figures what the column holds.
fn render_heading(
    area: Rect,
    buffer: &mut Buffer,
    text: &str,
    figures: &[Figure],
    name_width: u16,
    theme: &Theme,
) {
    buffer.set_stringn(
        area.x,
        area.y,
        text,
        usize::from(name_width),
        theme.muted_style(),
    );
    let mut x = area.x + name_width;
    for figure in figures {
        write_figure(buffer, x, area.y, figure.heading(), theme.muted_style());
        x += FIGURE_WIDTH;
    }
}

/// Draws one endpoint in row `y`: its title, and its value in each column
/// of figures.
fn render_row(
    area: Rect,
    y: u16,
    buffer: &mut Buffer,
    row: &Row<'_>,
    figures: &[Figure],
    name_width: u16,
    theme: &Theme,
) {
    // The title of the selected row begins with the mark. The other rows
    // are indented by its width, so that all names start in the same column.
    let indent = match row.title.selection {
        Selection::Selected => 0,
        Selection::NotSelected => endpoint_title::SELECTED_MARK_WIDTH,
    };
    // One cell stays free between the name and the first figure.
    let room = name_width.saturating_sub(indent + 1);
    let title = row.title.line(room, theme);
    buffer.set_line(area.x + indent, y, &title, room);

    let mut x = area.x + name_width;
    for figure in figures {
        let style = if *figure == Figure::Loss && row.summary.lost > 0 {
            theme.lost_style()
        } else {
            Style::new()
        };
        write_figure(buffer, x, y, &figure.value(&row.summary), style);
        x += FIGURE_WIDTH;
    }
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
    use crate::history::Band;
    use crate::statistics::Layers;
    use crate::ui::theme::ColorMode;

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

    fn row<'run>(address: &'run str, summary: WindowSummary) -> Row<'run> {
        Row {
            title: EndpointTitle {
                label: address,
                address,
                link: Some(LinkState::Up),
                slow_layers: &[],
                selection: Selection::NotSelected,
            },
            summary,
        }
    }

    /// Draws the list as [`draw_buffer`] does and returns the rows of text.
    fn draw(rows: &[Row<'_>], selected: usize, width: u16, height: u16) -> Vec<String> {
        rows_of(&draw_buffer(rows, selected, width, height))
    }

    /// Draws the list of a run with an export into a buffer of the given
    /// size. The row at `selected` carries the mark of the selection, which
    /// also makes it the row that is kept in sight.
    fn draw_buffer(rows: &[Row<'_>], selected: usize, width: u16, height: u16) -> Buffer {
        let area = Rect::new(0, 0, width, height);
        let mut buffer = Buffer::empty(area);
        let mut rows = rows.to_vec();
        rows[selected].title.selection = Selection::Selected;
        render(
            area,
            &mut buffer,
            &rows,
            DeepestProbe::Getattr,
            &Theme::new(ColorMode::TrueColor),
        );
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
        // With one cell less the layers go, and the name gets their room.
        assert_eq!(
            draw(&rows, 0, 61, 2),
            [
                format!("{:<40}{:>7}{:>7}{:>7}", "  endpoint", "p50", "p99", "loss"),
                format!(
                    "{:<40}{:>7}{:>7}{:>7}",
                    "▶ 10.0.0.1", "0.31", "0.42", "0.0%"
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
        let area = Rect::new(0, 0, 60, 2);
        let mut buffer = Buffer::empty(area);
        render(
            area,
            &mut buffer,
            &rows,
            DeepestProbe::Null,
            &Theme::new(ColorMode::TrueColor),
        );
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
        let buffer = draw_buffer(&[down], 0, 72, 2);
        assert_eq!(
            rows_of(&buffer)[1],
            "▶ 10.0.0.6 ▼ down                0.31   0.42   0.09   0.05   0.17  57.3%"
        );
        let lost = Theme::new(ColorMode::TrueColor).lost_style().fg;
        assert_eq!(Some(buffer[(11, 1)].fg), lost);
        assert_eq!(Some(buffer[(71, 1)].fg), lost);
        assert_ne!(Some(buffer[(40, 1)].fg), lost);
    }

    #[test]
    fn an_area_without_room_for_a_row_is_left_alone() {
        let rows = [row("10.0.0.1", summary(90, 50, 170, 420))];
        let area = Rect::new(0, 0, 40, 1);
        let mut buffer = Buffer::empty(area);
        render(
            area,
            &mut buffer,
            &rows,
            DeepestProbe::Getattr,
            &Theme::new(ColorMode::TrueColor),
        );
        assert_eq!(buffer, Buffer::empty(area));
    }
}
