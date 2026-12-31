//! The colors of the display, and the characters that stand for a band or
//! for an unanswered probe wherever one of them is shown.
//!
//! A [`Theme`] gives each thing on screen its style in one of the three
//! color modes: the colors of the design, the nearest of the 16 colors
//! that every color terminal has, or no color at all.
//!
//! Color is never the only signal on screen. The numbers and the labels say
//! the same thing in text, and with `NO_COLOR` set each band of the graph is
//! drawn with a character of its own instead; see [`Theme::band_shade`].
//! The selected endpoint is told apart without color as well; see
//! [`SELECTED_FRAME_MODIFIER`] and [`SELECTED_LINE_MODIFIER`].
//!
//! The characters that only one module draws are kept in that module: the
//! blocks of the layer graph, the shades of the heatmap, and the marks in
//! the title of an endpoint.

use std::env;

use ratatui::style::{Color, Modifier, Style};
use ratatui::text::Span;

use crate::history::Band;

/// The mark of a second whose probes went unanswered, and of the row of a
/// heatmap that counts such probes.
pub const UNANSWERED_MARK: &str = "×";

/// What the frame of the selected endpoint has that the other frames do
/// not, besides its thicker lines. Neither needs color, and the color of
/// the frame stays free to say how the endpoint is.
pub const SELECTED_FRAME_MODIFIER: Modifier = Modifier::BOLD;

/// What lights up the line of the selected endpoint in a list: the two
/// colors of each cell change places. That shows on a dark terminal and on
/// a light one, and needs no color.
pub const SELECTED_LINE_MODIFIER: Modifier = Modifier::REVERSED;

/// The character that stands for a band in a legend when there is color to
/// tell the bands apart.
const BAND_BLOCK: &str = "█";

/// Color of the network band.
const NETWORK_COLOR: Color = Color::Rgb(0x2A, 0x7F, 0x9E);

/// Color of the RPC band, and of warnings.
const RPC_COLOR: Color = Color::Rgb(0xFF, 0x9A, 0x3D);

/// Color of the metadata band, and of the title.
const METADATA_COLOR: Color = Color::Rgb(0x2D, 0xD4, 0xE0);

/// Color of everything that says a probe was lost.
const LOST_COLOR: Color = Color::Rgb(0xF8, 0x51, 0x49);

/// Color of latency that cannot be given to one layer, and of the axis. It
/// is a gray, so that it does not pass for any of the three layers.
const NEUTRAL_COLOR: Color = Color::Rgb(0x6E, 0x76, 0x81);

/// How many colors the display uses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ColorMode {
    /// The exact colors of the design, for terminals with 24-bit color.
    TrueColor,
    /// The nearest of the 16 colors every color terminal has.
    Ansi16,
    /// No color at all.
    Monochrome,
}

impl ColorMode {
    /// Reads the color mode from the environment of the process.
    pub fn from_environment() -> Self {
        let no_color = env::var("NO_COLOR").ok();
        let colorterm = env::var("COLORTERM").ok();
        Self::from_variables(no_color.as_deref(), colorterm.as_deref())
    }

    /// Decides the color mode from the values of the `NO_COLOR` and
    /// `COLORTERM` environment variables, where `None` is an unset variable.
    ///
    /// `NO_COLOR` follows the convention of <https://no-color.org>: any value
    /// but the empty string turns color off. `COLORTERM` is how terminals
    /// announce 24-bit color. A terminal that does not announce it gets the
    /// 16 colors, which are safe everywhere.
    pub fn from_variables(no_color: Option<&str>, colorterm: Option<&str>) -> Self {
        if no_color.is_some_and(|value| !value.is_empty()) {
            return ColorMode::Monochrome;
        }
        match colorterm {
            Some("truecolor" | "24bit") => ColorMode::TrueColor,
            _ => ColorMode::Ansi16,
        }
    }
}

/// The look of the display in one color mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Theme {
    mode: ColorMode,
}

impl Theme {
    /// Creates the theme for a color mode.
    pub fn new(mode: ColorMode) -> Self {
        Self { mode }
    }

    /// Returns true if the display must do without color.
    pub fn is_monochrome(&self) -> bool {
        self.mode == ColorMode::Monochrome
    }

    /// Returns the color of a band of the graph. Without color every band
    /// has the terminal's own text color, and
    /// [`Theme::band_shade`] tells them apart.
    pub fn band_color(&self, band: Band) -> Color {
        match (self.mode, band) {
            (ColorMode::Monochrome, _) => Color::Reset,
            (ColorMode::TrueColor, Band::Network) => NETWORK_COLOR,
            (ColorMode::TrueColor, Band::Rpc) => RPC_COLOR,
            (ColorMode::TrueColor, Band::Metadata) => METADATA_COLOR,
            (ColorMode::TrueColor, Band::Unknown) => NEUTRAL_COLOR,
            (ColorMode::Ansi16, Band::Network) => Color::Blue,
            (ColorMode::Ansi16, Band::Rpc) => Color::Yellow,
            (ColorMode::Ansi16, Band::Metadata) => Color::Cyan,
            (ColorMode::Ansi16, Band::Unknown) => Color::DarkGray,
        }
    }

    /// Returns the character that fills a cell of a band when there is no
    /// color to tell the bands apart. The three layers get denser from the
    /// bottom of the stack to the top.
    ///
    /// The character is the same in every color mode, so this is not a
    /// method of a theme. A caller draws it only if
    /// [`Theme::is_monochrome`] says so.
    pub fn band_shade(band: Band) -> &'static str {
        match band {
            Band::Network => "░",
            Band::Rpc => "▒",
            Band::Metadata => "▓",
            Band::Unknown => "?",
        }
    }

    /// Returns the mark that stands for a band in a legend: a block in the
    /// band's color, or without color the character the band is drawn with.
    pub fn band_mark(&self, band: Band) -> Span<'static> {
        let mark = if self.is_monochrome() {
            Theme::band_shade(band)
        } else {
            BAND_BLOCK
        };
        Span::styled(mark, self.band_style(band))
    }

    /// Returns the style of text in a band's color, as in the legend.
    /// Without color it sets none, so the text keeps the terminal's own.
    pub fn band_style(&self, band: Band) -> Style {
        if self.is_monochrome() {
            Style::new()
        } else {
            Style::new().fg(self.band_color(band))
        }
    }

    /// Returns the style of the title line. The design gives it the color
    /// of the metadata band.
    pub fn title_style(&self) -> Style {
        self.band_style(Band::Metadata)
    }

    /// Returns the style of warnings. The design gives them the color of
    /// the RPC band.
    pub fn warning_style(&self) -> Style {
        self.band_style(Band::Rpc)
    }

    /// Returns the style of the parts that should stay in the background:
    /// the axis and the frames. They have the gray of latency that belongs
    /// to no layer.
    pub fn muted_style(&self) -> Style {
        self.band_style(Band::Unknown)
    }

    /// Returns the style of everything that says a probe was lost or an
    /// endpoint is down.
    pub fn lost_style(&self) -> Style {
        match self.mode {
            ColorMode::TrueColor => Style::new().fg(LOST_COLOR),
            ColorMode::Ansi16 => Style::new().fg(Color::Red),
            ColorMode::Monochrome => Style::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_color_wins_over_everything_else() {
        assert_eq!(
            ColorMode::from_variables(Some("1"), Some("truecolor")),
            ColorMode::Monochrome
        );
        // Any value counts, as the convention says.
        assert_eq!(
            ColorMode::from_variables(Some("false"), None),
            ColorMode::Monochrome
        );
    }

    #[test]
    fn an_empty_no_color_is_ignored() {
        assert_eq!(
            ColorMode::from_variables(Some(""), Some("truecolor")),
            ColorMode::TrueColor
        );
    }

    #[test]
    fn full_color_needs_the_terminal_to_announce_it() {
        assert_eq!(
            ColorMode::from_variables(None, Some("truecolor")),
            ColorMode::TrueColor
        );
        assert_eq!(
            ColorMode::from_variables(None, Some("24bit")),
            ColorMode::TrueColor
        );
        assert_eq!(ColorMode::from_variables(None, None), ColorMode::Ansi16);
        assert_eq!(
            ColorMode::from_variables(None, Some("yes")),
            ColorMode::Ansi16
        );
    }

    #[test]
    fn the_design_colors_are_used_with_full_color() {
        let theme = Theme::new(ColorMode::TrueColor);
        assert_eq!(
            theme.band_color(Band::Network),
            Color::Rgb(0x2A, 0x7F, 0x9E)
        );
        assert_eq!(theme.band_color(Band::Rpc), Color::Rgb(0xFF, 0x9A, 0x3D));
        assert_eq!(
            theme.band_color(Band::Metadata),
            Color::Rgb(0x2D, 0xD4, 0xE0)
        );
        assert_eq!(
            theme.lost_style(),
            Style::new().fg(Color::Rgb(0xF8, 0x51, 0x49))
        );
        // The title shares the metadata color, and warnings the RPC color.
        assert_eq!(
            theme.title_style(),
            Style::new().fg(Color::Rgb(0x2D, 0xD4, 0xE0))
        );
        assert_eq!(
            theme.warning_style(),
            Style::new().fg(Color::Rgb(0xFF, 0x9A, 0x3D))
        );
        assert_eq!(
            theme.muted_style(),
            Style::new().fg(Color::Rgb(0x6E, 0x76, 0x81))
        );
    }

    #[test]
    fn the_sixteen_colors_stand_in_for_the_design_colors() {
        let theme = Theme::new(ColorMode::Ansi16);
        assert_eq!(theme.title_style(), Style::new().fg(Color::Cyan));
        assert_eq!(theme.warning_style(), Style::new().fg(Color::Yellow));
        assert_eq!(theme.muted_style(), Style::new().fg(Color::DarkGray));
        assert_eq!(theme.lost_style(), Style::new().fg(Color::Red));
    }

    #[test]
    fn the_sixteen_color_bands_are_all_different() {
        let theme = Theme::new(ColorMode::Ansi16);
        let bands = [Band::Network, Band::Rpc, Band::Metadata, Band::Unknown];
        for (index, first) in bands.iter().enumerate() {
            for second in &bands[index + 1..] {
                assert_ne!(theme.band_color(*first), theme.band_color(*second));
            }
        }
    }

    #[test]
    fn without_color_no_style_sets_one_and_every_band_has_its_own_character() {
        let theme = Theme::new(ColorMode::Monochrome);
        assert!(theme.is_monochrome());
        assert_eq!(theme.band_style(Band::Rpc), Style::new());
        assert_eq!(theme.lost_style(), Style::new());
        assert_eq!(theme.title_style(), Style::new());
        assert_eq!(theme.warning_style(), Style::new());
        assert_eq!(theme.muted_style(), Style::new());

        let bands = [Band::Network, Band::Rpc, Band::Metadata, Band::Unknown];
        for (index, first) in bands.iter().enumerate() {
            for second in &bands[index + 1..] {
                assert_ne!(Theme::band_shade(*first), Theme::band_shade(*second));
            }
        }
    }
}
