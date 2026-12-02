//! Roland SP-404 styled stereo VU meter widget with multi-width scaling.
//!
//! Renders real-time audio levels and peak-hold needles along a -60 dBFS to 0 dBFS track
//! cleanly on ultrawide, standard (`80×24`), and compact split panes using transparent native backgrounds.

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::widgets::Widget;

use crate::ui::theme::{ColorMode, Theme};

pub struct VuMeterWidget<'a> {
    channel_label: &'a str,
    level_db: f32,
    peak_hold_db: f32,
    is_clipped: bool,
    connected: bool,
    theme: &'a Theme,
}

impl<'a> VuMeterWidget<'a> {
    pub fn new(
        channel_label: &'a str,
        level_db: f32,
        peak_hold_db: f32,
        is_clipped: bool,
        connected: bool,
        theme: &'a Theme,
    ) -> Self {
        Self {
            channel_label,
            level_db,
            peak_hold_db,
            is_clipped,
            connected,
            theme,
        }
    }

    /// Converts a dBFS value (-60.0 to 0.0) to a normalized 0.0..=1.0 ratio.
    #[inline]
    pub fn db_to_norm(db: f32) -> f32 {
        if db <= -60.0 {
            0.0
        } else if db >= 0.0 {
            1.0
        } else {
            (db + 60.0) / 60.0
        }
    }

    fn draw_bar(&self, buf: &mut Buffer, bar_start: u16, y: u16, bar_w: usize) {
        let mono = self.theme.mode == ColorMode::Monochrome;
        if !self.connected {
            let offline_char = if mono { "·" } else { "─" };
            for i in 0..bar_w {
                buf.set_string(
                    bar_start + i as u16,
                    y,
                    offline_char,
                    Style::default().fg(self.theme.meter_off).bg(self.theme.bg),
                );
            }
            let msg = if bar_w >= 16 {
                " NO USB SIGNAL "
            } else {
                " NO USB "
            };
            if bar_w >= msg.len() {
                let msg_x = bar_start + ((bar_w - msg.len()) / 2) as u16;
                buf.set_string(
                    msg_x,
                    y,
                    msg,
                    Style::default()
                        .fg(self.theme.fg_muted)
                        .bg(self.theme.bg)
                        .add_modifier(Modifier::DIM),
                );
            }
            return;
        }

        let peak_norm = Self::db_to_norm(self.peak_hold_db);
        let peak_idx = ((peak_norm * bar_w as f32).floor() as usize).min(bar_w - 1);
        let show_peak = self.peak_hold_db > -59.5;
        let lit_glyph = if mono { "█" } else { "▰" };
        let off_glyph = if mono { "·" } else { "▱" };

        for i in 0..bar_w {
            let seg_norm = (i as f32 + 0.5) / (bar_w as f32);
            let seg_db = -60.0 + seg_norm * 60.0;
            let cx = bar_start + i as u16;

            let zone_color = if seg_db >= -3.0 {
                self.theme.err
            } else if seg_db >= -12.0 {
                self.theme.warn
            } else {
                self.theme.ok
            };

            if show_peak && i == peak_idx {
                let needle_color = if self.peak_hold_db >= -3.0 {
                    self.theme.err
                } else if self.peak_hold_db >= -12.0 {
                    self.theme.warn
                } else {
                    self.theme.fg
                };
                buf.set_string(
                    cx,
                    y,
                    "┃",
                    Style::default()
                        .fg(needle_color)
                        .bg(self.theme.bg)
                        .add_modifier(Modifier::BOLD),
                );
            } else if seg_db <= self.level_db {
                buf.set_string(
                    cx,
                    y,
                    lit_glyph,
                    Style::default().fg(zone_color).bg(self.theme.bg),
                );
            } else {
                buf.set_string(
                    cx,
                    y,
                    off_glyph,
                    Style::default().fg(self.theme.meter_off).bg(self.theme.bg),
                );
            }
        }
    }
}

impl Widget for VuMeterWidget<'_> {
    fn render(self, area: Rect, buf: &mut Buffer) {
        if area.height == 0 || area.width < 10 {
            return;
        }

        let y = area.y;
        let x0 = area.x;
        let mono = self.theme.mode == ColorMode::Monochrome;

        if area.width >= 34 {
            // Full layout: [L] ▰▰▰▱▱▱ CLIP  -12.4 dB
            buf.set_string(
                x0,
                y,
                format!("[{}]", self.channel_label),
                Style::default()
                    .fg(self.theme.fg)
                    .bg(self.theme.bg)
                    .add_modifier(Modifier::BOLD),
            );

            let bar_start = x0 + 4;
            let bar_w = area.width.saturating_sub(18) as usize;
            if bar_w > 0 {
                self.draw_bar(buf, bar_start, y, bar_w);
            }

            let right_x = bar_start + bar_w as u16 + 1;
            let clip_style = if self.is_clipped {
                if mono {
                    Style::default()
                        .fg(self.theme.fg_on_accent)
                        .add_modifier(Modifier::REVERSED | Modifier::BOLD)
                } else {
                    Style::default()
                        .fg(self.theme.fg_on_accent)
                        .bg(self.theme.err)
                        .add_modifier(Modifier::BOLD)
                }
            } else {
                Style::default().fg(self.theme.meter_off).bg(self.theme.bg)
            };
            buf.set_string(right_x, y, "CLIP", clip_style);

            let db_str = if !self.connected {
                "     N/A".to_string()
            } else if self.level_db <= -59.5 {
                "  -∞ dB".to_string()
            } else {
                format!("{:+.1} dB", self.level_db)
            };
            let readout = format!("{db_str:>8}");
            let readout_color = if !self.connected {
                self.theme.fg_muted
            } else if self.is_clipped {
                self.theme.err
            } else if self.level_db >= -12.0 {
                self.theme.warn
            } else {
                self.theme.fg_secondary
            };
            buf.set_string(
                right_x + 5,
                y,
                &readout,
                Style::default().fg(readout_color).bg(self.theme.bg),
            );
        } else if area.width >= 20 {
            // Compact layout: L ▰▰▰▱▱ -12dB
            buf.set_string(
                x0,
                y,
                self.channel_label,
                Style::default()
                    .fg(self.theme.fg)
                    .bg(self.theme.bg)
                    .add_modifier(Modifier::BOLD),
            );
            let bar_start = x0 + 2;
            let bar_w = area.width.saturating_sub(9) as usize;
            if bar_w > 0 {
                self.draw_bar(buf, bar_start, y, bar_w);
            }
            let right_x = bar_start + bar_w as u16 + 1;
            let short_db = if !self.connected {
                "  N/A".to_string()
            } else if self.is_clipped {
                " CLIP".to_string()
            } else if self.level_db <= -59.5 {
                "  -∞ ".to_string()
            } else {
                format!("{:+4.0}dB", self.level_db)
            };
            let col = if self.is_clipped {
                self.theme.err
            } else {
                self.theme.fg_secondary
            };
            buf.set_string(
                right_x,
                y,
                format!("{short_db:>6}"),
                Style::default().fg(col).bg(self.theme.bg),
            );
        } else {
            // Ultra-compact: L ▰▰▱▱
            buf.set_string(
                x0,
                y,
                self.channel_label,
                Style::default()
                    .fg(self.theme.fg)
                    .bg(self.theme.bg)
                    .add_modifier(Modifier::BOLD),
            );
            let bar_w = area.width.saturating_sub(2) as usize;
            if bar_w > 0 {
                self.draw_bar(buf, x0 + 2, y, bar_w);
            }
        }
    }
}

/// Decibel scale tick bar aligned directly under full-width `VuMeterWidget`.
pub struct VuScaleWidget<'a> {
    theme: &'a Theme,
}

impl<'a> VuScaleWidget<'a> {
    pub const fn new(theme: &'a Theme) -> Self {
        Self { theme }
    }
}

impl Widget for VuScaleWidget<'_> {
    fn render(self, area: Rect, buf: &mut Buffer) {
        if area.height == 0 || area.width < 34 {
            return;
        }

        let bar_start = area.x + 4;
        let bar_w = area.width.saturating_sub(18);
        if bar_w < 8 {
            return;
        }

        let ticks: &[(f32, &str)] = &[
            (-60.0, "-60"),
            (-48.0, "-48"),
            (-36.0, "-36"),
            (-24.0, "-24"),
            (-12.0, "-12"),
            (-6.0, "-6"),
            (-3.0, "-3"),
            (0.0, "0"),
        ];

        let mut last_end = bar_start;
        for &(db, label) in ticks {
            let norm = VuMeterWidget::db_to_norm(db);
            let mut pos = bar_start + (norm * (bar_w.saturating_sub(1)) as f32).round() as u16;
            let len = label.len() as u16;
            if pos + len > bar_start + bar_w {
                pos = (bar_start + bar_w).saturating_sub(len);
            }
            if pos < last_end && db > -60.0 {
                continue;
            }

            let color = if db >= 0.0 {
                self.theme.err
            } else if db >= -12.0 {
                self.theme.warn
            } else {
                self.theme.fg_muted
            };

            buf.set_string(
                pos,
                area.y,
                label,
                Style::default().fg(color).bg(self.theme.bg),
            );
            last_end = pos + len + 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_db_to_norm_boundaries() {
        assert_eq!(VuMeterWidget::db_to_norm(-60.0), 0.0);
        assert_eq!(VuMeterWidget::db_to_norm(0.0), 1.0);
        assert_eq!(VuMeterWidget::db_to_norm(-30.0), 0.5);
    }

    #[test]
    fn test_db_to_norm_clamping() {
        assert_eq!(VuMeterWidget::db_to_norm(-100.0), 0.0);
        assert_eq!(VuMeterWidget::db_to_norm(-60.001), 0.0);
        assert_eq!(VuMeterWidget::db_to_norm(3.0), 1.0);
        assert_eq!(VuMeterWidget::db_to_norm(12.0), 1.0);
    }

    #[test]
    fn test_db_to_norm_intermediate() {
        let norm_12 = VuMeterWidget::db_to_norm(-12.0);
        assert!((norm_12 - 0.8).abs() < f32::EPSILON);

        let norm_6 = VuMeterWidget::db_to_norm(-6.0);
        assert!((norm_6 - 0.9).abs() < f32::EPSILON);
    }
}
