//! The layout of the whole display: a title, a legend, one panel per
//! endpoint, and a line of key hints.
//!
//! ```text
//!  nfspulse v3/tcp                          3 endpoints, last 60s
//!  █ network  █ rpc  █ metadata  × no answer  █ unknown
//! ┌ 10.0.0.1 ───────────────────────────── p50 0.31  p99 0.42 ms ┐
//! │ ...                                                          │
//! └ net 0.09  rpc 0.05  meta 0.17                       loss 0.0% ┘
//!  q quit
//! ```
//!
//! Everything here is computed from the size of the area and plain data, so
//! the same code draws on the terminal and in the tests.

use std::ops::RangeInclusive;
use std::time::Duration;

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::text::{Line, Span};

use crate::event::LinkState;
use crate::history::{Band, Column, History, WINDOW_SECONDS};
use crate::ui::axis;
use crate::ui::layer_graph::UNANSWERED_MARK;
use crate::ui::panel;
use crate::ui::panel::Panel;
use crate::ui::theme::Theme;

/// Rows above the panels: the title and the legend.
const HEADER_HEIGHT: u16 = 2;

/// Rows below the panels: the key hints.
const FOOTER_HEIGHT: u16 = 1;

/// Narrowest terminal the display is drawn on. Below this the figures in a
/// panel's frame no longer fit.
const MIN_WIDTH: u16 = 40;

/// Lowest terminal the display is drawn on: room for the header, one panel
/// and the footer.
const MIN_HEIGHT: u16 = HEADER_HEIGHT + panel::MIN_HEIGHT + FOOTER_HEIGHT;

/// The character that stands for a band in the legend when there is color
/// to tell the bands apart.
const LEGEND_BLOCK: &str = "█";

/// The name of the program and of the protocol it probes, for the title
/// row, and a shorter form for a terminal without room for it.
const TITLES: [&str; 2] = [" nfspulse v3/tcp", " nfspulse"];

/// Columns left empty between the title and the text at the right end of
/// the title row.
const TITLE_GAP: usize = 2;

/// One entry of the legend: what a mark in the graphs means.
struct LegendEntry {
    mark: Span<'static>,
    /// The meaning in full, as the legend shows it when there is room.
    name: &'static str,
    /// The meaning in fewer letters. For the bands these are the names the
    /// foot of every panel uses.
    short_name: &'static str,
}

impl LegendEntry {
    /// Returns the columns the entry takes with the given name: a space,
    /// the mark, a space and the name.
    fn width(name: &str) -> usize {
        // Every mark is one column wide.
        3 + name.chars().count()
    }
}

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
}

/// Everything the display shows at one moment.
#[derive(Debug, Clone)]
pub struct Screen<'run> {
    /// The endpoints, in the order of their panels.
    pub endpoints: Vec<EndpointView<'run>>,
    /// Number of the second that is in progress, counted from the start of
    /// the run. It is the newest column of every graph.
    pub newest_second: u64,
    /// Whether the run probes an export and so has a metadata layer.
    pub has_metadata_layer: bool,
}

/// Draws the display into `area`.
pub fn render(area: Rect, buffer: &mut Buffer, screen: &Screen<'_>, theme: &Theme) {
    if area.width < MIN_WIDTH || area.height < MIN_HEIGHT {
        render_too_small(area, buffer);
        return;
    }
    let panels_area = Rect {
        x: area.x,
        y: area.y + HEADER_HEIGHT,
        width: area.width,
        height: area.height - HEADER_HEIGHT - FOOTER_HEIGHT,
    };
    let shown_endpoints = endpoints_that_fit(screen.endpoints.len(), panels_area.height);
    let seconds = visible_seconds(screen.newest_second, area.width);

    render_title(area, buffer, screen.endpoints.len(), shown_endpoints, theme);
    render_legend(area, buffer, screen.has_metadata_layer, theme);
    render_panels(
        panels_area,
        buffer,
        screen,
        shown_endpoints,
        &seconds,
        theme,
    );
    buffer.set_string(area.x, area.bottom() - 1, " q quit", theme.muted_style());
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

/// Returns how many of `endpoint_count` endpoints get a panel when the
/// panels have `height` rows together.
fn endpoints_that_fit(endpoint_count: usize, height: u16) -> usize {
    let room_for = usize::from(height / panel::MIN_HEIGHT);
    endpoint_count.min(room_for)
}

/// Returns how many seconds the graphs show on a terminal of the given
/// width: one for each column there is room for, up to the whole window.
fn window_length(width: u16) -> u64 {
    u64::from(panel::graph_width(width)).clamp(1, WINDOW_SECONDS)
}

/// Returns the seconds whose columns the graphs show on a terminal of the
/// given width, ending with the second in progress. While the run is
/// younger than the window, these are all the seconds there are.
fn visible_seconds(newest_second: u64, width: u16) -> RangeInclusive<u64> {
    let oldest_second = newest_second.saturating_sub(window_length(width) - 1);
    oldest_second..=newest_second
}

fn render_title(
    area: Rect,
    buffer: &mut Buffer,
    endpoint_count: usize,
    shown_endpoints: usize,
    theme: &Theme,
) {
    let endpoints = if shown_endpoints < endpoint_count {
        format!("showing {shown_endpoints} of {endpoint_count} endpoints")
    } else if endpoint_count == 1 {
        "1 endpoint".to_string()
    } else {
        format!("{endpoint_count} endpoints")
    };
    let window = window_length(area.width);
    let summary = Line::raw(format!("{endpoints}, last {window}s "));
    let summary_width = u16::try_from(summary.width()).unwrap_or(u16::MAX);
    let x = area.right().saturating_sub(summary_width).max(area.x);
    buffer.set_line(x, area.y, &summary, area.width);

    // The summary says something the panels do not, so it is the title
    // that gives way when the row is too short for both.
    let room = usize::from(area.width).saturating_sub(summary.width() + TITLE_GAP);
    for title in TITLES {
        if title.chars().count() <= room {
            buffer.set_string(area.x, area.y, title, theme.title_style());
            return;
        }
    }
}

/// Explains the marks of the graphs in one row.
///
/// The bands come first, from the bottom of a column to its top. The mark
/// for a second without an answer comes before the unknown band, because it
/// is the one a reader needs more often. If the row is too short, the names
/// are shortened, and then entries are left out from the end: an entry is
/// shown whole or not at all.
fn render_legend(area: Rect, buffer: &mut Buffer, has_metadata_layer: bool, theme: &Theme) {
    let entries = legend_entries(has_metadata_layer, theme);
    let room = usize::from(area.width);

    let mut full_width = 0;
    for entry in &entries {
        full_width += LegendEntry::width(entry.name) + 1;
    }
    let use_short_names = full_width - 1 > room;

    let mut spans = Vec::new();
    let mut used = 0;
    for entry in entries {
        let name = if use_short_names {
            entry.short_name
        } else {
            entry.name
        };
        let width = LegendEntry::width(name);
        if used + width > room {
            break;
        }
        spans.push(Span::raw(" "));
        spans.push(entry.mark);
        spans.push(Span::raw(format!(" {name} ")));
        used += width + 1;
    }
    buffer.set_line(area.x, area.y + 1, &Line::from(spans), area.width);
}

/// Returns the entries of the legend in the order they are shown.
fn legend_entries(has_metadata_layer: bool, theme: &Theme) -> Vec<LegendEntry> {
    let band_mark = |band: Band| {
        let mark = if theme.is_monochrome() {
            Theme::band_shade(band)
        } else {
            LEGEND_BLOCK
        };
        Span::styled(mark, theme.band_style(band))
    };

    let mut entries = vec![
        LegendEntry {
            mark: band_mark(Band::Network),
            name: "network",
            short_name: "net",
        },
        LegendEntry {
            mark: band_mark(Band::Rpc),
            name: "rpc",
            short_name: "rpc",
        },
    ];
    if has_metadata_layer {
        entries.push(LegendEntry {
            mark: band_mark(Band::Metadata),
            name: "metadata",
            short_name: "meta",
        });
    }
    entries.push(LegendEntry {
        mark: Span::styled(UNANSWERED_MARK, theme.lost_style()),
        name: "no answer",
        short_name: "no answer",
    });
    entries.push(LegendEntry {
        mark: band_mark(Band::Unknown),
        name: "unknown",
        short_name: "unknown",
    });
    entries
}

fn render_panels(
    area: Rect,
    buffer: &mut Buffer,
    screen: &Screen<'_>,
    shown_endpoints: usize,
    seconds: &RangeInclusive<u64>,
    theme: &Theme,
) {
    let shown = &screen.endpoints[..shown_endpoints];
    let Ok(panel_count) = u16::try_from(shown.len()) else {
        return;
    };
    if panel_count == 0 {
        return;
    }
    // Every panel has the same height. With one scale for all of them, a
    // column of the same height then means the same latency everywhere.
    let panel_height = area.height / panel_count;

    let mut columns_of_each = Vec::with_capacity(shown.len());
    for endpoint in shown {
        columns_of_each.push(endpoint.history.columns(seconds.clone()));
    }
    let scale_top = axis::scale_top(tallest_column(&columns_of_each));

    let mut y = area.y;
    for (endpoint, columns) in shown.iter().zip(&columns_of_each) {
        let panel = Panel {
            label: endpoint.label,
            address: endpoint.address,
            link: endpoint.link,
            note: endpoint.note,
            columns,
            summary: endpoint.history.summarize(seconds.clone()),
            has_metadata_layer: screen.has_metadata_layer,
        };
        let panel_area = Rect {
            x: area.x,
            y,
            width: area.width,
            height: panel_height,
        };
        panel::render(panel_area, buffer, &panel, scale_top, theme);
        y += panel_height;
    }
}

/// Returns the height of the tallest column on screen, or `None` if no
/// column has a height.
fn tallest_column(columns_of_each: &[Vec<Column>]) -> Option<Duration> {
    let mut tallest = None;
    for columns in columns_of_each {
        for column in columns {
            if column.segments.is_empty() {
                continue;
            }
            let height = column.height();
            if tallest.is_none_or(|tallest| height > tallest) {
                tallest = Some(height);
            }
        }
    }
    tallest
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
        let mut history = History::new(ProbeKind::Getattr);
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
        let screen = Screen {
            endpoints: vec![
                view("10.0.0.1", "10.0.0.1", &healthy_one),
                view("10.0.0.2", "10.0.0.2", &healthy_two),
                view("10.0.0.3", "10.0.0.3", &slow),
            ],
            newest_second: 29,
            has_metadata_layer: true,
        };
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
                "┌ 10.0.0.1 ───────────────────────────────────────────── p50 0.31  p99 0.31 ms ┐",
                "│  1.50 ┤                                                                      │",
                "│  1.00 ┤                                                                      │",
                "│  0.50 ┤                                                                      │",
                "│  0.00 ┤▅▅▅▅▅▅▅▅▅▅▅▅▅▅▅▅▅▅▅▅▅▅▅▅▅▅▅▅▅▅                                        │",
                "└ net 0.09  rpc 0.05  meta 0.17 ──────────────────────────────────── loss 0.0% ┘",
                "┌ 10.0.0.2 ───────────────────────────────────────────── p50 0.31  p99 0.31 ms ┐",
                "│  1.50 ┤                                                                      │",
                "│  1.00 ┤                                                                      │",
                "│  0.50 ┤                                                                      │",
                "│  0.00 ┤▅▅▅▅▅▅▅▅▅▅▅▅▅▅▅▅▅▅▅▅▅▅▅▅▅▅▅▅▅▅                                        │",
                "└ net 0.09  rpc 0.05  meta 0.17 ──────────────────────────────────── loss 0.0% ┘",
                "┌ 10.0.0.3 ───────────────────────────────────────────── p50 0.31  p99 1.10 ms ┐",
                "│  1.50 ┤                                                                      │",
                "│  1.00 ┤                    ▂▂▂▂▂▂▂▂▂▂                                        │",
                "│  0.50 ┤                    ▇▇▇▇▇▇▇▇▇▇                                        │",
                "│  0.00 ┤▅▅▅▅▅▅▅▅▅▅▅▅▅▅▅▅▅▅▅▅▁▁▁▁▁▁▁▁▁▁                                        │",
                "└ net 0.09  rpc 0.05  meta 0.17 ──────────────────────────────────── loss 0.0% ┘",
                " q quit                                                                         ",
            ]
        );

        // The slow seconds are mostly RPC color. In the lowest row the
        // network band, 0.09 of 0.5 ms, is the eighth at the bottom and the
        // RPC band is behind it. The row above is RPC up to 0.92 ms, seven
        // eighths, with metadata behind. The top of the column, up to
        // 1.10 ms, is metadata.
        let theme = Theme::new(ColorMode::TrueColor);
        let slow_x = 9 + 25;
        let lowest = &buffer[(slow_x, 18)];
        assert_eq!(lowest.fg, theme.band_color(Band::Network));
        assert_eq!(lowest.bg, theme.band_color(Band::Rpc));
        let middle = &buffer[(slow_x, 17)];
        assert_eq!(middle.fg, theme.band_color(Band::Rpc));
        assert_eq!(middle.bg, theme.band_color(Band::Metadata));
        let top = &buffer[(slow_x, 16)];
        assert_eq!(top.fg, theme.band_color(Band::Metadata));
        assert_eq!(top.bg, Color::Reset);

        // The healthy endpoints, drawn on the same scale, stay in the
        // lowest row.
        let healthy = &buffer[(slow_x, 6)];
        assert_eq!(healthy.symbol(), "▅");
        assert_eq!(healthy.fg, theme.band_color(Band::Metadata));
    }

    #[test]
    fn a_terminal_that_is_too_small_says_so_instead_of_drawing_garbage() {
        let history = steady_history(0..=5, 90, 140, 310);
        let screen = Screen {
            endpoints: vec![view("10.0.0.1", "10.0.0.1", &history)],
            newest_second: 5,
            has_metadata_layer: true,
        };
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
        let screen = Screen {
            endpoints: vec![
                view("vip (10.0.0.1)", "10.0.0.1", &history),
                view("vip (10.0.0.2)", "10.0.0.2", &history),
            ],
            newest_second: 70,
            has_metadata_layer: true,
        };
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
        let screen = Screen {
            endpoints: vec![view("vip (10.0.0.1)", "10.0.0.1", &history)],
            newest_second: 5,
            has_metadata_layer: true,
        };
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
                "└ net 0.09  rpc 0.05  meta ─ loss 0.0% ┘",
                " q quit                                 ",
            ]
        );
    }

    #[test]
    fn endpoints_without_room_for_a_panel_are_counted_in_the_title() {
        let history = steady_history(0..=5, 90, 140, 310);
        let screen = Screen {
            endpoints: vec![view("vip", "10.0.0.1", &history); 5],
            newest_second: 5,
            has_metadata_layer: true,
        };
        // 20 rows leave 17 for panels, which is room for two.
        let rows = rows_of(&draw(&screen, 80, 20, ColorMode::TrueColor));
        assert!(
            rows[0].ends_with("showing 2 of 5 endpoints, last 60s "),
            "{}",
            rows[0]
        );
        let frame_tops = rows.iter().filter(|row| row.starts_with('┌')).count();
        assert_eq!(frame_tops, 2);
        // The two panels share the 17 rows equally, eight each.
        assert!(rows[2].starts_with('┌'));
        assert!(rows[9].starts_with('└'));
        assert!(rows[10].starts_with('┌'));
        assert!(rows[17].starts_with('└'));
    }

    #[test]
    fn all_panels_share_the_scale_of_the_tallest_column() {
        let fast = steady_history(0..=5, 90, 140, 310);
        let slow = steady_history(0..=5, 2_000, 30_000, 73_000);
        let screen = Screen {
            endpoints: vec![
                view("fast", "10.0.0.1", &fast),
                view("slow", "10.0.0.2", &slow),
            ],
            newest_second: 5,
            has_metadata_layer: true,
        };
        let rows = rows_of(&draw(&screen, 80, 15, ColorMode::TrueColor));
        // 73 ms rounds up to a scale of 100 ms, in both panels.
        assert!(rows[3].starts_with("│    75 ┤"), "{}", rows[3]);
        assert!(rows[9].starts_with("│    75 ┤"), "{}", rows[9]);
        // On that scale the fast endpoint is a sliver, but it is not blank.
        assert!(rows[6].starts_with("│     0 ┤▁▁▁▁▁▁ "), "{}", rows[6]);
        assert!(rows[10].starts_with("│    50 ┤▇▇▇▇▇▇ "), "{}", rows[10]);
    }

    #[test]
    fn the_graph_fills_from_the_left_and_then_scrolls() {
        // An 80-column terminal has room for the whole window of 60
        // seconds. Only the seconds 100 to 104 have data.
        let history = steady_history(100..=104, 90, 140, 310);
        let screen_at = |newest_second: u64| Screen {
            endpoints: vec![view("vip", "10.0.0.1", &history)],
            newest_second,
            has_metadata_layer: true,
        };
        // At second 104 the window is 45 to 104, and the data is at its
        // right end, columns 55 to 59 of the graph.
        let rows = rows_of(&draw(&screen_at(104), 80, 9, ColorMode::TrueColor));
        let graph: String = rows[6].chars().skip(9).take(60).collect();
        assert_eq!(graph, format!("{}{}", " ".repeat(55), "▆".repeat(5)));
        // Ten seconds later it has moved ten columns to the left.
        let rows = rows_of(&draw(&screen_at(114), 80, 9, ColorMode::TrueColor));
        let graph: String = rows[6].chars().skip(9).take(60).collect();
        assert_eq!(
            graph,
            format!("{}{}{}", " ".repeat(45), "▆".repeat(5), " ".repeat(10))
        );
    }

    #[test]
    fn a_narrow_terminal_shows_fewer_seconds_and_says_how_many() {
        let history = steady_history(0..=59, 90, 140, 310);
        let screen = Screen {
            endpoints: vec![view("vip", "10.0.0.1", &history)],
            newest_second: 59,
            has_metadata_layer: true,
        };
        // 50 columns less the frame, the axis and the margin leave 39.
        let rows = rows_of(&draw(&screen, 50, 9, ColorMode::TrueColor));
        assert!(rows[0].ends_with("1 endpoint, last 39s "), "{}", rows[0]);
        let columns = rows[6].chars().filter(|&symbol| symbol == '▆').count();
        assert_eq!(columns, 39);
    }

    #[test]
    fn a_title_row_too_short_for_everything_keeps_the_counts_whole() {
        let history = steady_history(0..=5, 90, 140, 310);
        let screen = Screen {
            endpoints: vec![view("vip", "10.0.0.1", &history); 3],
            newest_second: 5,
            has_metadata_layer: true,
        };
        // Room for one panel. The text at the right takes 35 columns.
        let rows = rows_of(&draw(&screen, 53, 9, ColorMode::TrueColor));
        assert_eq!(
            rows[0],
            " nfspulse v3/tcp  showing 1 of 3 endpoints, last 42s "
        );
        // One column less, and the title is shortened.
        let rows = rows_of(&draw(&screen, 52, 9, ColorMode::TrueColor));
        assert_eq!(
            rows[0],
            " nfspulse        showing 1 of 3 endpoints, last 41s "
        );
        // Without room for the short title either, there is none.
        let rows = rows_of(&draw(&screen, 45, 9, ColorMode::TrueColor));
        assert_eq!(
            rows[0],
            format!("{:>45}", "showing 1 of 3 endpoints, last 34s ")
        );
    }

    #[test]
    fn a_legend_too_long_for_its_row_is_shortened_by_whole_entries() {
        let history = steady_history(0..=5, 90, 140, 310);
        let screen = Screen {
            endpoints: vec![view("vip", "10.0.0.1", &history)],
            newest_second: 5,
            has_metadata_layer: true,
        };
        let legend = |width: u16| {
            let rows = rows_of(&draw(&screen, width, 9, ColorMode::TrueColor));
            rows[1].trim_end().to_string()
        };
        assert_eq!(
            legend(53),
            " █ network  █ rpc  █ metadata  × no answer  █ unknown"
        );
        assert_eq!(legend(52), " █ net  █ rpc  █ meta  × no answer  █ unknown");
        assert_eq!(legend(45), " █ net  █ rpc  █ meta  × no answer  █ unknown");
        assert_eq!(legend(44), " █ net  █ rpc  █ meta  × no answer");
    }

    #[test]
    fn without_an_export_the_legend_has_no_metadata() {
        let mut history = History::new(ProbeKind::Null);
        history.record(&sample(ProbeKind::Handshake, 0, answered(90)));
        history.record(&sample(ProbeKind::Null, 0, answered(140)));
        let screen = Screen {
            endpoints: vec![view("vip", "10.0.0.1", &history)],
            newest_second: 0,
            has_metadata_layer: false,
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
        let screen = Screen {
            endpoints: vec![view("vip", "10.0.0.1", &history)],
            newest_second: 5,
            has_metadata_layer: true,
        };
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
}
