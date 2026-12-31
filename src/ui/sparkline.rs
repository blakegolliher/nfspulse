//! The sparkline: the latency of an endpoint, second by second, in one row
//! of text. Each line of the compact list has one.
//!
//! ```text
//! ▂▂▂▂▃▂▂▂▂▇█▇▂▂▂××▂▂▂
//! ```
//!
//! One cell is one second, the newest at the right, as in the layer graph.
//! The block in a cell is as high as the column of that second, in the
//! eight steps that the block characters have. Its color is that of the
//! band that makes up the most of the latency.
//!
//! The layer graph is not simply drawn one row high here. In a cell that
//! several bands share, it shows the two that cover the most, and may leave
//! out the empty space above them. Among many rows that costs a third of a
//! row at most. Here the one row is the whole graph, and a second at two
//! thirds of the scale would look like one at its top. A sparkline keeps
//! the height and gives up the bands.
//!
//! The two kinds of second that must never look like a latency of zero are
//! told apart as in the layer graph. A second without a sample is blank,
//! and a second whose deepest probe went unanswered is a red `×`. A latency
//! too small for the scale still gets the lowest block.
//!
//! Without color the blocks are the same. They say how high the latency
//! was, and not which layer it was in.

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;

use crate::history::{Band, Column};
use crate::ui::layer_graph;
use crate::ui::scale::Scale;
use crate::ui::theme::{Theme, UNANSWERED_MARK};

/// What one cell of a sparkline shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mark {
    /// Nothing, because nothing is known about the second.
    Blank,
    /// The mark of a second in which the deepest probe got no answer.
    Unanswered,
    /// A block for the latency of the second.
    Block {
        /// How many eighths of the cell the block fills, from 1 to 8.
        eighths: u8,
        /// The band that makes up the most of the latency.
        band: Band,
    },
}

/// Returns what the cell of `column` shows. `scale` says which latencies
/// the bottom and the top of the row stand for.
///
/// A second in which the deepest probe went unanswered gets the mark for
/// that, whatever the shallower probes measured. Its full height is not
/// known, and a block would pass it off as a fast second.
pub fn mark_for(column: &Column, scale: Scale) -> Mark {
    if column.is_unanswered {
        return Mark::Unanswered;
    }
    let Some(band) = column.thickest_band() else {
        return Mark::Blank;
    };
    let eighths = (scale.position(column.height()) * layer_graph::EIGHTHS).round();
    Mark::Block {
        // A position lies between 0 and 1, so this is a whole number from
        // 0 to 8. A column too low for one eighth gets one all the same,
        // so that its second does not look like one without a sample.
        eighths: (eighths as u8).max(1),
        band,
    }
}

/// Draws one cell for each column into the row `area`, the oldest at the
/// left edge. `scale` says which latencies the bottom and the top of the
/// row stand for.
///
/// Columns that do not fit in the width of the area are not drawn, so the
/// caller passes as many as it has room for.
pub fn render(area: Rect, buffer: &mut Buffer, columns: &[Column], scale: Scale, theme: &Theme) {
    if area.height == 0 {
        return;
    }
    for (x, column) in (area.x..area.right()).zip(columns) {
        let (symbol, style) = match mark_for(column, scale) {
            Mark::Blank => continue,
            Mark::Unanswered => (UNANSWERED_MARK, theme.lost_style()),
            Mark::Block { eighths, band } => (
                layer_graph::BLOCKS[usize::from(eighths)],
                theme.band_style(band),
            ),
        };
        // A position outside the buffer is ignored, so drawing never
        // panics on a terminal that has just become smaller.
        if let Some(cell) = buffer.cell_mut((x, area.y)) {
            cell.set_symbol(symbol);
            cell.set_style(style);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use ratatui::style::Color;

    use super::*;
    use crate::history::Segment;
    use crate::ui::theme::ColorMode;

    /// A linear scale from zero to 1 ms, on which an eighth of the row is
    /// 125 microseconds.
    const SCALE: Scale = Scale::Linear {
        top: Duration::from_millis(1),
    };

    fn segment(band: Band, thickness_micros: u64) -> Segment {
        Segment {
            band,
            thickness: Duration::from_micros(thickness_micros),
        }
    }

    fn column(segments: &[Segment]) -> Column {
        Column {
            segments: segments.to_vec(),
            is_unanswered: false,
        }
    }

    fn unanswered(segments: &[Segment]) -> Column {
        Column {
            segments: segments.to_vec(),
            is_unanswered: true,
        }
    }

    /// Draws the columns into a row of `width` cells.
    fn draw(columns: &[Column], width: u16, mode: ColorMode) -> Buffer {
        let area = Rect::new(0, 0, width, 1);
        let mut buffer = Buffer::empty(area);
        render(area, &mut buffer, columns, SCALE, &Theme::new(mode));
        buffer
    }

    fn text_of(buffer: &Buffer) -> String {
        let mut text = String::new();
        for x in 0..buffer.area().width {
            text.push_str(buffer[(x, 0)].symbol());
        }
        text
    }

    #[test]
    fn a_block_is_as_high_as_its_column_in_eighths_of_the_row() {
        let height_of = |micros: u64| mark_for(&column(&[segment(Band::Network, micros)]), SCALE);
        let block = |eighths: u8| Mark::Block {
            eighths,
            band: Band::Network,
        };
        assert_eq!(height_of(125), block(1));
        assert_eq!(height_of(500), block(4));
        assert_eq!(height_of(1_000), block(8));
        // The height is rounded to the nearest eighth.
        assert_eq!(height_of(560), block(4));
        assert_eq!(height_of(565), block(5));
        // What is beyond the top of the scale is drawn at the top.
        assert_eq!(height_of(5_000), block(8));
    }

    #[test]
    fn the_height_is_that_of_all_bands_and_the_band_named_is_the_thickest() {
        let healthy = column(&[
            segment(Band::Network, 90),
            segment(Band::Rpc, 50),
            segment(Band::Metadata, 170),
        ]);
        // 310 microseconds are 2.48 eighths of a millisecond.
        assert_eq!(
            mark_for(&healthy, SCALE),
            Mark::Block {
                eighths: 2,
                band: Band::Metadata
            }
        );
    }

    #[test]
    fn a_latency_too_small_for_the_scale_still_gets_the_lowest_block() {
        let tiny = column(&[segment(Band::Network, 10)]);
        assert_eq!(
            mark_for(&tiny, SCALE),
            Mark::Block {
                eighths: 1,
                band: Band::Network
            }
        );
    }

    #[test]
    fn a_second_without_a_sample_is_blank_and_an_unanswered_one_is_marked() {
        assert_eq!(mark_for(&Column::default(), SCALE), Mark::Blank);
        assert_eq!(mark_for(&unanswered(&[]), SCALE), Mark::Unanswered);
        // The handshake was answered and the deepest probe was not. The
        // second must not pass for a fast one.
        let handshake_only = unanswered(&[segment(Band::Network, 90)]);
        assert_eq!(mark_for(&handshake_only, SCALE), Mark::Unanswered);
    }

    #[test]
    fn a_logarithmic_scale_places_the_blocks_by_powers_of_ten() {
        let scale = Scale::Logarithmic {
            bottom: Duration::from_micros(100),
            top: Duration::from_millis(10),
        };
        let eighths_of = |micros: u64| match mark_for(&column(&[segment(Band::Rpc, micros)]), scale)
        {
            Mark::Block { eighths, .. } => eighths,
            other => panic!("expected a block, got {other:?}"),
        };
        // One millisecond is halfway between the two ends.
        assert_eq!(eighths_of(1_000), 4);
        assert_eq!(eighths_of(10_000), 8);
        // What is at the bottom or below it gets the lowest block.
        assert_eq!(eighths_of(100), 1);
        assert_eq!(eighths_of(20), 1);
    }

    #[test]
    fn the_row_shows_one_cell_for_each_second_oldest_first() {
        let columns = [
            column(&[segment(Band::Network, 250)]),
            Column::default(),
            column(&[segment(Band::Rpc, 1_000)]),
            unanswered(&[]),
            column(&[segment(Band::Metadata, 500)]),
        ];
        let buffer = draw(&columns, 8, ColorMode::TrueColor);
        assert_eq!(text_of(&buffer), "▂ █×▄   ");

        let theme = Theme::new(ColorMode::TrueColor);
        assert_eq!(buffer[(0, 0)].fg, theme.band_color(Band::Network));
        assert_eq!(buffer[(2, 0)].fg, theme.band_color(Band::Rpc));
        assert_eq!(Some(buffer[(3, 0)].fg), theme.lost_style().fg);
        assert_eq!(buffer[(4, 0)].fg, theme.band_color(Band::Metadata));
    }

    #[test]
    fn columns_that_do_not_fit_are_not_drawn() {
        let columns = vec![column(&[segment(Band::Network, 500)]); 5];
        assert_eq!(text_of(&draw(&columns, 3, ColorMode::TrueColor)), "▄▄▄");
    }

    #[test]
    fn without_color_the_blocks_are_the_same_and_have_no_color() {
        let columns = [
            column(&[segment(Band::Network, 250)]),
            column(&[segment(Band::Metadata, 750)]),
            unanswered(&[]),
        ];
        let buffer = draw(&columns, 3, ColorMode::Monochrome);
        assert_eq!(text_of(&buffer), "▂▆×");
        for x in 0..3 {
            assert_eq!(buffer[(x, 0)].fg, Color::Reset);
        }
    }

    #[test]
    fn an_area_outside_the_buffer_is_left_alone() {
        let columns = vec![column(&[segment(Band::Network, 500)]); 4];
        let mut buffer = Buffer::empty(Rect::new(0, 0, 2, 1));
        let theme = Theme::new(ColorMode::TrueColor);
        render(Rect::new(0, 0, 4, 1), &mut buffer, &columns, SCALE, &theme);
        render(Rect::new(0, 3, 4, 1), &mut buffer, &columns, SCALE, &theme);
        render(Rect::new(0, 0, 4, 0), &mut buffer, &columns, SCALE, &theme);
        assert_eq!(text_of(&buffer), "▄▄");
    }
}
