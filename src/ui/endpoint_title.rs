//! The name of an endpoint together with its state, as both the title of
//! its panel and its line in the compact list show it:
//!
//! ```text
//! ▶ 10.0.0.3 ▲ rpc slow
//! ```
//!
//! An endpoint that needs attention says so in words here. Color repeats
//! the message and is never the only carrier of it.
//!
//! The selected endpoint has the mark in front of its name. So that it is
//! found at a glance, the frame of its panel is lit up as well, see
//! [`EndpointTitle::frame_style`], and so is its line in the compact list.

use ratatui::style::Style;
use ratatui::text::{Line, Span};

use crate::event::LinkState;
use crate::history::Band;
use crate::ui::theme::{SELECTED_FRAME_MODIFIER, Theme};

/// The mark in front of the endpoint that the keys act on.
const SELECTED_MARK: &str = "▶";

/// Width in cells of the mark of the selected endpoint together with the
/// space that follows it. A list indents its other lines by as much, so
/// that every name starts in the same column.
pub const SELECTED_MARK_WIDTH: u16 = 2;

/// The mark of an endpoint that is down.
const DOWN_MARK: &str = "▼";

/// The mark of an endpoint with a slow layer.
const SLOW_MARK: &str = "▲";

/// Whether an endpoint is the one that the keys act on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Selection {
    /// The endpoint carries the mark of the selected endpoint.
    Selected,
    /// The endpoint carries no mark: another one is selected, or there is
    /// nothing to choose between.
    NotSelected,
}

/// How much a title says about the state of its endpoint.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StateWording {
    /// The mark and what it means, as in `▲ rpc slow`.
    InWords,
    /// The mark alone.
    MarkOnly,
}

/// What a title is made from.
#[derive(Debug, Clone, Copy)]
pub struct EndpointTitle<'run> {
    /// The endpoint's full label: its name with its address.
    pub label: &'run str,
    /// The endpoint's address alone, for when the label is too long.
    pub address: &'run str,
    /// State of the endpoint's RPC connection, or `None` if its prober has
    /// not reported yet.
    pub link: Option<LinkState>,
    /// The layers that stand out from those of the other endpoints; see
    /// [`slowness`](crate::slowness).
    pub slow_layers: &'run [Band],
    /// Whether this is the selected endpoint.
    pub selection: Selection,
}

impl<'run> EndpointTitle<'run> {
    /// Builds the title for a place `room` cells wide.
    ///
    /// If the full label does not fit, the address alone is shown. Several
    /// endpoints often share one name, and the address is what tells them
    /// apart. If that is still too long, the state shrinks to its mark.
    /// Whatever does not fit then is for the caller to cut off.
    pub fn line(&self, room: u16, theme: &Theme) -> Line<'run> {
        let room = usize::from(room);

        let full = self.line_with(self.label, StateWording::InWords, theme);
        if full.width() <= room {
            return full;
        }
        let with_address = self.line_with(self.address, StateWording::InWords, theme);
        if with_address.width() <= room {
            return with_address;
        }
        self.line_with(self.address, StateWording::MarkOnly, theme)
    }

    /// Builds the title with the given name for the endpoint, and with its
    /// state said in the given way.
    fn line_with(&self, label: &'run str, wording: StateWording, theme: &Theme) -> Line<'run> {
        let mut spans = Vec::new();
        if self.is_selected() {
            spans.push(Span::raw(SELECTED_MARK));
            spans.push(Span::raw(" "));
        }
        spans.push(Span::raw(label));

        if self.is_down() {
            let text = match wording {
                StateWording::InWords => format!(" {DOWN_MARK} down"),
                StateWording::MarkOnly => format!(" {DOWN_MARK}"),
            };
            spans.push(Span::styled(text, theme.lost_style()));
        }
        if !self.slow_layers.is_empty() {
            let text = match wording {
                StateWording::InWords => format!(" {}", slow_label(self.slow_layers)),
                StateWording::MarkOnly => format!(" {SLOW_MARK}"),
            };
            spans.push(Span::styled(text, theme.warning_style()));
        }
        Line::from(spans)
    }

    /// Returns true if the endpoint's connection is down.
    pub fn is_down(&self) -> bool {
        self.link == Some(LinkState::Down)
    }

    /// Returns true if this is the endpoint that the keys act on.
    pub fn is_selected(&self) -> bool {
        self.selection == Selection::Selected
    }

    /// Returns the style for the frame around the endpoint.
    ///
    /// Its color says how the endpoint is: that of a lost probe if the
    /// endpoint is down, and that of a warning if one of its layers is
    /// slow. A frame with nothing to say stays in the background.
    ///
    /// The frame of the selected endpoint is lit up. It is bold in any
    /// color, and where the others stay in the background it has the
    /// terminal's own text color.
    pub fn frame_style(&self, theme: &Theme) -> Style {
        let style = if self.is_down() {
            theme.lost_style()
        } else if !self.slow_layers.is_empty() {
            theme.warning_style()
        } else if self.is_selected() {
            Style::new()
        } else {
            theme.muted_style()
        };
        if self.is_selected() {
            style.add_modifier(SELECTED_FRAME_MODIFIER)
        } else {
            style
        }
    }
}

/// Returns the words that name the slow layers, such as `▲ rpc slow` or
/// `▲ net, rpc slow`. The names are those the foot of a panel uses.
pub fn slow_label(slow_layers: &[Band]) -> String {
    let mut names = Vec::with_capacity(slow_layers.len());
    for layer in slow_layers {
        names.push(layer.short_name());
    }
    format!("{SLOW_MARK} {} slow", names.join(", "))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::theme::ColorMode;

    fn title<'run>() -> EndpointTitle<'run> {
        EndpointTitle {
            label: "vip (10.0.0.3)",
            address: "10.0.0.3",
            link: Some(LinkState::Up),
            slow_layers: &[],
            selection: Selection::NotSelected,
        }
    }

    fn text(title: &EndpointTitle<'_>, room: u16) -> String {
        title
            .line(room, &Theme::new(ColorMode::TrueColor))
            .to_string()
    }

    #[test]
    fn a_healthy_endpoint_is_just_its_label() {
        assert_eq!(text(&title(), 40), "vip (10.0.0.3)");
    }

    #[test]
    fn the_selected_endpoint_has_a_mark_in_front() {
        let mut title = title();
        title.selection = Selection::Selected;
        assert_eq!(text(&title, 40), "▶ vip (10.0.0.3)");
    }

    #[test]
    fn the_mark_of_the_selection_is_as_wide_as_its_constant_says() {
        let mut title = title();
        let width_without_mark = text(&title, 40).chars().count();
        title.selection = Selection::Selected;
        let width_with_mark = text(&title, 40).chars().count();
        assert_eq!(
            width_with_mark - width_without_mark,
            usize::from(SELECTED_MARK_WIDTH)
        );
    }

    #[test]
    fn a_slow_layer_is_named_in_words() {
        let mut title = title();
        title.slow_layers = &[Band::Rpc];
        assert_eq!(text(&title, 40), "vip (10.0.0.3) ▲ rpc slow");
        title.slow_layers = &[Band::Network, Band::Rpc, Band::Metadata];
        assert_eq!(text(&title, 40), "vip (10.0.0.3) ▲ net, rpc, meta slow");
    }

    #[test]
    fn an_endpoint_that_is_down_says_so() {
        let mut title = title();
        title.link = Some(LinkState::Down);
        assert_eq!(text(&title, 40), "vip (10.0.0.3) ▼ down");
    }

    #[test]
    fn an_endpoint_that_has_not_reported_yet_is_not_called_down() {
        let mut title = title();
        title.link = None;
        assert_eq!(text(&title, 40), "vip (10.0.0.3)");
    }

    #[test]
    fn a_title_gives_up_the_name_before_the_state() {
        let mut title = title();
        title.slow_layers = &[Band::Rpc];
        title.selection = Selection::Selected;
        // The whole title is 27 cells wide.
        assert_eq!(text(&title, 27), "▶ vip (10.0.0.3) ▲ rpc slow");
        // One cell less, and the address stands alone.
        assert_eq!(text(&title, 26), "▶ 10.0.0.3 ▲ rpc slow");
        assert_eq!(text(&title, 21), "▶ 10.0.0.3 ▲ rpc slow");
        // Less than that, and the state is its mark.
        assert_eq!(text(&title, 20), "▶ 10.0.0.3 ▲");
        // Nothing shorter exists, so this is returned for any room.
        assert_eq!(text(&title, 3), "▶ 10.0.0.3 ▲");
    }

    #[test]
    fn the_state_has_the_color_of_its_kind() {
        let theme = Theme::new(ColorMode::TrueColor);
        let mut title = title();
        assert_eq!(title.frame_style(&theme), theme.muted_style());

        title.slow_layers = &[Band::Rpc];
        assert_eq!(title.frame_style(&theme), theme.warning_style());
        let line = title.line(40, &theme);
        assert_eq!(line.spans[1].content, " ▲ rpc slow");
        assert_eq!(line.spans[1].style, theme.warning_style());

        // Being down matters more than being slow.
        title.link = Some(LinkState::Down);
        assert_eq!(title.frame_style(&theme), theme.lost_style());
        let line = title.line(40, &theme);
        assert_eq!(line.spans[1].content, " ▼ down");
        assert_eq!(line.spans[1].style, theme.lost_style());
    }

    #[test]
    fn the_frame_of_the_selected_endpoint_is_bold_in_the_color_of_its_state() {
        let theme = Theme::new(ColorMode::TrueColor);
        let bold = |style: Style| style.add_modifier(SELECTED_FRAME_MODIFIER);
        let mut title = title();
        title.selection = Selection::Selected;
        // With nothing to say it has the terminal's own color, and does
        // not stay in the background like the other frames.
        assert_eq!(title.frame_style(&theme), bold(Style::new()));

        title.slow_layers = &[Band::Rpc];
        assert_eq!(title.frame_style(&theme), bold(theme.warning_style()));
        title.link = Some(LinkState::Down);
        assert_eq!(title.frame_style(&theme), bold(theme.lost_style()));
    }
}
