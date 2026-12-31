//! The key hints: one row at the bottom of the display that names the keys
//! which do something at the moment.
//!
//! ```text
//!  ↑↓ select   enter zoom   s sort   h heatmap   l log   ? help   q quit
//! ```
//!
//! [`screen`](crate::ui::screen) says which hints apply to what it shows.
//! This module holds their texts, draws the row, and decides which hints
//! are left out of a row that is too short for all of them.

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;

use crate::ui::theme::Theme;

/// The text between two hints.
const SEPARATOR: &str = "   ";

/// A key and what it does at the moment.
///
/// The variants are in the order in which hints are left out of a row that
/// is too short for all of them, the first variant first. The first to go
/// are the keys that only do faster what the arrows do, then the keys that
/// change how the endpoints are shown, then the keys that change which
/// endpoints are shown. The way to the help, which explains every key, and
/// the way out stay longest.
///
/// A key that does one of two things has a variant for each. Only one of
/// the two is in a row.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Hint {
    /// The page keys move the selection by a page of the list.
    Page,
    /// `s` changes the order of the endpoints.
    Sort,
    /// `l` changes the scale of the layer graphs.
    Scale,
    /// `h` shows the heatmap of the selected endpoint.
    Heatmap,
    /// `h` leads back from the heatmap.
    HeatmapBack,
    /// Enter shows the selected endpoint alone.
    Zoom,
    /// Enter shows all endpoints again.
    ZoomBack,
    /// The arrows move the selection.
    Select,
    /// The arrows scroll the help text.
    Scroll,
    /// `?` opens the help.
    Help,
    /// `?` closes the help.
    HelpBack,
    /// `q` ends the display.
    Quit,
}

impl Hint {
    /// Returns the key and, in one word, what it does.
    fn text(self) -> &'static str {
        match self {
            Hint::Page => "pgup/pgdn page",
            Hint::Sort => "s sort",
            Hint::Scale => "l log",
            Hint::Heatmap => "h heatmap",
            Hint::HeatmapBack => "h back",
            Hint::Zoom => "enter zoom",
            Hint::ZoomBack => "enter back",
            Hint::Select => "↑↓ select",
            Hint::Scroll => "↑↓ scroll",
            Hint::Help => "? help",
            Hint::HelpBack => "? back",
            Hint::Quit => "q quit",
        }
    }
}

/// Draws the hints into the row `area`, in the order given. If they do not
/// all fit, the ones that matter least are left out, whole.
pub fn render(area: Rect, buffer: &mut Buffer, hints: &[Hint], theme: &Theme) {
    if area.is_empty() {
        return;
    }
    let room = usize::from(area.width);
    let mut hints = hints.to_vec();
    while hints.len() > 1 && row_of(&hints).chars().count() > room {
        let mut first_to_go = 0;
        for (position, hint) in hints.iter().enumerate() {
            if *hint < hints[first_to_go] {
                first_to_go = position;
            }
        }
        hints.remove(first_to_go);
    }
    buffer.set_stringn(area.x, area.y, row_of(&hints), room, theme.muted_style());
}

/// Builds the row: a space, then the hints with the separator between
/// them.
fn row_of(hints: &[Hint]) -> String {
    let mut texts = Vec::with_capacity(hints.len());
    for hint in hints {
        texts.push(hint.text());
    }
    format!(" {}", texts.join(SEPARATOR))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::theme::ColorMode;

    /// Draws the hints into a row of `width` cells and returns its text.
    fn row_for(hints: &[Hint], width: u16) -> String {
        let area = Rect::new(0, 0, width, 1);
        let mut buffer = Buffer::empty(area);
        render(area, &mut buffer, hints, &Theme::new(ColorMode::TrueColor));
        let mut row = String::new();
        for cell in buffer.content() {
            row.push_str(cell.symbol());
        }
        row.trim_end().to_string()
    }

    #[test]
    fn hints_that_do_not_fit_are_left_out_whole() {
        let all = [
            Hint::Select,
            Hint::Zoom,
            Hint::Sort,
            Hint::Heatmap,
            Hint::Scale,
            Hint::Help,
            Hint::Quit,
        ];
        let hints = |width: u16| row_for(&all, width);
        // All seven hints are 70 cells wide.
        assert_eq!(
            hints(70),
            " ↑↓ select   enter zoom   s sort   h heatmap   l log   ? help   q quit"
        );
        // The first to go are the keys that change how the endpoints are
        // shown, then the ones that change which are shown. The way to the
        // help, which explains them all, and the way out stay.
        assert_eq!(
            hints(69),
            " ↑↓ select   enter zoom   h heatmap   l log   ? help   q quit"
        );
        assert_eq!(
            hints(60),
            " ↑↓ select   enter zoom   h heatmap   ? help   q quit"
        );
        assert_eq!(hints(52), " ↑↓ select   enter zoom   ? help   q quit");
        assert_eq!(hints(40), " ↑↓ select   ? help   q quit");
    }

    #[test]
    fn the_hint_for_the_page_keys_goes_before_any_other() {
        let of_a_list = [
            Hint::Select,
            Hint::Page,
            Hint::Zoom,
            Hint::Sort,
            Hint::Heatmap,
            Hint::Scale,
            Hint::Help,
            Hint::Quit,
        ];
        // The eight hints are 87 cells wide.
        assert_eq!(
            row_for(&of_a_list, 87),
            " ↑↓ select   pgup/pgdn page   enter zoom   s sort   h heatmap   l log   ? help   q quit"
        );
        // The arrows lead everywhere the page keys do.
        assert_eq!(
            row_for(&of_a_list, 86),
            " ↑↓ select   enter zoom   s sort   h heatmap   l log   ? help   q quit"
        );
    }
}
