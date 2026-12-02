//! Braille canvas waveform overview widget with playhead and Auto-Chop slice markers.

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Color;
use ratatui::symbols::Marker;
use ratatui::widgets::Widget;
use ratatui::widgets::canvas::{Canvas, Line as CanvasLine};

use crate::ui::theme::{ColorMode, Theme};

pub struct WaveformWidget<'a> {
    overview: &'a [f32],
    is_playing: bool,
    progress: f32,
    slice_markers: &'a [f32],
    theme: &'a Theme,
}

impl<'a> WaveformWidget<'a> {
    pub fn new(
        overview: &'a [f32],
        is_playing: bool,
        progress: f32,
        slice_markers: &'a [f32],
        theme: &'a Theme,
    ) -> Self {
        Self {
            overview,
            is_playing,
            progress,
            slice_markers,
            theme,
        }
    }
}

impl Widget for WaveformWidget<'_> {
    fn render(self, area: Rect, buf: &mut Buffer) {
        if area.width < 4 || area.height < 2 {
            return;
        }

        let playhead = f64::from(self.progress.clamp(0.0, 1.0));
        let wave_idle_color = match self.theme.mode {
            ColorMode::Monochrome => self.theme.fg_secondary,
            ColorMode::Ansi256 => Color::Indexed(110),
            ColorMode::TrueColor => Color::Rgb(100, 145, 200),
        };

        Canvas::default()
            .background_color(self.theme.well)
            .marker(Marker::Braille)
            .x_bounds([0.0, 1.0])
            .y_bounds([-1.0, 1.0])
            .paint(|ctx| {
                ctx.draw(&CanvasLine {
                    x1: 0.0,
                    y1: 0.0,
                    x2: 1.0,
                    y2: 0.0,
                    color: self.theme.border_subtle,
                });

                if !self.overview.is_empty() {
                    let n = self.overview.len();
                    let max_cols = ((area.width as usize) * 2).max(1);
                    let step = (n / max_cols).max(1);

                    for i in (0..n).step_by(step) {
                        let amp = self.overview[i..((i + step).min(n))]
                            .iter()
                            .copied()
                            .fold(0.0f32, f32::max);
                        let x = (i as f64 + 0.5) / n as f64;
                        let h = f64::from(amp.clamp(0.03, 1.0)) * 0.92;
                        let color = if self.is_playing && x <= playhead {
                            self.theme.accent
                        } else {
                            wave_idle_color
                        };

                        ctx.draw(&CanvasLine {
                            x1: x,
                            y1: -h,
                            x2: x,
                            y2: h,
                            color,
                        });
                    }
                }

                for &ratio in self.slice_markers {
                    let rx = f64::from(ratio.clamp(0.0, 1.0));
                    ctx.draw(&CanvasLine {
                        x1: rx,
                        y1: -1.0,
                        x2: rx,
                        y2: 1.0,
                        color: self.theme.info,
                    });
                }

                if self.is_playing {
                    ctx.draw(&CanvasLine {
                        x1: playhead,
                        y1: -1.0,
                        x2: playhead,
                        y2: 1.0,
                        color: self.theme.info,
                    });
                }
            })
            .render(area, buf);
    }
}
