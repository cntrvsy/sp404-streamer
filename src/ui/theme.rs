//! Roland SP-404MKII inspired TrueColor dark theme and terminal styling helpers.

use ratatui::style::{Color, Modifier, Style};
use ratatui::text::Span;
use ratatui::widgets::{Block, BorderType, Borders};

/// Core Roland SP-404MKII TrueColor design tokens.
pub struct RolandTheme;

impl RolandTheme {
    pub const BG_OBSIDIAN: Color = Color::Rgb(11, 12, 16);
    pub const PANEL_BG: Color = Color::Rgb(17, 18, 23);
    pub const WELL_BG: Color = Color::Rgb(9, 10, 13);
    pub const BORDER: Color = Color::Rgb(42, 46, 58);
    pub const BORDER_SUBTLE: Color = Color::Rgb(28, 31, 40);

    pub const ACCENT_ORANGE: Color = Color::Rgb(255, 122, 0);
    pub const ACCENT_AMBER: Color = Color::Rgb(255, 179, 0);
    pub const ACCENT_CYAN: Color = Color::Rgb(56, 189, 248);

    pub const METER_GREEN: Color = Color::Rgb(16, 185, 129);
    pub const METER_AMBER: Color = Color::Rgb(255, 179, 0);
    pub const METER_RED: Color = Color::Rgb(239, 68, 68);
    pub const METER_OFF: Color = Color::Rgb(30, 33, 42);

    pub const TEXT_PRIMARY: Color = Color::Rgb(240, 242, 245);
    pub const TEXT_SECONDARY: Color = Color::Rgb(156, 163, 175);
    pub const TEXT_MUTED: Color = Color::Rgb(107, 114, 128);
    pub const TEXT_ON_ACCENT: Color = Color::Rgb(11, 12, 16);
    pub const ROW_HIGHLIGHT_BG: Color = Color::Rgb(26, 32, 46);

    /// Renders a rounded Roland rack card frame with obsidian panel fill and active focus border.
    pub fn rack_block(title: &str, focused: bool) -> Block<'_> {
        let border_color = if focused {
            Self::ACCENT_ORANGE
        } else {
            Self::BORDER
        };
        Block::default()
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(Style::default().fg(border_color))
            .style(Style::default().bg(Self::PANEL_BG).fg(Self::TEXT_PRIMARY))
            .title(Span::styled(
                format!(" {title} "),
                Style::default()
                    .fg(Self::ACCENT_ORANGE)
                    .add_modifier(Modifier::BOLD),
            ))
    }

    /// Keybinding highlight span in bold amber (`[key]`).
    pub fn key_span(key: &str) -> Span<'_> {
        Span::styled(
            format!("[{key}]"),
            Style::default()
                .fg(Self::ACCENT_AMBER)
                .add_modifier(Modifier::BOLD),
        )
    }

    /// Muted secondary label span for keybinding hints and metadata.
    pub fn label_span(text: &str) -> Span<'_> {
        Span::styled(text, Style::default().fg(Self::TEXT_SECONDARY))
    }
}
