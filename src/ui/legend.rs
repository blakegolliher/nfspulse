//! The legend: one row that says what the marks of the graphs mean.
//!
//! ```text
//!  █ network  █ rpc  █ metadata  × no answer  █ unknown
//!  ░▒▓█ few to many GETATTR probes in a second  × no answer
//! ```
//!
//! The first row is the legend of the layer graphs and the second that of
//! the heatmap. [`screen`](crate::ui::screen) draws the one that belongs to
//! the graphs in sight, between the title row and the endpoints.
//!
//! A legend is a row of entries, each a mark and what it means. An entry is
//! shown whole or not at all, so a row that is too short gets shorter words
//! first and fewer entries after that.

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::text::{Line, Span};

use crate::history::Band;
use crate::sample::DeepestProbe;
use crate::ui::heatmap;
use crate::ui::theme::{Theme, UNANSWERED_MARK};

/// The text between two entries.
const ENTRY_SEPARATOR: &str = "  ";

/// One entry of a legend: a mark of the graphs and what it means.
struct Entry {
    mark: Span<'static>,
    meaning: &'static str,
}

/// Whether the legend of the layer graphs names the bands in full or in
/// fewer letters.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BandNames {
    Full,
    Short,
}

/// Explains the marks of the layer graphs in the row `area`.
///
/// If the row is too short for the legend, the bands get their short names.
/// If it is still too short, entries are left out from the end.
pub fn render_for_layer_graphs(
    area: Rect,
    buffer: &mut Buffer,
    deepest_probe: DeepestProbe,
    theme: &Theme,
) {
    let room = usize::from(area.width);
    let mut entries = layer_graph_entries(deepest_probe, BandNames::Full, theme);
    if row_of(&entries).width() > room {
        entries = layer_graph_entries(deepest_probe, BandNames::Short, theme);
    }
    while !entries.is_empty() && row_of(&entries).width() > room {
        entries.pop();
    }
    buffer.set_line(area.x, area.y, &row_of(&entries), area.width);
}

/// Returns the entries of the legend of the layer graphs, in the order
/// they are shown.
///
/// The bands come first, from the bottom of a column to its top. The mark
/// for a second without an answer comes before the unknown band, because it
/// is the one a reader needs more often.
fn layer_graph_entries(deepest_probe: DeepestProbe, names: BandNames, theme: &Theme) -> Vec<Entry> {
    let band_entry = |band: Band| Entry {
        mark: theme.band_mark(band),
        meaning: match names {
            BandNames::Full => band.name(),
            BandNames::Short => band.short_name(),
        },
    };

    let mut entries = vec![band_entry(Band::Network), band_entry(Band::Rpc)];
    if deepest_probe == DeepestProbe::Getattr {
        entries.push(band_entry(Band::Metadata));
    }
    entries.push(no_answer_entry(theme));
    entries.push(band_entry(Band::Unknown));
    entries
}

/// Explains the heatmap in the row `area`: what the shades mean and what
/// the row marked `×` counts. A row too short for the whole sentence about
/// the shades gets a shorter one.
pub fn render_for_heatmap(
    area: Rect,
    buffer: &mut Buffer,
    deepest_probe: DeepestProbe,
    theme: &Theme,
) {
    let meaning_of_shades = match deepest_probe {
        DeepestProbe::Null => "few to many NULL probes in a second",
        DeepestProbe::Getattr => "few to many GETATTR probes in a second",
    };
    let mut row = heatmap_row(meaning_of_shades, theme);
    if row.width() > usize::from(area.width) {
        // With this sentence the row is 37 columns wide, which is less
        // than the narrowest terminal that the display is drawn on.
        row = heatmap_row("few to many probes", theme);
    }
    buffer.set_line(area.x, area.y, &row, area.width);
}

/// Builds the legend of the heatmap with the given words about its shades.
fn heatmap_row(meaning_of_shades: &'static str, theme: &Theme) -> Line<'static> {
    let shades = Entry {
        mark: Span::raw(heatmap::SHADES.concat()),
        meaning: meaning_of_shades,
    };
    row_of(&[shades, no_answer_entry(theme)])
}

/// Returns the entry for the mark of probes that got no answer, which both
/// legends have.
fn no_answer_entry(theme: &Theme) -> Entry {
    Entry {
        mark: Span::styled(UNANSWERED_MARK, theme.lost_style()),
        meaning: "no answer",
    }
}

/// Builds the row of a legend: a space, then the entries with the
/// separator between them. An entry is its mark, a space and its meaning.
fn row_of(entries: &[Entry]) -> Line<'static> {
    let mut spans = vec![Span::raw(" ")];
    for (position, entry) in entries.iter().enumerate() {
        if position > 0 {
            spans.push(Span::raw(ENTRY_SEPARATOR));
        }
        spans.push(entry.mark.clone());
        spans.push(Span::raw(format!(" {}", entry.meaning)));
    }
    Line::from(spans)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::theme::ColorMode;

    /// Returns what a buffer of one row shows, without the empty cells at
    /// its end.
    fn text_of(buffer: &Buffer) -> String {
        let mut text = String::new();
        for cell in buffer.content() {
            text.push_str(cell.symbol());
        }
        text.trim_end().to_string()
    }

    #[test]
    fn a_legend_too_long_for_its_row_is_shortened_by_whole_entries() {
        let legend = |width: u16| {
            let area = Rect::new(0, 0, width, 1);
            let mut buffer = Buffer::empty(area);
            let theme = Theme::new(ColorMode::TrueColor);
            render_for_layer_graphs(area, &mut buffer, DeepestProbe::Getattr, &theme);
            text_of(&buffer)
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
    fn a_narrow_terminal_gets_a_shorter_legend_for_the_heatmap() {
        let legend = |width: u16| {
            let area = Rect::new(0, 0, width, 1);
            let mut buffer = Buffer::empty(area);
            let theme = Theme::new(ColorMode::TrueColor);
            render_for_heatmap(area, &mut buffer, DeepestProbe::Getattr, &theme);
            text_of(&buffer)
        };
        assert_eq!(
            legend(57),
            " ░▒▓█ few to many GETATTR probes in a second  × no answer"
        );
        assert_eq!(legend(56), " ░▒▓█ few to many probes  × no answer");
        // 40 columns are the narrowest terminal the display is drawn on.
        assert_eq!(legend(40), " ░▒▓█ few to many probes  × no answer");
    }
}
