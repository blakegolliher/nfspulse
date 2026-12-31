//! The heatmap of one endpoint: every sample of its deepest probe.
//!
//! ```text
//!      × ┤                 ░
//!   10.0 ┤
//!   3.16 ┤          ░
//!   1.00 ┤ ░    ░       ░
//!  0.316 ┤▓█▓██▓█▓██▓▓█▓█▓██
//!  0.100 ┤░░▒░░▒░░░▒░░▒░░░░▒
//! ```
//!
//! The layer graph draws one median for each second, and a median hides
//! the tail: nine fast probes and one that took a hundred times longer
//! have the same median as ten fast ones. Here every probe counts. Time
//! runs across, one column for each second. Latency runs up on a
//! logarithmic scale, so each row is a range of latency. A cell is the
//! denser, the more probes of its second fell into its range.
//!
//! The density is drawn with the shade characters `░▒▓█` in the terminal's
//! own text color. A shade character mixes the text color with the
//! background, so more probes look brighter on a dark terminal and darker
//! on a light one, and stand out more on both. That works the same with
//! 24-bit color, with 16 colors and with none, which fixed colors of
//! different brightness would not.
//!
//! A probe that got no answer has no latency, so it is in no row of the
//! scale. Leaving it out would make a second that lost half its probes
//! look like a quiet one. The row above the scale, marked `×`, counts
//! these probes in the same shades.

use std::time::Duration;

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Style;

use crate::history::ProbeSecond;
use crate::ui::scale::Scale;
use crate::ui::theme::Theme;

/// The shades of a cell, from few probes to many.
pub const SHADES: [&str; 4] = ["░", "▒", "▓", "█"];

/// Rows at the top of the heatmap that are not part of the latency scale:
/// the row of the probes without an answer.
pub const UNANSWERED_ROWS: u16 = 1;

/// The probes of one second that the heatmap draws in one column.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct HeatColumn<'run> {
    /// The latency of every probe that was answered.
    pub latencies: &'run [Duration],
    /// Number of probes that got no answer, or an error for an answer.
    pub unanswered: u64,
}

impl<'run> HeatColumn<'run> {
    /// Builds the column for the probes of one kind in one second.
    pub fn from_probe_second(probe: &'run ProbeSecond) -> Self {
        Self {
            latencies: probe.latencies(),
            unanswered: probe.lost() + probe.error_replies(),
        }
    }
}

/// Returns the scale whose rows hold every latency of the given columns.
pub fn scale_for(columns: &[HeatColumn<'_>]) -> Scale {
    let mut lowest: Option<Duration> = None;
    let mut highest: Option<Duration> = None;
    for column in columns {
        for &latency in column.latencies {
            if lowest.is_none_or(|lowest| latency < lowest) {
                lowest = Some(latency);
            }
            if highest.is_none_or(|highest| latency > highest) {
                highest = Some(latency);
            }
        }
    }
    Scale::logarithmic_for_samples(lowest, highest)
}

/// Returns the row, counted from the bottom, that a latency falls into on
/// a scale divided into `rows` rows.
///
/// A row holds the latencies from its lower edge up to, but not including,
/// its upper edge. The latency at the very top of the scale belongs to the
/// highest row.
///
/// # Panics
///
/// Panics if `rows` is zero, because there is then no row to return.
pub fn row_of(latency: Duration, scale: Scale, rows: u16) -> u16 {
    assert!(rows > 0, "a scale without rows has no row for a latency");
    let position = scale.position(latency) * f64::from(rows);
    // The position is between 0 and `rows`, so the conversion cannot
    // overflow. It drops the fraction, which is the place within the row.
    let row = position as u16;
    row.min(rows - 1)
}

/// Returns how many of the column's probes fall into each row of a scale
/// divided into `rows` rows, from the bottom row up.
pub fn counts_by_row(column: &HeatColumn<'_>, scale: Scale, rows: u16) -> Vec<u64> {
    let mut counts = vec![0; usize::from(rows)];
    if rows == 0 {
        return counts;
    }
    for &latency in column.latencies {
        counts[usize::from(row_of(latency, scale, rows))] += 1;
    }
    counts
}

/// Returns the shade of a cell that holds `count` probes when the fullest
/// cell in sight holds `fullest_count`. An empty cell has no shade and
/// stays blank.
///
/// The shades divide the counts from one to `fullest_count` into equal
/// steps, and the fullest cell has the last shade. A single probe always
/// gets some shade and is never left out: one slow probe among hundreds is
/// what the heatmap is there to show. It gets the lightest shade unless
/// the fullest cell holds fewer probes than there are shades.
pub fn shade_for(count: u64, fullest_count: u64) -> Option<&'static str> {
    if count == 0 || fullest_count == 0 {
        return None;
    }
    let shade_count = SHADES.len() as u64;
    // The count is from 1 to `fullest_count` here, which makes the level a
    // whole number from 1 to the number of shades. Rounding up is what
    // keeps a single probe from getting no shade.
    let count = count.min(fullest_count);
    let level = (count * shade_count).div_ceil(fullest_count);
    Some(SHADES[(level - 1) as usize])
}

/// The probes of one column, counted by the cell they are drawn in.
#[derive(Debug, Clone, PartialEq, Eq)]
struct CellCounts {
    /// The answered probes in each row of the scale, from the bottom row
    /// up.
    by_row: Vec<u64>,
    /// The probes without an answer, which the row above the scale shows.
    unanswered: u64,
}

/// Draws the heatmap into `area`: the row of unanswered probes at the top
/// and the rows of `scale` below it, with the oldest column at the left.
///
/// Columns that do not fit in the width of the area are not drawn, so the
/// caller passes as many as it has room for.
pub fn render(
    area: Rect,
    buffer: &mut Buffer,
    columns: &[HeatColumn<'_>],
    scale: Scale,
    theme: &Theme,
) {
    if area.height <= UNANSWERED_ROWS {
        return;
    }
    let scale_rows = area.height - UNANSWERED_ROWS;
    // The probes of a column that is not drawn must not make the cells in
    // sight any lighter.
    let drawn_count = columns.len().min(usize::from(area.width));
    let counts_of_each = count_cells(&columns[..drawn_count], scale, scale_rows);
    let fullest_count = count_in_fullest_cell(&counts_of_each);

    for (x, counts) in (area.x..area.right()).zip(&counts_of_each) {
        render_column(area, x, buffer, counts, fullest_count, theme);
    }
}

/// Counts the probes of each column by the cell they are drawn in, on a
/// scale divided into `scale_rows` rows.
fn count_cells(columns: &[HeatColumn<'_>], scale: Scale, scale_rows: u16) -> Vec<CellCounts> {
    let mut counts_of_each = Vec::with_capacity(columns.len());
    for column in columns {
        counts_of_each.push(CellCounts {
            by_row: counts_by_row(column, scale, scale_rows),
            unanswered: column.unanswered,
        });
    }
    counts_of_each
}

/// Returns the number of probes in the fullest cell of the given columns.
/// It is what [`shade_for`] measures every other cell against.
fn count_in_fullest_cell(counts_of_each: &[CellCounts]) -> u64 {
    let mut fullest_count: u64 = 0;
    for counts in counts_of_each {
        fullest_count = fullest_count.max(counts.unanswered);
        for &count in &counts.by_row {
            fullest_count = fullest_count.max(count);
        }
    }
    fullest_count
}

/// Draws one column into the cells of `area` at `x`: the probes without an
/// answer in the top row, in the color of a lost probe, and the others in
/// the rows of the scale below it.
fn render_column(
    area: Rect,
    x: u16,
    buffer: &mut Buffer,
    counts: &CellCounts,
    fullest_count: u64,
    theme: &Theme,
) {
    if let Some(shade) = shade_for(counts.unanswered, fullest_count) {
        set_cell(buffer, x, area.y, shade, theme.lost_style());
    }
    for (row, &count) in (0_u16..).zip(&counts.by_row) {
        if let Some(shade) = shade_for(count, fullest_count) {
            let y = area.bottom() - 1 - row;
            set_cell(buffer, x, y, shade, Style::new());
        }
    }
}

/// Writes one cell. A position outside the buffer is ignored, so drawing
/// never panics on a terminal that has just become smaller.
fn set_cell(buffer: &mut Buffer, x: u16, y: u16, symbol: &str, style: Style) {
    if let Some(cell) = buffer.cell_mut((x, y)) {
        cell.set_symbol(symbol);
        cell.set_style(style);
    }
}

#[cfg(test)]
mod tests {
    use ratatui::style::Color;

    use super::*;
    use crate::ui::theme::ColorMode;

    fn micros(value: u64) -> Duration {
        Duration::from_micros(value)
    }

    fn latencies(values: &[u64]) -> Vec<Duration> {
        let mut latencies = Vec::new();
        for &value in values {
            latencies.push(micros(value));
        }
        latencies
    }

    /// A scale from 0.1 ms to 10 ms: two powers of ten.
    fn two_powers_of_ten() -> Scale {
        Scale::Logarithmic {
            bottom: micros(100),
            top: micros(10_000),
        }
    }

    fn draw(columns: &[HeatColumn<'_>], scale: Scale, width: u16, height: u16) -> Buffer {
        let area = Rect::new(0, 0, width, height);
        let mut buffer = Buffer::empty(area);
        let theme = Theme::new(ColorMode::TrueColor);
        render(area, &mut buffer, columns, scale, &theme);
        buffer
    }

    fn rows_of(buffer: &Buffer) -> Vec<String> {
        let mut rows = Vec::new();
        for y in 0..buffer.area().height {
            let mut row = String::new();
            for x in 0..buffer.area().width {
                row.push_str(buffer[(x, y)].symbol());
            }
            rows.push(row);
        }
        rows
    }

    #[test]
    fn a_row_holds_the_latencies_from_its_lower_edge_up_to_its_upper_edge() {
        // Two powers of ten on four rows: the rows begin at 0.1 ms, at
        // 0.316 ms (half a power of ten above), at 1 ms and at 3.16 ms.
        let scale = two_powers_of_ten();
        assert_eq!(row_of(micros(100), scale, 4), 0);
        assert_eq!(row_of(micros(316), scale, 4), 0);
        assert_eq!(row_of(micros(317), scale, 4), 1);
        assert_eq!(row_of(micros(999), scale, 4), 1);
        assert_eq!(row_of(micros(1_001), scale, 4), 2);
        assert_eq!(row_of(micros(3_170), scale, 4), 3);
        assert_eq!(row_of(micros(9_999), scale, 4), 3);
    }

    #[test]
    fn latencies_at_and_beyond_the_ends_of_the_scale_are_in_the_end_rows() {
        let scale = two_powers_of_ten();
        // The top of the scale itself belongs to the highest row.
        assert_eq!(row_of(micros(10_000), scale, 4), 3);
        assert_eq!(row_of(micros(50_000), scale, 4), 3);
        assert_eq!(row_of(micros(20), scale, 4), 0);
        assert_eq!(row_of(Duration::ZERO, scale, 4), 0);
    }

    #[test]
    fn every_probe_of_a_column_is_counted_in_one_row() {
        // Eight probes around 0.2 ms, one at 0.5 ms and one at 4 ms.
        let samples = latencies(&[190, 200, 205, 210, 215, 220, 230, 250, 500, 4_000]);
        let column = HeatColumn {
            latencies: &samples,
            unanswered: 0,
        };
        assert_eq!(counts_by_row(&column, two_powers_of_ten(), 4), [8, 1, 0, 1]);
    }

    #[test]
    fn the_shade_grows_with_the_count_in_equal_steps() {
        // With 8 in the fullest cell, each shade covers two counts.
        assert_eq!(shade_for(0, 8), None);
        assert_eq!(shade_for(1, 8), Some("░"));
        assert_eq!(shade_for(2, 8), Some("░"));
        assert_eq!(shade_for(3, 8), Some("▒"));
        assert_eq!(shade_for(4, 8), Some("▒"));
        assert_eq!(shade_for(5, 8), Some("▓"));
        assert_eq!(shade_for(6, 8), Some("▓"));
        assert_eq!(shade_for(7, 8), Some("█"));
        assert_eq!(shade_for(8, 8), Some("█"));
    }

    #[test]
    fn a_single_probe_is_never_left_out() {
        assert_eq!(shade_for(1, 1), Some("█"));
        assert_eq!(shade_for(1, 3), Some("▒"));
        assert_eq!(shade_for(1, 1_000), Some("░"));
        // Nothing in sight at all: nothing to draw.
        assert_eq!(shade_for(0, 0), None);
    }

    #[test]
    fn a_count_above_the_fullest_gets_the_last_shade() {
        assert_eq!(shade_for(9, 8), Some("█"));
    }

    #[test]
    fn the_scale_covers_every_latency_of_the_columns() {
        let first = latencies(&[250, 300]);
        let second = latencies(&[280, 45_000]);
        let columns = [
            HeatColumn {
                latencies: &first,
                unanswered: 0,
            },
            HeatColumn {
                latencies: &second,
                unanswered: 3,
            },
        ];
        assert_eq!(
            scale_for(&columns),
            Scale::Logarithmic {
                bottom: micros(100),
                top: micros(100_000),
            }
        );
    }

    #[test]
    fn a_slow_probe_shows_as_a_cell_of_its_own_above_the_others() {
        // Three seconds of ten probes each. In the second one, one probe
        // took 4 ms. Its second has the same median as the others.
        let fast = latencies(&[190, 200, 205, 210, 215, 220, 230, 250, 260, 270]);
        let with_a_slow_one = latencies(&[190, 200, 205, 210, 215, 220, 230, 250, 260, 4_000]);
        let columns = [
            HeatColumn {
                latencies: &fast,
                unanswered: 0,
            },
            HeatColumn {
                latencies: &with_a_slow_one,
                unanswered: 0,
            },
            HeatColumn {
                latencies: &fast,
                unanswered: 0,
            },
        ];
        let buffer = draw(&columns, two_powers_of_ten(), 4, 5);
        assert_eq!(
            rows_of(&buffer),
            [
                "    ", // no probe without an answer
                " ░  ", // 3.16 to 10 ms: the slow probe
                "    ", // 1 to 3.16 ms
                "    ", // 0.316 to 1 ms
                "███ ", // 0.1 to 0.316 ms: ten, nine and ten probes
            ]
        );
    }

    #[test]
    fn probes_without_an_answer_are_counted_in_the_row_above_the_scale() {
        let half = latencies(&[200, 210, 220, 230, 240]);
        let all = latencies(&[200, 210, 220, 230, 240, 250, 260, 270, 280, 290]);
        let columns = [
            HeatColumn {
                latencies: &all,
                unanswered: 0,
            },
            // Half the probes of this second were lost.
            HeatColumn {
                latencies: &half,
                unanswered: 5,
            },
            // None of this second's probes was answered.
            HeatColumn {
                latencies: &[],
                unanswered: 10,
            },
        ];
        // Two rows of scale under the row of the unanswered probes: one
        // power of ten each.
        let buffer = draw(&columns, two_powers_of_ten(), 3, 3);
        assert_eq!(
            rows_of(&buffer),
            [
                " ▒█", // five and ten probes without an answer
                "   ", // 1 to 10 ms: no answer took that long
                "█▒ ", // 0.1 to 1 ms: ten and five answers
            ]
        );
        // The row above the scale has the color of a lost probe, and the
        // cells of the scale have the terminal's own.
        let theme = Theme::new(ColorMode::TrueColor);
        assert_eq!(Some(buffer[(2, 0)].fg), theme.lost_style().fg);
        assert_eq!(buffer[(0, 2)].fg, Color::Reset);
    }

    #[test]
    fn a_second_without_probes_stays_blank() {
        let some = latencies(&[200]);
        let columns = [
            HeatColumn::default(),
            HeatColumn {
                latencies: &some,
                unanswered: 0,
            },
        ];
        let buffer = draw(&columns, two_powers_of_ten(), 2, 3);
        assert_eq!(rows_of(&buffer), ["  ", "  ", " █"]);
    }

    #[test]
    fn a_column_beyond_the_width_of_the_area_is_not_drawn_and_sets_no_shade() {
        // The area has room for the first column only. The eight probes of
        // the second one are not in sight, so the single probe of the first
        // is the fullest cell there is and not one of the emptiest.
        let one = latencies(&[200]);
        let eight = latencies(&[200; 8]);
        let columns = [
            HeatColumn {
                latencies: &one,
                unanswered: 0,
            },
            HeatColumn {
                latencies: &eight,
                unanswered: 0,
            },
        ];
        let buffer = draw(&columns, two_powers_of_ten(), 1, 3);
        assert_eq!(rows_of(&buffer), [" ", " ", "█"]);
    }

    #[test]
    fn an_area_without_room_for_a_row_of_the_scale_is_left_alone() {
        let some = latencies(&[200]);
        let columns = [HeatColumn {
            latencies: &some,
            unanswered: 1,
        }];
        let buffer = draw(&columns, two_powers_of_ten(), 2, 1);
        assert_eq!(rows_of(&buffer), ["  "]);
        let buffer = draw(&columns, two_powers_of_ten(), 2, 0);
        assert!(rows_of(&buffer).is_empty());
    }
}
