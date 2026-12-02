//! Braille canvas waveform overview widget with playhead and Auto-Chop slice markers.

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Color;
use ratatui::symbols::Marker;
use ratatui::widgets::Widget;
use ratatui::widgets::canvas::{Canvas, Line as CanvasLine};

use crate::ui::theme::RolandTheme;

pub struct WaveformWidget<'a> {
    overview: &'a [f32],
    is_playing: bool,
    progress: f32,
    slice_markers: &'a [f32],
}

impl<'a> WaveformWidget<'a> {
    pub fn new(
        overview: &'a [f32],
        is_playing: bool,
        progress: f32,
        slice_markers: &'a [f32],
    ) -> Self {
        Self {
            overview,
            is_playing,
            progress,
            slice_markers,
        }
    }
}

impl Widget for WaveformWidget<'_> {
    fn render(self, area: Rect, buf: &mut Buffer) {
        if area.width < 4 || area.height < 2 {
            return;
        }

        let playhead = f64::from(self.progress.clamp(0.0, 1.0));
        let wave_idle_color = Color::Rgb(100, 145, 200);

        Canvas::default()
            .background_color(RolandTheme::WELL_BG)
            .marker(Marker::Braille)
            .x_bounds([0.0, 1.0])
            .y_bounds([-1.0, 1.0])
            .paint(|ctx| {
                // Center axis line
                ctx.draw(&CanvasLine {
                    x1: 0.0,
                    y1: 0.0,
                    x2: 1.0,
                    y2: 0.0,
                    color: RolandTheme::BORDER_SUBTLE,
                });

                // Mirrored waveform peaks
                if !self.overview.is_empty() {
                    let n = self.overview.len();
                    // Sample cleanly across available pixel columns (Braille = 2 dots per cell)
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
                            RolandTheme::ACCENT_ORANGE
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

                // Auto-Chop slice markers
                for &ratio in self.slice_markers {
                    let rx = f64::from(ratio.clamp(0.0, 1.0));
                    ctx.draw(&CanvasLine {
                        x1: rx,
                        y1: -1.0,
                        x2: rx,
                        y2: 1.0,
                        color: RolandTheme::ACCENT_CYAN,
                    });
                }

                // Playhead marker
                if self.is_playing {
                    ctx.draw(&CanvasLine {
                        x1: playhead,
                        y1: -1.0,
                        x2: playhead,
                        y2: 1.0,
                        color: RolandTheme::ACCENT_CYAN,
                    });
                }
            })
            .render(area, buf);
    }
}
