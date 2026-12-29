//! The panel of one endpoint: a frame that carries the numbers, with the
//! axis and the graph inside.
//!
//! ```text
//! ┌ 10.0.0.1 ───────────────────────────── p50 0.31  p99 0.42 ms ┐
//! │  1.50 ┤                                                      │
//! │  1.00 ┤                                                      │
//! │  0.50 ┤                                                      │
//! │  0.00 ┤▃▃▃▃▃▃▃▃▃▃▃▃▃▃▃▃▃▃▃▃▃▃▃▃▃▃▃▃▃▃▃▃▃▃▃▃▃▃▃▃▃▃▃▃▃▃▃▃▃▃▃▃▃▃ │
//! └ net 0.09  rpc 0.05  meta 0.17                       loss 0.0% ┘
//! ```
//!
//! The 99th percentile is a number in the title and not a line in the graph.
//! A single spike would set the scale and flatten everything else.

use std::time::Duration;

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::text::{Line, Span};
use ratatui::widgets::Block;

use crate::event::LinkState;
use crate::history::{Band, Column, WindowSummary};
use crate::output::NOT_AVAILABLE;
use crate::ui::axis;
use crate::ui::layer_graph;
use crate::ui::theme::Theme;

/// Fewest rows a panel can have and still be worth reading: the two rows of
/// its frame and four rows of graph.
pub const MIN_HEIGHT: u16 = 6;

/// Width of the frame's two vertical lines together.
const FRAME_WIDTH: u16 = 2;

/// Width of the axis left of the graph: a space, the label, a space and the
/// tick mark.
const AXIS_WIDTH: u16 = axis::LABEL_WIDTH as u16 + 3;

/// Width of the empty space between the graph and the right of the frame.
const RIGHT_MARGIN: u16 = 1;

/// The tick mark that joins a label of the axis to its row of the graph.
const AXIS_TICK: &str = "┤";

/// Everything a panel shows.
#[derive(Debug, Clone)]
pub struct Panel<'run> {
    /// The endpoint's full label: its name with its address.
    pub label: &'run str,
    /// The endpoint's address alone, for a panel too narrow for the label.
    pub address: &'run str,
    /// State of the endpoint's RPC connection, or `None` if its prober has
    /// not reported yet.
    pub link: Option<LinkState>,
    /// A sentence about the endpoint to show in place of the layer figures,
    /// such as the reason it is down.
    pub note: Option<&'run str>,
    /// The seconds to draw, oldest first, no more than
    /// [`graph_width`] allows.
    pub columns: &'run [Column],
    /// The figures for the same seconds.
    pub summary: WindowSummary,
    /// Whether the run probes an export and so has a metadata layer.
    pub has_metadata_layer: bool,
}

/// Returns how many columns the graph of a panel of the given width has.
pub fn graph_width(panel_width: u16) -> u16 {
    panel_width.saturating_sub(FRAME_WIDTH + AXIS_WIDTH + RIGHT_MARGIN)
}

/// Draws the panel into `area`. The top of its graph stands for a latency of
/// `scale_top`.
pub fn render(
    area: Rect,
    buffer: &mut Buffer,
    panel: &Panel<'_>,
    scale_top: Duration,
    theme: &Theme,
) {
    use ratatui::widgets::Widget;

    if area.width < FRAME_WIDTH || area.height < FRAME_WIDTH {
        return;
    }
    let frame = Block::bordered().border_style(theme.muted_style());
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
    write_frame_texts(
        buffer,
        area,
        area.bottom() - 1,
        &foot_line(panel, theme),
        &loss_line(&panel.summary, theme),
    );

    render_axis(inside, buffer, scale_top, theme);
    let graph_area = Rect {
        x: inside.x.saturating_add(AXIS_WIDTH),
        y: inside.y,
        width: graph_width(area.width),
        height: inside.height,
    };
    layer_graph::render(graph_area, buffer, panel.columns, scale_top, theme);
}

/// Writes one text at the left and one at the right of a row of the frame.
///
/// The right text holds numbers and is written first. The left text gets the
/// room that remains and is cut off if it is longer.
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

/// Builds the left text of the top row: the endpoint, and a mark if it is
/// down.
///
/// If the full label does not fit in `room`, the address alone is shown.
/// Several endpoints often share one name, and the address is what tells
/// them apart.
fn title_line<'run>(panel: &Panel<'run>, room: u16, theme: &Theme) -> Line<'run> {
    let full = title_with_label(panel, panel.label, theme);
    if width_of(&full) <= room {
        return full;
    }
    title_with_label(panel, panel.address, theme)
}

fn title_with_label<'run>(panel: &Panel<'run>, label: &'run str, theme: &Theme) -> Line<'run> {
    let mut spans = vec![Span::raw(" "), Span::raw(label), Span::raw(" ")];
    if panel.link == Some(LinkState::Down) {
        spans.push(Span::styled("▼ down ", theme.lost_style()));
    }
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

/// Builds the left text of the bottom row: the note if there is one, and the
/// thickness of each layer otherwise.
fn foot_line<'run>(panel: &Panel<'run>, theme: &Theme) -> Line<'run> {
    if let Some(note) = panel.note {
        let style = if panel.link == Some(LinkState::Down) {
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
    let mut spans = vec![
        Span::raw(" "),
        Span::styled("net", theme.band_style(Band::Network)),
        Span::raw(format!(" {}  ", format_latency(layers.network))),
        Span::styled("rpc", theme.band_style(Band::Rpc)),
        Span::raw(format!(" {} ", format_latency(layers.rpc))),
    ];
    if panel.has_metadata_layer {
        spans.push(Span::raw(" "));
        spans.push(Span::styled("meta", theme.band_style(Band::Metadata)));
        spans.push(Span::raw(format!(" {} ", format_latency(layers.metadata))));
    }
    Line::from(spans)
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

/// Draws the axis: for each row, the latency at the bottom of the row.
fn render_axis(inside: Rect, buffer: &mut Buffer, scale_top: Duration, theme: &Theme) {
    if inside.width < AXIS_WIDTH {
        return;
    }
    let rows = inside.height;
    for row in 0..rows {
        let y = inside.bottom() - 1 - row;
        let value = scale_top.mul_f64(f64::from(row) / f64::from(rows));
        let label = axis::label(value, scale_top);
        buffer.set_string(inside.x + 1, y, label, theme.muted_style());
        buffer.set_string(inside.x + AXIS_WIDTH - 1, y, AXIS_TICK, theme.muted_style());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::history::Segment;
    use crate::statistics::Layers;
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
            label: "vip (10.0.0.1)",
            address: "10.0.0.1",
            link: Some(LinkState::Up),
            note: None,
            columns,
            summary,
            has_metadata_layer: true,
        }
    }

    /// Draws the panel alone into a buffer of the given size and returns the
    /// rows of text.
    fn draw(panel: &Panel<'_>, width: u16, height: u16, scale_top: Duration) -> Vec<String> {
        let area = Rect::new(0, 0, width, height);
        let mut buffer = Buffer::empty(area);
        render(
            area,
            &mut buffer,
            panel,
            scale_top,
            &Theme::new(ColorMode::TrueColor),
        );
        rows_of(&buffer)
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
        two_layers.has_metadata_layer = false;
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
        down.link = Some(LinkState::Down);
        down.note = Some("cannot connect: timed out");
        let area = Rect::new(0, 0, 70, 6);
        let mut buffer = Buffer::empty(area);
        let theme = Theme::new(ColorMode::TrueColor);
        render(area, &mut buffer, &down, Duration::from_millis(1), &theme);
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
    fn texts_too_long_for_the_frame_are_cut_off() {
        let rows = draw(
            &panel(&[], healthy_summary()),
            30,
            6,
            Duration::from_millis(1),
        );
        // The figures are kept whole, and the address loses its end.
        assert_eq!(rows[0], "┌ 10.─ p50 0.31  p99 0.42 ms ┐");
        assert_eq!(rows[5], "└ net 0.09  rpc 0─ loss 0.0% ┘");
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
    fn latencies_are_formatted_in_milliseconds_with_two_decimals() {
        assert_eq!(format_latency(Some(micros(310))), "0.31");
        assert_eq!(format_latency(Some(micros(4_804))), "4.80");
        assert_eq!(format_latency(Some(Duration::from_millis(1500))), "1500.00");
        assert_eq!(format_latency(None), "n/a");
    }
}
