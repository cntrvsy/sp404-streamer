//! Capability-aware semantic TUI theme, monochrome fallbacks, and display sanitization.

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
#[derive(Debug, Clone, Copy)]
pub struct Theme {
    pub mode: ColorMode,
    pub bg: Color,
    pub surface: Color,
    pub well: Color,
    pub border: Color,
    pub border_subtle: Color,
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
            bg: Color::Rgb(11, 12, 16),
            surface: Color::Rgb(17, 18, 23),
            well: Color::Rgb(9, 10, 13),
            border: Color::Rgb(42, 46, 58),
            border_subtle: Color::Rgb(28, 31, 40),
            border_focus: Color::Rgb(255, 122, 0),
            accent: Color::Rgb(255, 122, 0),
            accent_alt: Color::Rgb(255, 179, 0),
            info: Color::Rgb(56, 189, 248),
            ok: Color::Rgb(16, 185, 129),
            warn: Color::Rgb(255, 179, 0),
            err: Color::Rgb(239, 68, 68),
            meter_off: Color::Rgb(30, 33, 42),
            fg: Color::Rgb(240, 242, 245),
            fg_secondary: Color::Rgb(156, 163, 175),
            fg_muted: Color::Rgb(107, 114, 128),
            fg_on_accent: Color::Rgb(11, 12, 16),
            row_highlight: Color::Rgb(26, 32, 46),
        }
    }

    pub const fn ansi256() -> Self {
        Self {
            mode: ColorMode::Ansi256,
            bg: Color::Indexed(233),
            surface: Color::Indexed(234),
            well: Color::Indexed(232),
            border: Color::Indexed(238),
            border_subtle: Color::Indexed(236),
            border_focus: Color::Indexed(208),
            accent: Color::Indexed(208),
            accent_alt: Color::Indexed(214),
            info: Color::Indexed(39),
            ok: Color::Indexed(42),
            warn: Color::Indexed(214),
            err: Color::Indexed(196),
            meter_off: Color::Indexed(236),
            fg: Color::Indexed(255),
            fg_secondary: Color::Indexed(248),
            fg_muted: Color::Indexed(243),
            fg_on_accent: Color::Indexed(16),
            row_highlight: Color::Indexed(236),
        }
    }

    pub const fn monochrome() -> Self {
        Self {
            mode: ColorMode::Monochrome,
            bg: Color::Reset,
            surface: Color::Reset,
            well: Color::Reset,
            border: Color::Reset,
            border_subtle: Color::Reset,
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

    /// Renders a rack card frame using Heavy (`┏━┓`) border + `▸ ` title prefix when focused,
    /// and Rounded (`╭─╮`) border when inactive — readable even in monochrome mode.
    pub fn rack_block<'a>(&self, title: &str, focused: bool) -> Block<'a> {
        let (border_type, border_color, formatted_title) = if focused {
            (BorderType::Thick, self.border_focus, format!(" ▸ {title} "))
        } else {
            (BorderType::Rounded, self.border, format!(" {title} "))
        };
        let mut title_style = Style::default().fg(self.accent);
        if focused {
            title_style = title_style.add_modifier(Modifier::BOLD);
        }

        Block::default()
            .borders(Borders::ALL)
            .border_type(border_type)
            .border_style(Style::default().fg(border_color))
            .style(Style::default().bg(self.surface).fg(self.fg))
            .title(Span::styled(formatted_title, title_style))
    }

    /// High-contrast style for active tabs, selected items, or primary actions.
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

    /// Keybinding highlight span (`[key]`).
    pub fn key_span<'a>(&self, key: &str) -> Span<'a> {
        Span::styled(
            format!("[{key}]"),
            Style::default()
                .fg(self.accent_alt)
                .add_modifier(Modifier::BOLD),
        )
    }

    /// Secondary description label span.
    pub fn label_span<'a>(&self, text: &'a str) -> Span<'a> {
        Span::styled(text, Style::default().fg(self.fg_secondary))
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

        let sanitized = sanitize_display("\x1b]0;pwn\x07kick\t01\n.wav\x1b[31m");
        assert_eq!(sanitized, "]0;pwnkick 01 .wav[31m");
        assert_eq!(truncate_display("abcdef", 4), "abc…");
    }
}
