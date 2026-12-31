//! The help screen: the keys, and how to read the display.
//!
//! The text says in particular that the layers are estimates. The display
//! draws them as if they were measured, and a reader should know that they
//! are differences between the medians of three probes.

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::text::{Line, Span};

use crate::history::Band;
use crate::slowness::{MIN_ENDPOINTS, SLOW_FACTOR, SLOW_MARGIN, SLOW_SECONDS};
use crate::ui::heatmap;
use crate::ui::theme::{ColorMode, Theme, UNANSWERED_MARK};

/// Returns the lines of the help text.
pub fn lines(theme: &Theme) -> Vec<Line<'static>> {
    let heading = |text: &'static str| Line::styled(text, theme.title_style());
    let plain = |text: &'static str| Line::raw(text);
    let band = |band: Band, text: &'static str| {
        Line::from(vec![
            Span::raw("   "),
            theme.band_mark(band),
            Span::raw(text),
        ])
    };
    let slow_margin_ms = SLOW_MARGIN.as_secs_f64() * 1000.0;

    vec![
        heading(" Keys"),
        plain("   ↑ ↓  or  k j   select the endpoint above or below"),
        plain("   page up/down   select the endpoint a page further up or down"),
        plain("   home  end      select the first or the last endpoint"),
        plain("   enter          show the selected endpoint alone, and all again"),
        plain("   s              sort: worst first, or as given on the command line"),
        plain("   h              heatmap of the selected endpoint, and back"),
        plain("   l              linear or logarithmic scale"),
        plain("   esc            back: to all endpoints, out of the heatmap or this help"),
        plain("   ?              this help, and back"),
        plain("   q  or  Ctrl-C  quit and print the summary of the run"),
        plain("   In this help, the keys that select an endpoint scroll the text."),
        plain(""),
        heading(" The graph"),
        plain("   One column is one second, the newest at the right. It is as high as"),
        plain("   the median GETATTR latency of that second, or NULL without --export."),
        band(Band::Network, " network    the median TCP handshake"),
        band(Band::Rpc, " rpc        what the median NULL adds to it"),
        band(
            Band::Metadata,
            " metadata   what the median GETATTR adds to that",
        ),
        band(
            Band::Unknown,
            " unknown    latency that no layer can be given, because a",
        ),
        plain("                probe below it was not answered in that second"),
        Line::from(vec![
            Span::raw("   "),
            Span::styled(UNANSWERED_MARK, theme.lost_style()),
            Span::raw(" no answer  a second in which the deepest probe got no answer"),
        ]),
        plain("   The layers are differences between medians. They are estimates and"),
        plain("   not measurements. p50 and p99 are exact, from the samples on screen."),
        plain("   On a logarithmic scale the thickness of a band says nothing. Read"),
        plain("   where its edges are, and the figures at the bottom of the panel."),
        plain(""),
        heading(" The list"),
        plain("   Without room for a panel each, every endpoint is one line, and the"),
        plain("   selected one has its panel below. The graph of a line has one cell"),
        plain("   for each of the last seconds. A block is as high as the column of"),
        plain("   its second, on one scale for the lines in sight, and has the color"),
        plain("   of the layer that is most of the latency."),
        plain(""),
        heading(" The heatmap"),
        plain("   Every GETATTR probe of the selected endpoint, or NULL without"),
        plain("   --export, and not one median for each second. One column is one"),
        plain("   second. A row is a range of latency on a logarithmic scale. A"),
        plain("   cell is the denser, the more probes of its second fell into its"),
        Line::raw(format!(
            "   range: {}. One slow probe among many fast ones shows here.",
            heatmap::SHADES.join(" ")
        )),
        Line::from(vec![
            Span::raw("   "),
            Span::styled(UNANSWERED_MARK, theme.lost_style()),
            Span::raw(" row        probes that got no answer, counted the same way"),
        ]),
        plain(""),
        heading(" The marks"),
        plain("   ▶            the selected endpoint, which enter and h act on; its"),
        plain("                frame is thick and bright, or its line is lit up"),
        plain("   ▼ down       the connection failed; the bottom of the panel says why"),
        Line::raw(format!(
            "   ▲ rpc slow   the layer is more than {SLOW_FACTOR} times the median of the other"
        )),
        Line::raw(format!(
            "                endpoints and at least {slow_margin_ms} ms above it, for {SLOW_SECONDS} seconds"
        )),
        Line::raw(format!(
            "                in a row; this needs {MIN_ENDPOINTS} endpoints or more"
        )),
        plain("   worst first  most probes lost, then the highest median"),
    ]
}

/// Returns the number of lines the help text has.
pub fn line_count() -> usize {
    // The text has the same lines in every color mode, so any theme will
    // do to count them.
    lines(&Theme::new(ColorMode::Monochrome)).len()
}

/// Returns the first line to show, so that a text of `line_count` lines is
/// never scrolled past its end in an area `height` rows high.
pub fn clamp_first_line(first_line: usize, line_count: usize, height: u16) -> usize {
    first_line.min(line_count.saturating_sub(usize::from(height)))
}

/// Draws the help text into `area`, starting with line `first_line`.
pub fn render(area: Rect, buffer: &mut Buffer, first_line: usize, theme: &Theme) {
    let lines = lines(theme);
    // `App` keeps the first line within the text after every key and at
    // every tick. It is limited once more here for a caller that has not
    // done so, because taking the lines from a first line past the end of
    // the text would panic.
    let first_line = clamp_first_line(first_line, lines.len(), area.height);
    for (y, line) in (area.y..area.bottom()).zip(&lines[first_line..]) {
        buffer.set_line(area.x, y, line, area.width);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Returns the lines of the help as plain text.
    fn help_text(mode: ColorMode) -> Vec<String> {
        let mut text = Vec::new();
        for line in lines(&Theme::new(mode)) {
            text.push(line.to_string());
        }
        text
    }

    #[test]
    fn the_help_says_that_the_layers_are_estimates() {
        let text = help_text(ColorMode::TrueColor).join("\n");
        assert!(text.contains("They are estimates"), "{text}");
        assert!(text.contains("differences between medians"), "{text}");
    }

    #[test]
    fn the_help_names_every_key() {
        let text = help_text(ColorMode::TrueColor).join("\n");
        let keys = [
            "↑ ↓",
            "k j",
            "enter",
            " s ",
            " h ",
            " l ",
            " esc ",
            " ? ",
            "page up/down",
            " q ",
            "Ctrl-C",
        ];
        for key in keys {
            assert!(text.contains(key), "the help does not mention {key}");
        }
    }

    #[test]
    fn the_help_states_the_limits_of_the_slow_rule_as_the_code_has_them() {
        let text = help_text(ColorMode::TrueColor).join("\n");
        assert!(text.contains("more than 3 times the median"), "{text}");
        assert!(text.contains("at least 0.1 ms above it"), "{text}");
        assert!(text.contains("for 5 seconds"), "{text}");
        assert!(text.contains("needs 3 endpoints"), "{text}");
    }

    /// The widest a line of the help may be. On a terminal of 80 columns
    /// this leaves two columns free at the right, so that the text does not
    /// run up to the edge.
    const WIDEST_LINE: usize = 78;

    #[test]
    fn every_line_fits_a_terminal_of_80_columns() {
        for line in lines(&Theme::new(ColorMode::TrueColor)) {
            assert!(line.width() <= WIDEST_LINE, "{line}");
        }
    }

    #[test]
    fn without_color_the_bands_are_shown_by_their_characters() {
        let text = help_text(ColorMode::Monochrome).join("\n");
        assert!(text.contains("░ network"), "{text}");
        assert!(text.contains("▒ rpc"), "{text}");
        assert!(text.contains("▓ metadata"), "{text}");
        assert!(text.contains("? unknown"), "{text}");
        // With color, every band has the same character and its own color.
        let colored = help_text(ColorMode::TrueColor).join("\n");
        for name in ["network", "rpc", "metadata", "unknown"] {
            assert!(colored.contains(&format!("█ {name}")), "{colored}");
            assert!(!text.contains(&format!("█ {name}")), "{text}");
        }
    }

    #[test]
    fn a_short_area_shows_the_lines_from_the_one_asked_for() {
        let theme = Theme::new(ColorMode::TrueColor);
        let area = Rect::new(0, 0, 30, 2);
        let mut buffer = Buffer::empty(area);
        render(area, &mut buffer, 1, &theme);
        let mut first_row = String::new();
        for x in 0..30 {
            first_row.push_str(buffer[(x, 0)].symbol());
        }
        assert_eq!(first_row, "   ↑ ↓  or  k j   select the e");
    }

    #[test]
    fn the_text_cannot_be_scrolled_past_its_end() {
        assert_eq!(clamp_first_line(0, 28, 10), 0);
        assert_eq!(clamp_first_line(5, 28, 10), 5);
        assert_eq!(clamp_first_line(99, 28, 10), 18);
        // Everything fits, so there is nothing to scroll.
        assert_eq!(clamp_first_line(3, 28, 40), 0);
    }
}
