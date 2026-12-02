//! Authentic `128 × 64` SP-404MKII Monochrome OLED Display Simulator Widget.
//!
//! Maps each `128 × 64` 1-bit pixel matrix deterministically onto a `64 × 16`
//! Unicode Braille (`U+2800`) grid (`2 × 4` dots per terminal cell) inside a
//! recessed bezel, with nearest-neighbor scaling on compact terminals.

use ratatui::buffer::Buffer;
use ratatui::layout::{Alignment, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::block::Title;
use ratatui::widgets::{Block, BorderType, Borders, Widget};

use crate::oled_studio::{MonoFrame, OLED_HEIGHT, OLED_WIDTH};
use crate::ui::theme::{ColorMode, Theme};

/// Ideal terminal dimensions for exact 1:1 `128 × 64` Braille dot mapping.
pub const OLED_BRAILLE_COLS: usize = OLED_WIDTH / 2; // 64
pub const OLED_BRAILLE_ROWS: usize = OLED_HEIGHT / 4; // 16

const BRAILLE_DOT_BITS: [(usize, usize, u8); 8] = [
    (0, 0, 0x01),
    (0, 1, 0x02),
    (0, 2, 0x04),
    (1, 0, 0x08),
    (1, 1, 0x10),
    (1, 2, 0x20),
    (0, 3, 0x40),
    (1, 3, 0x80),
];

/// Converts a `2 × 4` block at Braille cell `(cx, cy)` (`0..64`, `0..16`) into its exact Unicode Braille char.
pub fn sample_braille_cell(frame: &MonoFrame, cx: usize, cy: usize) -> char {
    let mut mask = 0u8;
    for &(dx, dy, bit) in &BRAILLE_DOT_BITS {
        let px = cx * 2 + dx;
        let py = cy * 4 + dy;
        if px < OLED_WIDTH && py < OLED_HEIGHT && frame.get(px, py) {
            mask |= bit;
        }
    }
    char::from_u32(0x2800 + u32::from(mask)).unwrap_or(' ')
}

fn sample_braille_cell_scaled(
    frame: &MonoFrame,
    cx: usize,
    cy: usize,
    cols: usize,
    rows: usize,
) -> char {
    if cols == OLED_BRAILLE_COLS && rows == OLED_BRAILLE_ROWS {
        return sample_braille_cell(frame, cx, cy);
    }
    let total_px_w = (cols * 2).max(1);
    let total_px_h = (rows * 4).max(1);
    let mut mask = 0u8;
    for &(dx, dy, bit) in &BRAILLE_DOT_BITS {
        let px = ((cx * 2 + dx) * OLED_WIDTH) / total_px_w;
        let py = ((cy * 4 + dy) * OLED_HEIGHT) / total_px_h;
        if px < OLED_WIDTH && py < OLED_HEIGHT && frame.get(px, py) {
            mask |= bit;
        }
    }
    char::from_u32(0x2800 + u32::from(mask)).unwrap_or(' ')
}

pub struct OledDisplayWidget<'a> {
    frame: &'a MonoFrame,
    amber_tint: bool,
    frame_index: usize,
    total_frames: usize,
    is_playing: bool,
    focused: bool,
    theme: &'a Theme,
}

impl<'a> OledDisplayWidget<'a> {
    pub fn new(
        frame: &'a MonoFrame,
        amber_tint: bool,
        frame_index: usize,
        total_frames: usize,
        is_playing: bool,
        focused: bool,
        theme: &'a Theme,
    ) -> Self {
        Self {
            frame,
            amber_tint,
            frame_index,
            total_frames,
            is_playing,
            focused,
            theme,
        }
    }
}

impl Widget for OledDisplayWidget<'_> {
    fn render(self, area: Rect, buf: &mut Buffer) {
        if area.width < 4 || area.height < 3 {
            return;
        }

        let (play_text, play_color) = if self.is_playing {
            (" ▶ PLAY ", self.theme.ok)
        } else {
            (" ⏸ PAUSE ", self.theme.warn)
        };

        let (border_type, border_color, left_title) = if self.focused {
            (
                BorderType::Thick,
                self.theme.border_focus,
                " ▸ OLED 128×64 • 1-BIT BMP ",
            )
        } else {
            (
                BorderType::Rounded,
                self.theme.border,
                " OLED 128×64 • 1-BIT BMP ",
            )
        };

        let bezel = Block::default()
            .borders(Borders::ALL)
            .border_type(border_type)
            .border_style(Style::default().fg(border_color))
            .style(Style::default().bg(self.theme.well))
            .title(
                Title::from(Span::styled(
                    left_title,
                    Style::default().fg(self.theme.fg_muted),
                ))
                .alignment(Alignment::Left),
            )
            .title(
                Title::from(Span::styled(
                    format!(
                        " FRAME {:02}/{:02} ",
                        self.frame_index + 1,
                        self.total_frames
                    ),
                    Style::default()
                        .fg(self.theme.accent_alt)
                        .add_modifier(Modifier::BOLD),
                ))
                .alignment(Alignment::Right),
            )
            .title_bottom(
                Line::from(Span::styled(
                    play_text,
                    Style::default().fg(play_color).add_modifier(Modifier::BOLD),
                ))
                .alignment(Alignment::Right),
            );

        let inner = bezel.inner(area);
        bezel.render(area, buf);

        if inner.width == 0 || inner.height == 0 {
            return;
        }

        let cols = (inner.width as usize).min(OLED_BRAILLE_COLS);
        let rows = (inner.height as usize).min(OLED_BRAILLE_ROWS);

        let offset_x = inner.x + ((inner.width as usize - cols) / 2) as u16;
        let offset_y = inner.y + ((inner.height as usize - rows) / 2) as u16;

        let (lit_color, screen_bg) = match self.theme.mode {
            ColorMode::Monochrome => (Color::Reset, Color::Reset),
            ColorMode::Ansi256 => {
                let fg = if self.amber_tint {
                    self.theme.accent_alt
                } else {
                    Color::Indexed(255)
                };
                (fg, Color::Indexed(232))
            }
            ColorMode::TrueColor => {
                let fg = if self.amber_tint {
                    self.theme.accent_alt
                } else {
                    Color::Rgb(242, 246, 252)
                };
                (fg, Color::Rgb(5, 6, 8))
            }
        };
        let cell_style = Style::default().fg(lit_color).bg(screen_bg);

        for cy in 0..rows {
            for cx in 0..cols {
                let ch = sample_braille_cell_scaled(self.frame, cx, cy, cols, rows);
                if let Some(cell) = buf.cell_mut((offset_x + cx as u16, offset_y + cy as u16)) {
                    cell.set_char(ch).set_style(cell_style);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_braille_1to1_dot_mapping() {
        let mut frame = MonoFrame::default();

        // Empty cell -> U+2800 (blank braille pattern)
        assert_eq!(sample_braille_cell(&frame, 0, 0), '\u{2800}');

        // Top-left pixel (0, 0) -> dot 1 (bit 0x01)
        frame.set(0, 0, true);
        assert_eq!(sample_braille_cell(&frame, 0, 0), '\u{2801}');

        // Bottom-right pixel of first cell (1, 3) -> dot 8 (bit 0x80)
        frame.set(1, 3, true);
        assert_eq!(sample_braille_cell(&frame, 0, 0), '\u{2881}');

        // Adjacent cell (cx = 1, cy = 0 -> pixels x=2..3, y=0..3) full 2x4 block -> U+28FF
        for dy in 0..4 {
            for dx in 0..2 {
                frame.set(2 + dx, dy, true);
            }
        }
        assert_eq!(sample_braille_cell(&frame, 1, 0), '\u{28FF}');
    }
}
