//! The stacked latency graph: one column per second, split into bands.
//!
//! A column's height is the median latency of the deepest probe in that
//! second. It is split into colored bands, network at the bottom, then the
//! RPC layer, then the metadata path, so that the eye sees at once which
//! layer a slow second belongs to.
//!
//! The graph is drawn with the block characters `▁▂▃▄▅▆▇█`, which fill a
//! character cell from the bottom in eighths. That gives eight levels of
//! height per row of text. A cell has one character and so only two colors,
//! one for the character and one behind it. [`choose_fill`] decides what to
//! draw when more than two things meet in a cell.
//!
//! The file follows a column on its way to the screen. [`cell_coverage`]
//! finds what lies in each cell, [`choose_fill`] decides what the cell
//! shows of it, and [`render`] paints the cells.
//!
//! Two kinds of second must never look like a latency of zero. A second
//! without any sample yet is left blank. A second whose probes went
//! unanswered gets a red `×`. The reverse holds as well: a latency too small
//! for the scale to show still gets the lowest block, so that its second
//! does not look like one without a sample.
//!
//! Without color each band is drawn with a character of its own, and a
//! cell shows one band only; see `fill_without_color`.

use std::time::Duration;

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Style;

use crate::history::{Band, Column};
use crate::ui::scale::Scale;
use crate::ui::theme::{Theme, UNANSWERED_MARK};

/// The characters that fill a cell from the bottom, by the number of eighths
/// they fill: from `BLOCKS[0]`, which fills nothing, to `BLOCKS[8]`, which
/// fills the cell.
const BLOCKS: [&str; 9] = [" ", "▁", "▂", "▃", "▄", "▅", "▆", "▇", "█"];

/// Number of levels the block characters give one cell. It is the last
/// position in [`BLOCKS`].
const EIGHTHS: f64 = 8.0;

/// The block that fills a whole cell.
const FULL_BLOCK: &str = BLOCKS[8];

/// The lowest block there is. It marks a latency too small to have a
/// height in the graph.
const LOWEST_BLOCK: &str = BLOCKS[1];

/// A share of a cell below this is rounding noise from the arithmetic, and
/// not something to draw.
const NEGLIGIBLE_SHARE: f64 = 1e-9;

/// One of the things that can be seen in a cell of the graph. Several of
/// them can meet in one cell.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CellPart {
    /// A band of the column.
    Band(Band),
    /// The empty space above the column.
    Background,
}

/// How much of one cell a part covers.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Coverage {
    /// The part.
    pub part: CellPart,
    /// The share of the cell's height it covers, between 0 and 1.
    pub share: f64,
}

/// What is drawn in one cell.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CellFill {
    /// The whole cell shows one part.
    Whole(CellPart),
    /// The cell shows two parts, one above the other.
    Split {
        /// The part at the bottom of the cell.
        lower: CellPart,
        /// The part at the top of the cell.
        upper: CellPart,
        /// How many eighths of the cell the lower part fills, from 1 to 7.
        lower_eighths: u8,
    },
}

/// Returns how much of the cell in row `row`, counted from the bottom, each
/// part of `column` covers. The parts are in stacking order, bottom first.
///
/// A band that does not reach into the cell is left out. The background is
/// always there as the last part, with a share of zero if the bands fill
/// the cell.
///
/// The graph is `rows` cells high, and `scale` says where in that height a
/// latency lies.
pub fn cell_coverage(column: &Column, row: u16, rows: u16, scale: Scale) -> Vec<Coverage> {
    // Everything here is counted in rows, so a cell is one unit high.
    let cell_bottom = f64::from(row);
    let cell_top = cell_bottom + 1.0;

    let mut parts = Vec::new();
    let mut covered = 0.0;
    let mut segment_bottom: f64 = 0.0;
    let mut latency_below = Duration::ZERO;
    for segment in &column.segments {
        let latency_at_top = latency_below + segment.thickness;
        let segment_top = scale.position(latency_at_top) * f64::from(rows);
        let overlap = segment_top.min(cell_top) - segment_bottom.max(cell_bottom);
        if overlap > 0.0 {
            covered += overlap;
            parts.push(Coverage {
                part: CellPart::Band(segment.band),
                share: overlap,
            });
        }
        segment_bottom = segment_top;
        latency_below = latency_at_top;
    }
    parts.push(Coverage {
        part: CellPart::Background,
        share: (1.0 - covered).max(0.0),
    });
    parts
}

/// Decides what to draw in a cell that the given parts share. `parts` is
/// in stacking order, bottom first.
///
/// A cell can show two parts, as a block character in one color on a
/// background of another. Usually that is enough: most cells lie inside one
/// band, and the rest contain one edge between two parts. But when the
/// bands are thin, a single cell can contain a piece of the network band, a
/// piece of the RPC band and a piece of the metadata band, and the empty
/// space above them as well.
///
/// The rule then is to draw the two parts that cover the most of the cell,
/// in their order. A part that is left out covers the least of the cell,
/// so leaving it out changes the picture the least. If two parts cover
/// equally much, the lower one is kept, so the result never depends on
/// chance.
///
/// The room of a part that is left out goes to the drawn part next to it:
///
/// - Below the lower drawn part, it goes to that part.
/// - Above the upper drawn part, it goes to that part.
/// - Between the two, it is shared equally. But if the upper drawn part is
///   the background, the lower one takes all of it. The empty space above a
///   column never grows, so the column keeps its height, which is the
///   latency the graph is there to show.
///
/// The background can be the part that is left out: two bands fill most
/// of the cell in which the column ends. The upper band then fills the
/// cell to its top, and the column is drawn too high by what was empty,
/// which is less than a third of a cell.
///
/// The edge between the two drawn parts is then rounded to the nearest
/// eighth of the cell. If that puts it at the bottom or the top of the
/// cell, the cell shows one part only.
pub fn choose_fill(parts: &[Coverage]) -> CellFill {
    // The positions in the stack of the parts that are in the cell at all.
    let mut present: Vec<usize> = Vec::new();
    for (position, coverage) in parts.iter().enumerate() {
        if coverage.share > NEGLIGIBLE_SHARE {
            present.push(position);
        }
    }
    // The part with the largest share comes first. The sort is stable, so
    // of two parts with the same share the one that is lower in the stack
    // stays in front.
    present.sort_by(|&first, &second| parts[second].share.total_cmp(&parts[first].share));

    match present.as_slice() {
        [] => CellFill::Whole(CellPart::Background),
        [only] => CellFill::Whole(parts[*only].part),
        [largest, second_largest, ..] => {
            let lower_position = *largest.min(second_largest);
            let upper_position = *largest.max(second_largest);
            split_at_positions(parts, lower_position, upper_position)
        }
    }
}

/// Divides a cell between the parts at two positions of the stack, giving
/// them the room of the parts that are left out as [`choose_fill`]
/// describes.
fn split_at_positions(
    parts: &[Coverage],
    lower_position: usize,
    upper_position: usize,
) -> CellFill {
    let lower = parts[lower_position].part;
    let upper = parts[upper_position].part;

    let mut up_to_lower = 0.0;
    for coverage in &parts[..=lower_position] {
        up_to_lower += coverage.share;
    }
    let mut between = 0.0;
    for coverage in &parts[lower_position + 1..upper_position] {
        between += coverage.share;
    }
    let share_of_between_for_lower = if upper == CellPart::Background {
        1.0
    } else {
        0.5
    };
    let edge = up_to_lower + between * share_of_between_for_lower;

    let eighths = (edge * EIGHTHS).round();
    if eighths < 1.0 {
        CellFill::Whole(upper)
    } else if eighths >= EIGHTHS {
        CellFill::Whole(lower)
    } else {
        CellFill::Split {
            lower,
            upper,
            // The value is a whole number from 1 to 7 here.
            lower_eighths: eighths as u8,
        }
    }
}

/// Returns what a cell with the given fill shows when there is no color.
///
/// Without color a cell can show one part only, so it shows the part that
/// covers more of it. The graph then has one level per row instead of
/// eight.
fn fill_without_color(fill: CellFill) -> CellFill {
    match fill {
        CellFill::Whole(part) => CellFill::Whole(part),
        CellFill::Split {
            lower,
            upper,
            lower_eighths,
        } => {
            let lower_covers_more = f64::from(lower_eighths) >= EIGHTHS / 2.0;
            CellFill::Whole(if lower_covers_more { lower } else { upper })
        }
    }
}

/// Draws the columns into `area`, the oldest at the left edge, one cell wide
/// each. `scale` says which latencies the bottom and the top of the area
/// stand for.
///
/// Columns that do not fit in the width of the area are not drawn, so the
/// caller passes as many as it has room for.
pub fn render(area: Rect, buffer: &mut Buffer, columns: &[Column], scale: Scale, theme: &Theme) {
    if area.height == 0 {
        return;
    }
    for (x, column) in (area.x..area.right()).zip(columns) {
        render_column(area, x, buffer, column, scale, theme);
    }
}

/// Draws one column into the cells of `area` at `x`: its bands, the
/// smallest mark if the bands are too low to show, and the mark of an
/// unanswered second.
fn render_column(
    area: Rect,
    x: u16,
    buffer: &mut Buffer,
    column: &Column,
    scale: Scale,
    theme: &Theme,
) {
    let baseline_y = area.bottom() - 1;

    let mut rows_shown = render_bands(area, x, buffer, column, scale, theme);

    // A column that has a latency, but one too small to show a band in any
    // cell, would be empty and say that there is no data. It gets the
    // smallest mark there is.
    if rows_shown == 0
        && let Some(band) = thickest_band(column)
    {
        paint_smallest_mark(buffer, x, baseline_y, band, theme);
        rows_shown = 1;
    }

    if column.is_unanswered {
        let y = baseline_y - unanswered_mark_row(rows_shown, area.height);
        set_cell(buffer, x, y, UNANSWERED_MARK, theme.lost_style());
    }
}

/// Draws the bands of one column: for each row of `area`, what
/// [`choose_fill`] makes of the parts in that cell.
///
/// Returns in how many rows the column shows a band. The bands stand on
/// one another without a gap, so these are the lowest rows of the area.
fn render_bands(
    area: Rect,
    x: u16,
    buffer: &mut Buffer,
    column: &Column,
    scale: Scale,
    theme: &Theme,
) -> u16 {
    let mut rows_shown: u16 = 0;
    for row in 0..area.height {
        let coverage = cell_coverage(column, row, area.height, scale);
        let mut fill = choose_fill(&coverage);
        if theme.is_monochrome() {
            fill = fill_without_color(fill);
        }
        let y = area.bottom() - 1 - row;
        paint_fill(buffer, x, y, fill, theme);
        if fill != CellFill::Whole(CellPart::Background) {
            rows_shown = row + 1;
        }
    }
    rows_shown
}

/// Returns the band that makes up the most of a column's latency, or `None`
/// for a column without a latency. Of two bands of the same thickness it is
/// the lower one.
///
/// The smallest mark stands for the whole column, so it names this band.
/// A column that is a little higher shows the same band, because
/// [`choose_fill`] keeps what covers the most of a cell.
fn thickest_band(column: &Column) -> Option<Band> {
    let mut thickest = column.segments.first()?;
    for segment in &column.segments {
        if segment.thickness > thickest.thickness {
            thickest = segment;
        }
    }
    Some(thickest.band)
}

/// Returns the row, counted from the bottom, for the mark of an unanswered
/// second in a graph `rows` high, of which there is at least one.
///
/// It is the first row above the `rows_shown` rows in which the column
/// shows something. That is the baseline if no probe was answered at all.
/// The rows are counted as they are drawn and not worked out from the
/// height of the column, because a column that reaches only a little way
/// into a row shows nothing there, and the mark would hang a row above it.
///
/// In a graph too low to have a row free, the mark replaces the top of the
/// column. That the deepest probe went unanswered matters more than the
/// exact height of what the shallower probes measured.
fn unanswered_mark_row(rows_shown: u16, rows: u16) -> u16 {
    rows_shown.min(rows - 1)
}

/// Paints one cell with its fill. A cell that shows only the background is
/// left as it is.
fn paint_fill(buffer: &mut Buffer, x: u16, y: u16, fill: CellFill, theme: &Theme) {
    match fill {
        CellFill::Whole(CellPart::Background) => {}
        CellFill::Whole(CellPart::Band(band)) => paint_whole_cell(buffer, x, y, band, theme),
        CellFill::Split {
            lower,
            upper,
            lower_eighths,
        } => paint_split_cell(buffer, x, y, lower, upper, lower_eighths, theme),
    }
}

/// Paints a cell that one band fills: a full block in the band's color, or
/// without color the band's own character.
fn paint_whole_cell(buffer: &mut Buffer, x: u16, y: u16, band: Band, theme: &Theme) {
    if theme.is_monochrome() {
        set_cell(buffer, x, y, Theme::band_shade(band), Style::new());
    } else {
        set_cell(buffer, x, y, FULL_BLOCK, theme.band_style(band));
    }
}

/// Paints a cell that two parts share: the block as high as the lower part,
/// in that part's color, on the color of the upper part.
///
/// Only a display with color has such cells. Without color,
/// [`fill_without_color`] has made every cell whole before it is painted.
fn paint_split_cell(
    buffer: &mut Buffer,
    x: u16,
    y: u16,
    lower: CellPart,
    upper: CellPart,
    lower_eighths: u8,
    theme: &Theme,
) {
    let mut style = Style::new();
    if let CellPart::Band(band) = lower {
        style = style.fg(theme.band_color(band));
    }
    if let CellPart::Band(band) = upper {
        style = style.bg(theme.band_color(band));
    }
    set_cell(buffer, x, y, BLOCKS[usize::from(lower_eighths)], style);
}

/// Paints the mark of a latency too small to have a height in the graph:
/// the lowest block in the band's color, or without color the band's own
/// character.
fn paint_smallest_mark(buffer: &mut Buffer, x: u16, y: u16, band: Band, theme: &Theme) {
    if theme.is_monochrome() {
        set_cell(buffer, x, y, Theme::band_shade(band), Style::new());
    } else {
        set_cell(buffer, x, y, LOWEST_BLOCK, theme.band_style(band));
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
    use crate::history::Segment;
    use crate::ui::theme::ColorMode;

    const NETWORK: CellPart = CellPart::Band(Band::Network);
    const RPC: CellPart = CellPart::Band(Band::Rpc);
    const METADATA: CellPart = CellPart::Band(Band::Metadata);
    const BACKGROUND: CellPart = CellPart::Background;

    fn coverage(part: CellPart, share: f64) -> Coverage {
        Coverage { part, share }
    }

    fn column(segments: &[(Band, u64)]) -> Column {
        Column {
            segments: segments
                .iter()
                .map(|&(band, micros)| Segment {
                    band,
                    thickness: Duration::from_micros(micros),
                })
                .collect(),
            is_unanswered: false,
        }
    }

    fn unanswered(mut column: Column) -> Column {
        column.is_unanswered = true;
        column
    }

    /// Returns the linear scale that tops out at `top_micros`.
    fn linear(top_micros: u64) -> Scale {
        Scale::Linear {
            top: Duration::from_micros(top_micros),
        }
    }

    /// Draws the columns into a buffer of their number by `rows` cells with
    /// a linear scale that tops out at `scale_top_micros`.
    fn draw(columns: &[Column], rows: u16, scale_top_micros: u64, mode: ColorMode) -> Buffer {
        let area = Rect::new(0, 0, columns.len() as u16, rows);
        let mut buffer = Buffer::empty(area);
        render(
            area,
            &mut buffer,
            columns,
            linear(scale_top_micros),
            &Theme::new(mode),
        );
        buffer
    }

    /// Returns the symbols of one column of the buffer, bottom row first.
    fn symbols_from_the_bottom(buffer: &Buffer, x: u16) -> Vec<String> {
        let area = *buffer.area();
        (0..area.height)
            .rev()
            .map(|y| buffer[(x, y)].symbol().to_string())
            .collect()
    }

    fn color_of(band: Band) -> Color {
        Theme::new(ColorMode::TrueColor).band_color(band)
    }

    // How much of a cell each part covers.

    #[test]
    fn coverage_follows_the_stack_through_the_rows() {
        // Four rows and a scale of 2000: each row is 500 high. The column is
        // network 250, RPC 500, metadata 500, and ends at 1250.
        let column = column(&[
            (Band::Network, 250),
            (Band::Rpc, 500),
            (Band::Metadata, 500),
        ]);
        let shares = |row: u16| -> Vec<(CellPart, f64)> {
            cell_coverage(&column, row, 4, linear(2000))
                .iter()
                .map(|coverage| (coverage.part, (coverage.share * 1000.0).round() / 1000.0))
                .collect()
        };
        // Row 0 is 0 to 500: all of the network band, half of the RPC band.
        assert_eq!(shares(0), [(NETWORK, 0.5), (RPC, 0.5), (BACKGROUND, 0.0)]);
        // Row 1 is 500 to 1000: the rest of RPC, then metadata.
        assert_eq!(shares(1), [(RPC, 0.5), (METADATA, 0.5), (BACKGROUND, 0.0)]);
        // Row 2 is 1000 to 1500: metadata up to 1250, then nothing.
        assert_eq!(shares(2), [(METADATA, 0.5), (BACKGROUND, 0.5)]);
        assert_eq!(shares(3), [(BACKGROUND, 1.0)]);
    }

    #[test]
    fn on_a_logarithmic_scale_coverage_follows_the_ratios() {
        // Four rows from 0.01 ms to 100 ms: each row is one power of ten.
        // The column is network 0.1 ms, RPC up to 1 ms, metadata up to
        // 3.162 ms, which is half a power of ten above 1 ms.
        let column = column(&[
            (Band::Network, 100),
            (Band::Rpc, 900),
            (Band::Metadata, 2_162),
        ]);
        let scale = Scale::Logarithmic {
            bottom: Duration::from_micros(10),
            top: Duration::from_millis(100),
        };
        let shares = |row: u16| -> Vec<(CellPart, f64)> {
            cell_coverage(&column, row, 4, scale)
                .iter()
                .map(|coverage| (coverage.part, (coverage.share * 100.0).round() / 100.0))
                .collect()
        };
        // The network band reaches from the bottom of the scale to 0.1 ms:
        // the whole lowest row, although it is a thirtieth of the column.
        assert_eq!(shares(0), [(NETWORK, 1.0), (BACKGROUND, 0.0)]);
        assert_eq!(shares(1), [(RPC, 1.0), (BACKGROUND, 0.0)]);
        assert_eq!(shares(2), [(METADATA, 0.5), (BACKGROUND, 0.5)]);
        assert_eq!(shares(3), [(BACKGROUND, 1.0)]);
    }

    // The choice of what a cell shows.

    #[test]
    fn a_cell_inside_one_band_shows_that_band() {
        assert_eq!(
            choose_fill(&[coverage(RPC, 1.0), coverage(BACKGROUND, 0.0)]),
            CellFill::Whole(RPC)
        );
    }

    #[test]
    fn an_empty_cell_is_background() {
        assert_eq!(
            choose_fill(&[coverage(BACKGROUND, 1.0)]),
            CellFill::Whole(BACKGROUND)
        );
        assert_eq!(choose_fill(&[]), CellFill::Whole(BACKGROUND));
    }

    #[test]
    fn two_parts_split_the_cell_at_the_nearest_eighth() {
        // Three eighths are 0.375, and 0.4 is nearer to that than to a half.
        assert_eq!(
            choose_fill(&[coverage(NETWORK, 0.4), coverage(RPC, 0.6)]),
            CellFill::Split {
                lower: NETWORK,
                upper: RPC,
                lower_eighths: 3,
            }
        );
        // The top of a column: a band below, the background above.
        assert_eq!(
            choose_fill(&[coverage(METADATA, 0.75), coverage(BACKGROUND, 0.25)]),
            CellFill::Split {
                lower: METADATA,
                upper: BACKGROUND,
                lower_eighths: 6,
            }
        );
    }

    #[test]
    fn a_sliver_that_rounds_to_nothing_is_not_drawn() {
        // 0.05 of a cell is less than half an eighth.
        assert_eq!(
            choose_fill(&[coverage(NETWORK, 0.05), coverage(RPC, 0.95)]),
            CellFill::Whole(RPC)
        );
        assert_eq!(
            choose_fill(&[coverage(NETWORK, 0.95), coverage(RPC, 0.05)]),
            CellFill::Whole(NETWORK)
        );
    }

    #[test]
    fn of_three_parts_the_two_largest_are_drawn_in_their_order() {
        // The RPC band in the middle is the thinnest and is left out. The
        // other two cover the cell in equal shares, so they split it in half.
        assert_eq!(
            choose_fill(&[
                coverage(NETWORK, 0.4),
                coverage(RPC, 0.2),
                coverage(METADATA, 0.4),
            ]),
            CellFill::Split {
                lower: NETWORK,
                upper: METADATA,
                lower_eighths: 4,
            }
        );
        // Here the network band at the bottom is the thinnest. The RPC band
        // above it takes its room and reaches up to 0.4, which is nearest
        // to three eighths.
        assert_eq!(
            choose_fill(&[
                coverage(NETWORK, 0.1),
                coverage(RPC, 0.3),
                coverage(METADATA, 0.6),
            ]),
            CellFill::Split {
                lower: RPC,
                upper: METADATA,
                lower_eighths: 3,
            }
        );
    }

    #[test]
    fn the_background_counts_as_a_part_when_four_meet() {
        // Three thin bands and mostly empty space: the background and the
        // largest band are drawn. The band takes the room of the other two,
        // so the column still ends at 0.4 of the cell, which is nearest to
        // three eighths.
        assert_eq!(
            choose_fill(&[
                coverage(NETWORK, 0.1),
                coverage(RPC, 0.2),
                coverage(METADATA, 0.1),
                coverage(BACKGROUND, 0.6),
            ]),
            CellFill::Split {
                lower: RPC,
                upper: BACKGROUND,
                lower_eighths: 3,
            }
        );
    }

    #[test]
    fn of_equal_parts_the_lower_ones_are_kept() {
        // The metadata band on top is left out, and the RPC band below it
        // takes its room. The network band keeps its third of the cell,
        // which is nearest to three eighths.
        let third = 1.0 / 3.0;
        assert_eq!(
            choose_fill(&[
                coverage(NETWORK, third),
                coverage(RPC, third),
                coverage(METADATA, third),
            ]),
            CellFill::Split {
                lower: NETWORK,
                upper: RPC,
                lower_eighths: 3,
            }
        );
    }

    #[test]
    fn a_column_keeps_its_height_when_its_thin_bands_share_a_cell() {
        // A healthy endpoint on a coarse scale: network 0.18, RPC 0.10 and
        // metadata 0.34 of the cell, and empty space above. The background
        // and the metadata band are the largest. The column still ends at
        // 0.62 of the cell, five eighths, and is not drawn shorter because
        // two of its bands cannot be shown.
        assert_eq!(
            choose_fill(&[
                coverage(NETWORK, 0.18),
                coverage(RPC, 0.10),
                coverage(METADATA, 0.34),
                coverage(BACKGROUND, 0.38),
            ]),
            CellFill::Split {
                lower: METADATA,
                upper: BACKGROUND,
                lower_eighths: 5,
            }
        );
    }

    #[test]
    fn a_band_left_out_between_two_drawn_bands_is_shared_between_them() {
        // The RPC band in the middle has 0.25 of the cell. Half of it goes
        // to each neighbour, so the edge is at 0.25 + 0.125, three eighths.
        assert_eq!(
            choose_fill(&[
                coverage(NETWORK, 0.25),
                coverage(RPC, 0.25),
                coverage(METADATA, 0.5),
            ]),
            CellFill::Split {
                lower: NETWORK,
                upper: METADATA,
                lower_eighths: 3,
            }
        );
    }

    #[test]
    fn without_color_a_split_cell_shows_the_part_that_covers_more() {
        let split = |lower_eighths: u8| CellFill::Split {
            lower: NETWORK,
            upper: BACKGROUND,
            lower_eighths,
        };
        assert_eq!(fill_without_color(split(3)), CellFill::Whole(BACKGROUND));
        // Of two halves the lower one is shown.
        assert_eq!(fill_without_color(split(4)), CellFill::Whole(NETWORK));
        assert_eq!(fill_without_color(split(7)), CellFill::Whole(NETWORK));
        assert_eq!(
            fill_without_color(CellFill::Whole(RPC)),
            CellFill::Whole(RPC)
        );
    }

    // The drawn cells.

    #[test]
    fn a_column_is_drawn_as_colored_blocks_from_the_bottom() {
        // Four rows of 500 each, as in the first test of coverage. Each cell
        // has two parts in equal shares, so each is a half block: the lower
        // part is the character and the upper part is behind it.
        let buffer = draw(
            &[column(&[
                (Band::Network, 250),
                (Band::Rpc, 500),
                (Band::Metadata, 500),
            ])],
            4,
            2000,
            ColorMode::TrueColor,
        );
        assert_eq!(symbols_from_the_bottom(&buffer, 0), ["▄", "▄", "▄", " "]);

        let bottom = &buffer[(0, 3)];
        assert_eq!(bottom.fg, color_of(Band::Network));
        assert_eq!(bottom.bg, color_of(Band::Rpc));
        let second = &buffer[(0, 2)];
        assert_eq!(second.fg, color_of(Band::Rpc));
        assert_eq!(second.bg, color_of(Band::Metadata));
        // The top of the column has the empty background behind it.
        let third = &buffer[(0, 1)];
        assert_eq!(third.fg, color_of(Band::Metadata));
        assert_eq!(third.bg, Color::Reset);
    }

    #[test]
    fn three_bands_in_one_cell_show_the_two_largest() {
        // One row with a scale of 1000. Network 100, RPC 300 and metadata
        // 600 all fall into the one cell and fill it. The network band is
        // the smallest and is left out. The RPC band takes its room and
        // reaches up to 0.4 of the cell, which is nearest to three eighths.
        let buffer = draw(
            &[column(&[
                (Band::Network, 100),
                (Band::Rpc, 300),
                (Band::Metadata, 600),
            ])],
            1,
            1000,
            ColorMode::TrueColor,
        );
        let cell = &buffer[(0, 0)];
        assert_eq!(cell.symbol(), "▃");
        assert_eq!(cell.fg, color_of(Band::Rpc));
        assert_eq!(cell.bg, color_of(Band::Metadata));
    }

    #[test]
    fn full_cells_are_full_blocks_in_the_color_of_their_band() {
        // Two rows of 500 each: the network band fills the lower one and
        // the RPC band the upper one.
        let buffer = draw(
            &[column(&[(Band::Network, 500), (Band::Rpc, 500)])],
            2,
            1000,
            ColorMode::TrueColor,
        );
        assert_eq!(symbols_from_the_bottom(&buffer, 0), ["█", "█"]);
        assert_eq!(buffer[(0, 1)].fg, color_of(Band::Network));
        assert_eq!(buffer[(0, 0)].fg, color_of(Band::Rpc));
    }

    #[test]
    fn columns_are_drawn_left_to_right_and_blank_seconds_stay_blank() {
        let buffer = draw(
            &[
                column(&[(Band::Network, 1000)]),
                Column::default(),
                column(&[(Band::Network, 500)]),
            ],
            2,
            1000,
            ColorMode::TrueColor,
        );
        assert_eq!(symbols_from_the_bottom(&buffer, 0), ["█", "█"]);
        // A second without data draws nothing at all, not a low column.
        assert_eq!(symbols_from_the_bottom(&buffer, 1), [" ", " "]);
        assert_eq!(symbols_from_the_bottom(&buffer, 2), ["█", " "]);
    }

    #[test]
    fn a_second_with_every_probe_lost_is_a_red_mark_on_the_baseline() {
        let buffer = draw(
            &[unanswered(Column::default())],
            4,
            1000,
            ColorMode::TrueColor,
        );
        assert_eq!(symbols_from_the_bottom(&buffer, 0), ["×", " ", " ", " "]);
        assert_eq!(
            Some(buffer[(0, 3)].fg),
            Theme::new(ColorMode::TrueColor).lost_style().fg
        );
    }

    #[test]
    fn an_unanswered_second_keeps_what_was_measured_and_is_marked_above_it() {
        // The handshake took 600 of a scale of 2000 in four rows: one full
        // row and a fifth of the next, which rounds to two eighths. The
        // mark goes in the first row above that.
        let buffer = draw(
            &[unanswered(column(&[(Band::Network, 600)]))],
            4,
            2000,
            ColorMode::TrueColor,
        );
        assert_eq!(symbols_from_the_bottom(&buffer, 0), ["█", "▂", "×", " "]);
    }

    #[test]
    fn the_unanswered_mark_is_in_the_first_row_above_the_cells_that_are_drawn() {
        // Four rows of 500. The handshake took 510: one full row and a
        // fiftieth of the next, which is too little to draw. The mark goes
        // in that row, on top of the block, and not a row higher.
        let buffer = draw(
            &[unanswered(column(&[(Band::Network, 510)]))],
            4,
            2000,
            ColorMode::TrueColor,
        );
        assert_eq!(symbols_from_the_bottom(&buffer, 0), ["█", "×", " ", " "]);
    }

    #[test]
    fn without_color_the_unanswered_mark_is_in_the_first_row_above_the_cells_that_are_drawn() {
        // Four rows of 500. The handshake took 600: one full row and a
        // fifth of the next. With color that fifth is a low block, and the
        // mark goes above it. Without color it is not drawn, so the mark
        // goes in its row.
        let buffer = draw(
            &[unanswered(column(&[(Band::Network, 600)]))],
            4,
            2000,
            ColorMode::Monochrome,
        );
        assert_eq!(symbols_from_the_bottom(&buffer, 0), ["░", "×", " ", " "]);
    }

    #[test]
    fn the_unanswered_mark_stands_on_the_mark_of_a_latency_too_small_to_see() {
        let buffer = draw(
            &[unanswered(column(&[(Band::Network, 4)]))],
            4,
            100_000,
            ColorMode::TrueColor,
        );
        assert_eq!(symbols_from_the_bottom(&buffer, 0), ["▁", "×", " ", " "]);
    }

    #[test]
    fn the_unanswered_mark_replaces_the_top_when_no_row_is_free() {
        let buffer = draw(
            &[unanswered(column(&[(Band::Network, 1000)]))],
            2,
            1000,
            ColorMode::TrueColor,
        );
        assert_eq!(symbols_from_the_bottom(&buffer, 0), ["█", "×"]);
    }

    #[test]
    fn a_latency_too_small_for_the_scale_is_still_visible() {
        // 10 of a scale of 100,000 is far less than half an eighth of the
        // lowest row. A blank column would claim there is no data.
        let buffer = draw(
            &[column(&[(Band::Network, 4), (Band::Rpc, 6)])],
            4,
            100_000,
            ColorMode::TrueColor,
        );
        assert_eq!(symbols_from_the_bottom(&buffer, 0), ["▁", " ", " ", " "]);
        // The mark names the band that is most of the latency.
        assert_eq!(buffer[(0, 3)].fg, color_of(Band::Rpc));
    }

    #[test]
    fn a_low_column_names_the_same_band_whether_or_not_it_reaches_a_block() {
        // Four rows of 25,000. The first column covers a thousandth of the
        // lowest row and gets the smallest mark. The second covers an eighth
        // of it and is drawn as a block of that height. Both are mostly
        // metadata.
        let buffer = draw(
            &[
                column(&[(Band::Network, 5), (Band::Metadata, 20)]),
                column(&[(Band::Network, 625), (Band::Metadata, 2500)]),
            ],
            4,
            100_000,
            ColorMode::TrueColor,
        );
        for x in [0, 1] {
            assert_eq!(symbols_from_the_bottom(&buffer, x), ["▁", " ", " ", " "]);
            assert_eq!(buffer[(x, 3)].fg, color_of(Band::Metadata));
        }
    }

    #[test]
    fn without_color_each_band_has_its_own_character() {
        // Three rows of 500: network fills the first, RPC the second, and
        // metadata covers 0.8 of the third.
        let buffer = draw(
            &[
                column(&[
                    (Band::Network, 500),
                    (Band::Rpc, 500),
                    (Band::Metadata, 400),
                ]),
                column(&[(Band::Unknown, 500), (Band::Metadata, 100)]),
                unanswered(Column::default()),
                column(&[(Band::Network, 1)]),
            ],
            3,
            1500,
            ColorMode::Monochrome,
        );
        assert_eq!(symbols_from_the_bottom(&buffer, 0), ["░", "▒", "▓"]);
        // The metadata band covers only a fifth of the second row here,
        // which is less than half, so that cell stays empty.
        assert_eq!(symbols_from_the_bottom(&buffer, 1), ["?", " ", " "]);
        assert_eq!(symbols_from_the_bottom(&buffer, 2), ["×", " ", " "]);
        // A tiny latency still shows as its band's character.
        assert_eq!(symbols_from_the_bottom(&buffer, 3), ["░", " ", " "]);
        for cell in buffer.content() {
            assert_eq!(cell.fg, Color::Reset);
            assert_eq!(cell.bg, Color::Reset);
        }
    }

    #[test]
    fn without_color_a_column_that_covers_less_than_half_a_cell_is_still_visible() {
        // Three rows of 500. The columns cover 0.07, 0.2 and 0.43 of the
        // lowest row. With color each is a low block. Without color a cell
        // shows a band only if the band covers about half of it or more, so
        // none of these has a cell to show. A blank column would claim
        // there is no data.
        let buffer = draw(
            &[
                column(&[(Band::Network, 35)]),
                column(&[(Band::Network, 60), (Band::Rpc, 40)]),
                column(&[(Band::Rpc, 215)]),
                column(&[(Band::Network, 60), (Band::Metadata, 140)]),
            ],
            3,
            1500,
            ColorMode::Monochrome,
        );
        assert_eq!(symbols_from_the_bottom(&buffer, 0), ["░", " ", " "]);
        assert_eq!(symbols_from_the_bottom(&buffer, 1), ["░", " ", " "]);
        assert_eq!(symbols_from_the_bottom(&buffer, 2), ["▒", " ", " "]);
        // The character is that of the band that is most of the latency,
        // which is the band a display with color shows for this column.
        assert_eq!(symbols_from_the_bottom(&buffer, 3), ["▓", " ", " "]);
    }

    #[test]
    fn a_column_below_the_bottom_of_a_logarithmic_scale_is_still_visible() {
        let columns = [column(&[(Band::Network, 5)])];
        let scale = Scale::Logarithmic {
            bottom: Duration::from_micros(10),
            top: Duration::from_millis(1),
        };
        let area = Rect::new(0, 0, 1, 2);
        let mut buffer = Buffer::empty(area);
        render(
            area,
            &mut buffer,
            &columns,
            scale,
            &Theme::new(ColorMode::TrueColor),
        );
        assert_eq!(symbols_from_the_bottom(&buffer, 0), ["▁", " "]);
    }

    #[test]
    fn drawing_into_an_area_of_no_size_does_nothing() {
        let columns = [column(&[(Band::Network, 500)])];
        let theme = Theme::new(ColorMode::TrueColor);
        let mut buffer = Buffer::empty(Rect::new(0, 0, 4, 4));
        render(
            Rect::new(0, 0, 0, 4),
            &mut buffer,
            &columns,
            linear(1000),
            &theme,
        );
        render(
            Rect::new(0, 0, 4, 0),
            &mut buffer,
            &columns,
            linear(1000),
            &theme,
        );
        assert_eq!(buffer, Buffer::empty(Rect::new(0, 0, 4, 4)));
    }

    #[test]
    fn columns_beyond_the_width_of_the_area_are_left_out() {
        let columns = vec![column(&[(Band::Network, 1000)]); 5];
        let area = Rect::new(1, 0, 2, 1);
        let mut buffer = Buffer::empty(Rect::new(0, 0, 5, 1));
        render(
            area,
            &mut buffer,
            &columns,
            linear(1000),
            &Theme::new(ColorMode::TrueColor),
        );
        let symbols: Vec<&str> = buffer.content().iter().map(|cell| cell.symbol()).collect();
        assert_eq!(symbols, [" ", "█", "█", " ", " "]);
    }
}
