//! The panel of one endpoint: a frame that carries the numbers, with the
//! axis and the graph inside.
//!
//! ```text
//! ┌ 10.0.0.1 ───────────────────────────── p50 0.31  p99 0.42 ms ┐
//! │  1.50 ┤                                                      │
//! │  1.00 ┤                                                      │
//! │  0.50 ┤                                                      │
//! │  0.00 ┤▅▅▅▅▅▅▅▅▅▅▅▅▅▅▅▅▅▅▅▅▅▅▅▅▅▅▅▅▅▅▅▅▅▅▅▅▅▅▅▅▅▅▅▅▅▅▅▅▅▅▅▅▅ │
//! └ net 0.09  rpc 0.05  meta 0.17 ──────────────────── loss 0.0% ┘
//! ```
//!
//! The 99th percentile is a number in the title and not a line in the graph.
//! A single spike would set the scale and flatten everything else.
//!
//! Inside the frame is one of two graphs, see [`Graph`]: the layers of each
//! second, or the [`heatmap`] of every sample.
//!
//! An endpoint that needs attention says so three times over: in words next
//! to its name (`▼ down`, `▲ rpc slow`; see
//! [`endpoint_title`](crate::ui::endpoint_title)), in the figures, and in
//! the color of its frame. The words and figures are enough without color.
//!
//! The panel of the selected endpoint has a frame of thick lines, bold and
//! bright, with the mark of the selection in front of the name:
//!
//! ```text
//! ┏ ▶ 10.0.0.1 ━━━━━━━━━━━━━━━━━━━━━━━━━━━ p50 0.31  p99 0.42 ms ┓
//! ```

use std::time::Duration;

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Widget};

use crate::history::{Band, Column, WindowSummary};
use crate::output::NOT_AVAILABLE;
use crate::sample::DeepestProbe;
use crate::ui::endpoint_title::EndpointTitle;
use crate::ui::heatmap;
use crate::ui::heatmap::HeatColumn;
use crate::ui::layer_graph;
use crate::ui::scale;
use crate::ui::scale::Scale;
use crate::ui::theme::{Theme, UNANSWERED_MARK};

/// Fewest rows a panel can have and still be worth reading: the two rows of
/// its frame and four rows of graph.
pub const MIN_HEIGHT: u16 = 6;

/// Width of the frame's two vertical lines together.
const FRAME_WIDTH: u16 = 2;

/// Height of the frame's two horizontal lines together.
const FRAME_HEIGHT: u16 = 2;

/// Width of the axis left of the graph: a space, the label, a space and the
/// tick mark.
const AXIS_WIDTH: u16 = scale::LABEL_WIDTH as u16 + 3;

/// Width of the empty space between the graph and the right of the frame.
const RIGHT_MARGIN: u16 = 1;

/// The tick mark that joins a label of the axis to its row of the graph.
const AXIS_TICK: &str = "┤";

/// What a panel draws inside its frame. Either way there is one column
/// for each second, oldest first, and no more columns than [`graph_width`]
/// allows.
#[derive(Debug, Clone, Copy)]
pub enum Graph<'run> {
    /// The median latency of each second, divided into its layers.
    Layers(&'run [Column]),
    /// Every sample of the deepest probe, by second and by latency.
    Heatmap(&'run [HeatColumn<'run>]),
}

/// Everything a panel shows.
#[derive(Debug, Clone)]
pub struct Panel<'run> {
    /// The endpoint's name and state, for the top row of the frame.
    pub title: EndpointTitle<'run>,
    /// A sentence about the endpoint to show in place of the layer figures,
    /// such as the reason it is down.
    pub note: Option<&'run str>,
    /// The seconds to draw.
    pub graph: Graph<'run>,
    /// The figures for the same seconds.
    pub summary: WindowSummary,
    /// The deepest probe of the run. Only a run that reaches GETATTR has
    /// a metadata layer.
    pub deepest_probe: DeepestProbe,
}

/// Returns how many columns the graph of a panel of the given width has.
pub fn graph_width(panel_width: u16) -> u16 {
    panel_width.saturating_sub(FRAME_WIDTH + AXIS_WIDTH + RIGHT_MARGIN)
}

/// Draws the panel into `area`. `scale` says which latencies the bottom and
/// the top of its graph stand for.
pub fn render(area: Rect, buffer: &mut Buffer, panel: &Panel<'_>, scale: Scale, theme: &Theme) {
    if area.width < FRAME_WIDTH || area.height < FRAME_HEIGHT {
        return;
    }
    let frame = Block::bordered()
        .border_type(frame_lines(&panel.title))
        .border_style(panel.title.frame_style(theme));
    let inside = frame.inner(area);
    frame.render(area, buffer);

    let percentiles = percentiles_line(&panel.summary);
    let room_for_title = text_room(area, &percentiles);
    write_frame_texts(
        buffer,
        area,
        area.y,
        &title_line(panel, room_for_title, theme),
        &percentiles,
    );
    let loss = loss_line(&panel.summary, theme);
    let room_for_foot = text_room(area, &loss);
    write_frame_texts(
        buffer,
        area,
        area.bottom() - 1,
        &foot_line(panel, room_for_foot, theme),
        &loss,
    );

    let graph_area = Rect {
        x: inside.x.saturating_add(AXIS_WIDTH),
        y: inside.y,
        width: graph_width(area.width),
        height: inside.height,
    };
    match panel.graph {
        Graph::Layers(columns) => {
            render_axis(inside, buffer, scale, theme);
            layer_graph::render(graph_area, buffer, columns, scale, theme);
        }
        Graph::Heatmap(columns) => {
            render_heatmap_axis(inside, buffer, scale, theme);
            heatmap::render(graph_area, buffer, columns, scale, theme);
        }
    }
}

/// Returns the lines that the frame of an endpoint is drawn with: thick
/// ones for the selected endpoint and thin ones for the others.
///
/// How thick a line is shows without color. With color, it leaves the color
/// of the frame to say how the endpoint is.
fn frame_lines(title: &EndpointTitle<'_>) -> BorderType {
    if title.is_selected() {
        BorderType::Thick
    } else {
        BorderType::Plain
    }
}

/// Writes one text at the left and one at the right of a row of the frame.
///
/// The right text holds numbers and is written first. The left text gets the
/// room that remains and is cut off if it is longer.
///
/// Both are written onto the line of the frame and keep its style where
/// they have none of their own, so the texts of a frame are lit up or stay
/// in the background together with its lines.
fn write_frame_texts(buffer: &mut Buffer, area: Rect, y: u16, left: &Line<'_>, right: &Line<'_>) {
    let inside_corners = area.width.saturating_sub(FRAME_WIDTH);
    let right_width = width_of(right).min(inside_corners);
    let right_x = area.right() - 1 - right_width;
    buffer.set_line(right_x, y, right, right_width);
    buffer.set_line(area.x + 1, y, left, text_room(area, right));
}

/// Returns the width left for the text at the left of a frame row when
/// `right` is written at its right. One cell of the frame's line stays
/// between the two.
fn text_room(area: Rect, right: &Line<'_>) -> u16 {
    let inside_corners = area.width.saturating_sub(FRAME_WIDTH);
    inside_corners
        .saturating_sub(width_of(right))
        .saturating_sub(1)
}

fn width_of(line: &Line<'_>) -> u16 {
    u16::try_from(line.width()).unwrap_or(u16::MAX)
}

/// Builds the left text of the top row: the endpoint and its state, with a
/// space on either side to set it off from the frame's line.
fn title_line<'run>(panel: &Panel<'run>, room: u16, theme: &Theme) -> Line<'run> {
    let mut spans = vec![Span::raw(" ")];
    spans.extend(panel.title.line(room.saturating_sub(2), theme).spans);
    spans.push(Span::raw(" "));
    Line::from(spans)
}

/// Builds the right text of the top row: the median and the 99th percentile
/// of the deepest probe.
fn percentiles_line(summary: &WindowSummary) -> Line<'static> {
    Line::raw(format!(
        " p50 {}  p99 {} ms ",
        format_latency(summary.median),
        format_latency(summary.percentile_99)
    ))
}

/// Builds the left text of the bottom row for a room of `room` cells: the
/// note if there is one, and the thickness of each layer otherwise.
///
/// A note that is too long is cut off by the caller. A figure is never cut
/// off, because a number without its last digits reads as another number.
/// The figure that does not fit whole is left out, and so are the ones after
/// it.
fn foot_line<'run>(panel: &Panel<'run>, room: u16, theme: &Theme) -> Line<'run> {
    if let Some(note) = panel.note {
        let style = if panel.title.is_down() {
            theme.lost_style()
        } else {
            theme.warning_style()
        };
        return Line::from(vec![
            Span::raw(" "),
            Span::styled(note, style),
            Span::raw(" "),
        ]);
    }

    let layers = panel.summary.layers;
    let mut figures = vec![
        layer_figure(Band::Network, layers.network, theme),
        layer_figure(Band::Rpc, layers.rpc, theme),
    ];
    if panel.deepest_probe == DeepestProbe::Getattr {
        figures.push(layer_figure(Band::Metadata, layers.metadata, theme));
    }

    let mut spans = Vec::new();
    let mut room_left = usize::from(room);
    for figure in figures {
        let mut width = 0;
        for span in &figure {
            width += span.width();
        }
        if width > room_left {
            break;
        }
        room_left -= width;
        spans.extend(figure);
    }
    Line::from(spans)
}

/// Builds the figure of one layer for the foot: the short name of its band
/// in the band's color, and its thickness. A space on either side sets it
/// off from the frame's line and from the next figure.
fn layer_figure(band: Band, thickness: Option<Duration>, theme: &Theme) -> [Span<'static>; 3] {
    [
        Span::raw(" "),
        Span::styled(band.short_name(), theme.band_style(band)),
        Span::raw(format!(" {} ", format_latency(thickness))),
    ]
}

/// Builds the right text of the bottom row: the share of probes lost, and
/// the number of error replies if there were any.
fn loss_line(summary: &WindowSummary, theme: &Theme) -> Line<'static> {
    let mut spans = Vec::new();
    if summary.error_replies > 0 {
        spans.push(Span::styled(
            format!(" errors {} ", summary.error_replies),
            theme.warning_style(),
        ));
    }
    let loss = match summary.loss_percent() {
        Some(percent) => format!(" loss {percent:.1}% "),
        None => format!(" loss {NOT_AVAILABLE} "),
    };
    if summary.lost > 0 {
        spans.push(Span::styled(loss, theme.lost_style()));
    } else {
        spans.push(Span::raw(loss));
    }
    Line::from(spans)
}

/// Formats a latency in milliseconds for the frame of a panel.
///
/// Two decimals show a hundredth of a millisecond. The differences between
/// layers that the display is about are larger than that, and the summary
/// at the end of the run has the third decimal.
pub fn format_latency(latency: Option<Duration>) -> String {
    match latency {
        Some(latency) => format!("{:.2}", latency.as_secs_f64() * 1000.0),
        None => NOT_AVAILABLE.to_string(),
    }
}

/// Draws the axis of a heatmap: the mark of the probes without an answer
/// next to the top row, which counts them, and the latency scale next to
/// the rows below it.
fn render_heatmap_axis(inside: Rect, buffer: &mut Buffer, scale: Scale, theme: &Theme) {
    if inside.width < AXIS_WIDTH || inside.height <= heatmap::UNANSWERED_ROWS {
        return;
    }
    let mark = format!("{UNANSWERED_MARK:>width$}", width = scale::LABEL_WIDTH);
    write_axis_row(buffer, inside, inside.y, &mark, theme.lost_style(), theme);
    let scale_rows = Rect {
        y: inside.y + heatmap::UNANSWERED_ROWS,
        height: inside.height - heatmap::UNANSWERED_ROWS,
        ..inside
    };
    render_axis(scale_rows, buffer, scale, theme);
}

/// Draws the axis: for each row, the latency at the bottom of the row.
fn render_axis(inside: Rect, buffer: &mut Buffer, scale: Scale, theme: &Theme) {
    if inside.width < AXIS_WIDTH {
        return;
    }
    let rows = inside.height;
    for row in 0..rows {
        let y = inside.bottom() - 1 - row;
        let value = scale.latency_at(f64::from(row) / f64::from(rows));
        let label = scale.label(value);
        write_axis_row(buffer, inside, y, &label, theme.muted_style(), theme);
    }
}

/// Writes one row of the axis at the left of `inside`: the label, which is
/// [`scale::LABEL_WIDTH`] characters wide, and the tick mark that joins it
/// to its row of the graph. [`AXIS_WIDTH`] says where the two stand.
fn write_axis_row(
    buffer: &mut Buffer,
    inside: Rect,
    y: u16,
    label: &str,
    label_style: Style,
    theme: &Theme,
) {
    let label_x = inside.x + 1;
    let tick_x = inside.x + AXIS_WIDTH - 1;
    buffer.set_string(label_x, y, label, label_style);
    buffer.set_string(tick_x, y, AXIS_TICK, theme.muted_style());
}

#[cfg(test)]
mod tests {
    use ratatui::style::{Color, Modifier};

    use super::*;
    use crate::event::LinkState;
    use crate::history::Segment;
    use crate::statistics::Layers;
    use crate::ui::endpoint_title::Selection;
    use crate::ui::theme::ColorMode;

    fn micros(value: u64) -> Duration {
        Duration::from_micros(value)
    }

    /// A summary with the figures of the picture at the top of this file.
    fn healthy_summary() -> WindowSummary {
        WindowSummary {
            median: Some(micros(310)),
            percentile_99: Some(micros(420)),
            layers: Layers {
                network: Some(micros(90)),
                rpc: Some(micros(50)),
                metadata: Some(micros(170)),
            },
            probes: 1260,
            lost: 0,
            error_replies: 0,
        }
    }

    fn healthy_column() -> Column {
        Column {
            segments: vec![
                Segment {
                    band: Band::Network,
                    thickness: micros(90),
                },
                Segment {
                    band: Band::Rpc,
                    thickness: micros(50),
                },
                Segment {
                    band: Band::Metadata,
                    thickness: micros(170),
                },
            ],
            is_unanswered: false,
        }
    }

    fn panel<'run>(columns: &'run [Column], summary: WindowSummary) -> Panel<'run> {
        Panel {
            title: EndpointTitle {
                label: "vip (10.0.0.1)",
                address: "10.0.0.1",
                link: Some(LinkState::Up),
                slow_layers: &[],
                selection: Selection::NotSelected,
            },
            note: None,
            graph: Graph::Layers(columns),
            summary,
            deepest_probe: DeepestProbe::Getattr,
        }
    }

    /// Draws the panel alone, with a linear scale up to `scale_top`, into a
    /// buffer of the given size.
    fn draw_buffer(panel: &Panel<'_>, width: u16, height: u16, scale_top: Duration) -> Buffer {
        let area = Rect::new(0, 0, width, height);
        let mut buffer = Buffer::empty(area);
        render(
            area,
            &mut buffer,
            panel,
            Scale::Linear { top: scale_top },
            &Theme::new(ColorMode::TrueColor),
        );
        buffer
    }

    /// Draws the panel as [`draw_buffer`] does and returns the rows of text.
    fn draw(panel: &Panel<'_>, width: u16, height: u16, scale_top: Duration) -> Vec<String> {
        rows_of(&draw_buffer(panel, width, height, scale_top))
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
    fn a_panel_shows_the_endpoint_the_figures_the_axis_and_the_graph() {
        let columns = vec![healthy_column(); 5];
        let rows = draw(
            &panel(&columns, healthy_summary()),
            64,
            6,
            Duration::from_millis(2),
        );
        // Four rows of 0.5 ms each. The columns are 0.31 ms high, which is
        // 0.62 of the lowest row, or five eighths. All three bands fall into
        // that one cell, and the largest, metadata, is the one drawn.
        assert_eq!(
            rows,
            [
                "┌ vip (10.0.0.1) ─────────────────────── p50 0.31  p99 0.42 ms ┐",
                "│  1.50 ┤                                                      │",
                "│  1.00 ┤                                                      │",
                "│  0.50 ┤                                                      │",
                "│  0.00 ┤▅▅▅▅▅                                                 │",
                "└ net 0.09  rpc 0.05  meta 0.17 ──────────────────── loss 0.0% ┘",
            ]
        );
    }

    #[test]
    fn without_an_export_the_foot_has_two_layers() {
        let mut summary = healthy_summary();
        summary.layers.metadata = None;
        let mut two_layers = panel(&[], summary);
        two_layers.deepest_probe = DeepestProbe::Null;
        let rows = draw(&two_layers, 64, 6, Duration::from_millis(1));
        assert_eq!(
            rows[5],
            "└ net 0.09  rpc 0.05 ─────────────────────────────── loss 0.0% ┘"
        );
    }

    #[test]
    fn unknown_figures_are_shown_as_not_available_and_never_as_zero() {
        let summary = WindowSummary {
            median: None,
            percentile_99: None,
            layers: Layers {
                network: Some(micros(90)),
                rpc: None,
                metadata: None,
            },
            probes: 0,
            lost: 0,
            error_replies: 0,
        };
        let rows = draw(&panel(&[], summary), 64, 6, Duration::from_millis(1));
        assert!(rows[0].ends_with(" p50 n/a  p99 n/a ms ┐"), "{}", rows[0]);
        assert!(
            rows[5].starts_with("└ net 0.09  rpc n/a  meta n/a ─"),
            "{}",
            rows[5]
        );
        assert!(rows[5].ends_with(" loss n/a ┘"), "{}", rows[5]);
    }

    #[test]
    fn a_down_endpoint_says_so_in_words_and_shows_its_note() {
        let mut summary = healthy_summary();
        summary.probes = 40;
        summary.lost = 30;
        let mut down = panel(&[], summary);
        down.title.link = Some(LinkState::Down);
        down.note = Some("cannot connect: timed out");
        let area = Rect::new(0, 0, 70, 6);
        let mut buffer = Buffer::empty(area);
        let theme = Theme::new(ColorMode::TrueColor);
        let scale = Scale::Linear {
            top: Duration::from_millis(1),
        };
        render(area, &mut buffer, &down, scale, &theme);
        let rows = rows_of(&buffer);

        assert!(
            rows[0].starts_with("┌ vip (10.0.0.1) ▼ down ─"),
            "{}",
            rows[0]
        );
        assert!(
            rows[5].starts_with("└ cannot connect: timed out ─"),
            "{}",
            rows[5]
        );
        assert!(rows[5].ends_with(" loss 75.0% ┘"), "{}", rows[5]);
        // The mark and the loss are in the color for lost probes.
        let lost_color = theme.lost_style().fg;
        let mark_x = rows[0].chars().position(|symbol| symbol == '▼').unwrap() as u16;
        assert_eq!(Some(buffer[(mark_x, 0)].fg), lost_color);
        assert_eq!(Some(buffer[(66, 5)].fg), lost_color);
    }

    #[test]
    fn error_replies_are_counted_next_to_the_loss() {
        let mut summary = healthy_summary();
        summary.error_replies = 12;
        let rows = draw(&panel(&[], summary), 64, 6, Duration::from_millis(1));
        assert!(rows[5].ends_with("─ errors 12  loss 0.0% ┘"), "{}", rows[5]);
    }

    #[test]
    fn a_narrow_panel_shows_the_address_instead_of_the_full_label() {
        let rows = draw(
            &panel(&[], healthy_summary()),
            40,
            6,
            Duration::from_millis(1),
        );
        assert_eq!(rows[0], "┌ 10.0.0.1 ───── p50 0.31  p99 0.42 ms ┐");
    }

    #[test]
    fn in_a_frame_too_narrow_a_name_is_cut_off_and_a_figure_is_left_out() {
        let rows = draw(
            &panel(&[], healthy_summary()),
            30,
            6,
            Duration::from_millis(1),
        );
        // The address loses its end. A figure is never cut off, because
        // "rpc 0" would read as another number: the ones that do not fit
        // whole are left out.
        assert_eq!(rows[0], "┌ 10.─ p50 0.31  p99 0.42 ms ┐");
        assert_eq!(rows[5], "└ net 0.09 ─────── loss 0.0% ┘");
        for row in &rows {
            assert_eq!(row.chars().count(), 30);
        }
    }

    #[test]
    fn the_graph_width_is_what_the_frame_and_the_axis_leave() {
        // 64 columns less the frame (2), the axis (8) and the margin (1).
        assert_eq!(graph_width(64), 53);
        assert_eq!(graph_width(11), 0);
        assert_eq!(graph_width(3), 0);
    }

    #[test]
    fn panels_of_any_small_size_are_drawn_without_a_panic() {
        let columns = vec![healthy_column(); 60];
        let healthy = panel(&columns, healthy_summary());
        for width in 0..24 {
            for height in 0..8 {
                draw(&healthy, width, height, Duration::from_millis(1));
            }
        }
    }

    #[test]
    fn a_slow_layer_is_named_in_the_title_and_colors_the_frame() {
        let columns = vec![healthy_column(); 3];
        let mut slow = panel(&columns, healthy_summary());
        slow.title.slow_layers = &[Band::Rpc];
        let buffer = draw_buffer(&slow, 64, 6, Duration::from_millis(2));
        let rows = rows_of(&buffer);
        assert_eq!(
            rows[0],
            "┌ vip (10.0.0.1) ▲ rpc slow ──────────── p50 0.31  p99 0.42 ms ┐"
        );

        let theme = Theme::new(ColorMode::TrueColor);
        let warning = theme.warning_style().fg;
        // The corner of the frame, a piece of its line, and the label.
        assert_eq!(Some(buffer[(0, 0)].fg), warning);
        assert_eq!(Some(buffer[(63, 3)].fg), warning);
        assert_eq!(buffer[(17, 0)].symbol(), "▲");
        assert_eq!(Some(buffer[(17, 0)].fg), warning);

        // A healthy panel keeps its frame in the background.
        let healthy = panel(&columns, healthy_summary());
        let buffer = draw_buffer(&healthy, 64, 6, Duration::from_millis(2));
        assert_eq!(Some(buffer[(0, 0)].fg), theme.muted_style().fg);
    }

    #[test]
    fn the_selected_panel_has_a_mark_before_its_name_and_a_frame_that_is_lit_up() {
        let columns = vec![healthy_column(); 5];
        let mut selected = panel(&columns, healthy_summary());
        selected.title.selection = Selection::Selected;
        let buffer = draw_buffer(&selected, 64, 6, Duration::from_millis(2));
        // The lines of the frame are thick. Inside it nothing changes.
        assert_eq!(
            rows_of(&buffer),
            [
                "┏ ▶ vip (10.0.0.1) ━━━━━━━━━━━━━━━━━━━━━ p50 0.31  p99 0.42 ms ┓",
                "┃  1.50 ┤                                                      ┃",
                "┃  1.00 ┤                                                      ┃",
                "┃  0.50 ┤                                                      ┃",
                "┃  0.00 ┤▅▅▅▅▅                                                 ┃",
                "┗ net 0.09  rpc 0.05  meta 0.17 ━━━━━━━━━━━━━━━━━━━━ loss 0.0% ┛",
            ]
        );

        // The frame and the texts on it are bold, in the terminal's own
        // color: a corner, the name, a piece of the top line, a figure,
        // the two sides and a piece of the bottom line.
        let on_the_frame = [(0, 0), (4, 0), (30, 0), (50, 0), (0, 3), (63, 3), (40, 5)];
        for position in on_the_frame {
            let cell = &buffer[position];
            assert!(cell.modifier.contains(Modifier::BOLD), "{position:?}");
            assert_eq!(cell.fg, Color::Reset, "{position:?}");
        }
        // The axis and the graph are not part of the frame.
        let theme = Theme::new(ColorMode::TrueColor);
        assert_eq!(buffer[(8, 2)].symbol(), AXIS_TICK);
        assert_eq!(Some(buffer[(8, 2)].fg), theme.muted_style().fg);
        assert!(!buffer[(8, 2)].modifier.contains(Modifier::BOLD));
        assert!(!buffer[(9, 4)].modifier.contains(Modifier::BOLD));
    }

    #[test]
    fn a_panel_that_is_not_selected_has_a_thin_frame_that_is_not_bold() {
        let columns = vec![healthy_column(); 5];
        let buffer = draw_buffer(
            &panel(&columns, healthy_summary()),
            64,
            6,
            Duration::from_millis(2),
        );
        for position in [(0, 0), (4, 0), (30, 0), (0, 3), (63, 3), (40, 5)] {
            assert!(
                !buffer[position].modifier.contains(Modifier::BOLD),
                "{position:?}"
            );
        }
    }

    #[test]
    fn the_frame_of_a_selected_panel_keeps_the_color_that_says_how_the_endpoint_is() {
        let columns = vec![healthy_column(); 5];
        let theme = Theme::new(ColorMode::TrueColor);

        let mut slow = panel(&columns, healthy_summary());
        slow.title.selection = Selection::Selected;
        slow.title.slow_layers = &[Band::Rpc];
        let buffer = draw_buffer(&slow, 64, 6, Duration::from_millis(2));
        assert_eq!(buffer[(0, 0)].symbol(), "┏");
        assert_eq!(Some(buffer[(0, 0)].fg), theme.warning_style().fg);
        assert!(buffer[(0, 0)].modifier.contains(Modifier::BOLD));

        let mut down = panel(&columns, healthy_summary());
        down.title.selection = Selection::Selected;
        down.title.link = Some(LinkState::Down);
        let buffer = draw_buffer(&down, 64, 6, Duration::from_millis(2));
        assert_eq!(buffer[(63, 5)].symbol(), "┛");
        assert_eq!(Some(buffer[(63, 5)].fg), theme.lost_style().fg);
        assert!(buffer[(63, 5)].modifier.contains(Modifier::BOLD));
    }

    #[test]
    fn without_color_the_selected_panel_is_told_apart_by_its_lines() {
        let columns = vec![healthy_column(); 5];
        let mut selected = panel(&columns, healthy_summary());
        selected.title.selection = Selection::Selected;
        let area = Rect::new(0, 0, 64, 6);
        let mut buffer = Buffer::empty(area);
        let scale = Scale::Linear {
            top: Duration::from_millis(2),
        };
        render(
            area,
            &mut buffer,
            &selected,
            scale,
            &Theme::new(ColorMode::Monochrome),
        );
        assert_eq!(buffer[(0, 0)].symbol(), "┏");
        assert_eq!(buffer[(63, 2)].symbol(), "┃");
        assert_eq!(buffer[(0, 0)].fg, Color::Reset);
        assert!(buffer[(0, 0)].modifier.contains(Modifier::BOLD));
    }

    #[test]
    fn a_logarithmic_axis_labels_each_row_with_its_own_latency() {
        let columns = vec![healthy_column(); 3];
        let healthy = panel(&columns, healthy_summary());
        let area = Rect::new(0, 0, 64, 6);
        let mut buffer = Buffer::empty(area);
        let scale = Scale::Logarithmic {
            bottom: micros(10),
            top: Duration::from_millis(1),
        };
        render(
            area,
            &mut buffer,
            &healthy,
            scale,
            &Theme::new(ColorMode::TrueColor),
        );
        let rows = rows_of(&buffer);
        // Four rows over two powers of ten: each row is half a power of
        // ten, a factor of 3.16. Network ends at 0.09 ms, most of the way
        // up the second row, with RPC above it. RPC ends at 0.14 ms, a
        // little way up the third row, and metadata at 0.31 ms fills the
        // rest of that row.
        assert!(rows[1].starts_with("│ 0.316 ┤    "), "{}", rows[1]);
        assert!(rows[2].starts_with("│ 0.100 ┤▂▂▂ "), "{}", rows[2]);
        assert!(rows[3].starts_with("│ 0.032 ┤▇▇▇ "), "{}", rows[3]);
        assert!(rows[4].starts_with("│ 0.010 ┤███ "), "{}", rows[4]);
    }

    #[test]
    fn latencies_are_formatted_in_milliseconds_with_two_decimals() {
        assert_eq!(format_latency(Some(micros(310))), "0.31");
        assert_eq!(format_latency(Some(micros(4_804))), "4.80");
        assert_eq!(format_latency(Some(Duration::from_millis(1500))), "1500.00");
        assert_eq!(format_latency(None), "n/a");
    }
}
