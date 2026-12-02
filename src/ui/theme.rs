//! Capability-aware semantic TUI theme with transparent native backgrounds and text sanitization.

use ratatui::style::{Color, Modifier, Style};
use ratatui::text::Span;
use ratatui::widgets::{Block, BorderType, Borders};

/// Active terminal color capability tier.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ColorMode {
    TrueColor,
    Ansi256,
    Monochrome,
}

/// Explicit CLI override for color capability detection.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ColorOverride {
    #[default]
    Auto,
    ForceColor,
    ForceNoColor,
}

/// Semantic TrueColor / Ansi256 / Monochrome theme tokens.
///
/// `TrueColor` and `Ansi256` intentionally use `Color::Reset` for container backgrounds
/// and default foregrounds so the TUI inherits the user's native terminal theme & transparency.
#[derive(Debug, Clone, Copy)]
pub struct Theme {
    pub mode: ColorMode,
    pub bg: Color,
    pub surface: Color,
    pub border: Color,
    pub border_focus: Color,
    pub accent: Color,
    pub accent_alt: Color,
    pub info: Color,
    pub ok: Color,
    pub warn: Color,
    pub err: Color,
    pub meter_off: Color,
    pub fg: Color,
    pub fg_secondary: Color,
    pub fg_muted: Color,
    pub fg_on_accent: Color,
    pub row_highlight: Color,
}

impl Default for Theme {
    fn default() -> Self {
        Self::roland_truecolor()
    }
}

impl Theme {
    /// Resolves the terminal theme, honoring `ForceNoColor` / `ForceColor` and `NO_COLOR` first.
    pub fn resolve(override_mode: ColorOverride) -> Self {
        match override_mode {
            ColorOverride::ForceNoColor => Self::monochrome(),
            ColorOverride::ForceColor => Self::roland_truecolor(),
            ColorOverride::Auto => {
                if std::env::var_os("NO_COLOR").is_some_and(|v| !v.is_empty()) {
                    return Self::monochrome();
                }
                let colorterm = std::env::var("COLORTERM")
                    .unwrap_or_default()
                    .to_lowercase();
                if colorterm.contains("truecolor") || colorterm.contains("24bit") {
                    return Self::roland_truecolor();
                }
                let term = std::env::var("TERM").unwrap_or_default().to_lowercase();
                if term.contains("256color") {
                    return Self::ansi256();
                }
                Self::roland_truecolor()
            }
        }
    }

    pub const fn roland_truecolor() -> Self {
        Self {
            mode: ColorMode::TrueColor,
            bg: Color::Reset,
            surface: Color::Reset,
            border: Color::Rgb(58, 63, 78),
            border_focus: Color::Rgb(255, 122, 0),
            accent: Color::Rgb(255, 122, 0),
            accent_alt: Color::Rgb(255, 179, 0),
            info: Color::Rgb(56, 189, 248),
            ok: Color::Rgb(16, 185, 129),
            warn: Color::Rgb(255, 179, 0),
            err: Color::Rgb(239, 68, 68),
            meter_off: Color::Rgb(55, 60, 74),
            fg: Color::Reset,
            fg_secondary: Color::Rgb(168, 175, 188),
            fg_muted: Color::Rgb(118, 125, 140),
            fg_on_accent: Color::Rgb(11, 12, 16),
            row_highlight: Color::Rgb(34, 39, 52),
        }
    }

    pub const fn ansi256() -> Self {
        Self {
            mode: ColorMode::Ansi256,
            bg: Color::Reset,
            surface: Color::Reset,
            border: Color::Indexed(240),
            border_focus: Color::Indexed(208),
            accent: Color::Indexed(208),
            accent_alt: Color::Indexed(214),
            info: Color::Indexed(39),
            ok: Color::Indexed(42),
            warn: Color::Indexed(214),
            err: Color::Indexed(196),
            meter_off: Color::Indexed(239),
            fg: Color::Reset,
            fg_secondary: Color::Indexed(248),
            fg_muted: Color::Indexed(244),
            fg_on_accent: Color::Indexed(16),
            row_highlight: Color::Indexed(237),
        }
    }

    pub const fn monochrome() -> Self {
        Self {
            mode: ColorMode::Monochrome,
            bg: Color::Reset,
            surface: Color::Reset,
            border: Color::Reset,
            border_focus: Color::Reset,
            accent: Color::Reset,
            accent_alt: Color::Reset,
            info: Color::Reset,
            ok: Color::Reset,
            warn: Color::Reset,
            err: Color::Reset,
            meter_off: Color::Reset,
            fg: Color::Reset,
            fg_secondary: Color::Reset,
            fg_muted: Color::Reset,
            fg_on_accent: Color::Reset,
            row_highlight: Color::Reset,
        }
    }

    /// Renders a native pane frame using Heavy (`┏━┓`) border + `▸ ` prefix when focused
    /// and Rounded (`╭─╮`) border when inactive, inheriting terminal transparency.
    pub fn pane_block<'a>(&self, title: &str, focused: bool) -> Block<'a> {
        let (border_type, border_color, formatted_title, title_style) = if focused {
            (
                BorderType::Thick,
                self.border_focus,
                format!(" ▸ {title} "),
                Style::default()
                    .fg(self.accent)
                    .add_modifier(Modifier::BOLD),
            )
        } else {
            (
                BorderType::Rounded,
                self.border,
                format!(" {title} "),
                Style::default().fg(self.fg_secondary),
            )
        };

        Block::default()
            .borders(Borders::ALL)
            .border_type(border_type)
            .border_style(Style::default().fg(border_color))
            .style(Style::default().bg(self.surface).fg(self.fg))
            .title(Span::styled(formatted_title, title_style))
    }

    /// Modal dialog frame with solid surface background in color modes or plain reset in mono.
    pub fn modal_block<'a>(&self, title: &str) -> Block<'a> {
        let modal_bg = match self.mode {
            ColorMode::Monochrome => Color::Reset,
            ColorMode::Ansi256 => Color::Indexed(235),
            ColorMode::TrueColor => Color::Rgb(17, 19, 25),
        };
        Block::default()
            .borders(Borders::ALL)
            .border_type(BorderType::Thick)
            .border_style(Style::default().fg(self.border_focus))
            .style(Style::default().bg(modal_bg).fg(self.fg))
            .title(Span::styled(
                format!(" ▸ {title} "),
                Style::default()
                    .fg(self.accent)
                    .add_modifier(Modifier::BOLD),
            ))
    }

    /// High-contrast style for active header tabs or primary confirmations.
    pub fn active_pill_style(&self) -> Style {
        if self.mode == ColorMode::Monochrome {
            Style::default()
                .fg(self.fg_on_accent)
                .add_modifier(Modifier::REVERSED | Modifier::BOLD)
        } else {
            Style::default()
                .fg(self.fg_on_accent)
                .bg(self.accent)
                .add_modifier(Modifier::BOLD)
        }
    }

    /// Selection row style across lists, file browser, and tables.
    pub fn selected_row_style(&self, focused: bool) -> Style {
        if self.mode == ColorMode::Monochrome {
            if focused {
                Style::default().add_modifier(Modifier::REVERSED | Modifier::BOLD)
            } else {
                Style::default().add_modifier(Modifier::UNDERLINED)
            }
        } else if focused {
            Style::default()
                .bg(self.row_highlight)
                .fg(self.accent_alt)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().bg(self.row_highlight)
        }
    }

    /// Keybinding hint label (`key` highlighted without bracket clutter).
    pub fn key_span<'a>(&self, key: &str) -> Span<'a> {
        Span::styled(
            key.to_string(),
            Style::default()
                .fg(self.accent_alt)
                .add_modifier(Modifier::BOLD),
        )
    }

    /// Secondary description label span.
    pub fn label_span<'a>(&self, text: &'a str) -> Span<'a> {
        Span::styled(text, Style::default().fg(self.fg_muted))
    }
}

/// Sanitizes untrusted display strings (filenames, device descriptions, SD labels)
/// by collapsing whitespace controls and stripping ANSI/OSC escape sequences.
pub fn sanitize_display(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        if matches!(ch, '\t' | '\n' | '\r') {
            out.push(' ');
        } else if !ch.is_control() {
            out.push(ch);
        }
    }
    out
}

/// Sanitizes and truncates text cleanly at char boundaries with `…` if needed.
pub fn truncate_display(input: &str, max_chars: usize) -> String {
    let clean = sanitize_display(input);
    if max_chars == 0 {
        return String::new();
    }
    let count = clean.chars().count();
    if count <= max_chars {
        return clean;
    }
    let mut truncated: String = clean.chars().take(max_chars.saturating_sub(1)).collect();
    truncated.push('…');
    truncated
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_no_color_theme_and_display_sanitization() {
        let mono = Theme::resolve(ColorOverride::ForceNoColor);
        assert_eq!(mono.mode, ColorMode::Monochrome);
        assert_eq!(mono.bg, Color::Reset);
        assert_eq!(mono.fg, Color::Reset);
        assert_eq!(mono.accent, Color::Reset);
        assert!(
            mono.active_pill_style()
                .add_modifier
                .contains(Modifier::REVERSED)
        );

        let roland = Theme::roland_truecolor();
        assert_eq!(roland.bg, Color::Reset);
        assert_eq!(roland.surface, Color::Reset);

        let sanitized = sanitize_display("\x1b]0;pwn\x07kick\t01\n.wav\x1b[31m");
        assert_eq!(sanitized, "]0;pwnkick 01 .wav[31m");
        assert_eq!(truncate_display("abcdef", 4), "abc…");
    }
}
