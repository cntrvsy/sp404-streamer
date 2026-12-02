//! Stream HUD tab view: Master Stereo VU Console & Monitor Output Routing (pure render).

use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;

use crate::audio::state::SharedAudioState;
use crate::ui::app::HitAreas;
use crate::ui::theme::{Theme, truncate_display};
use crate::ui::widgets::{VuMeterWidget, VuScaleWidget};

/// Selectable control rows inside the Monitor & Output Routing deck.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum StreamControl {
    #[default]
    Gain,
    Sink,
    Speakers,
}

impl StreamControl {
    pub const fn next(self) -> Self {
        match self {
            Self::Gain => Self::Sink,
            Self::Sink => Self::Speakers,
            Self::Speakers => Self::Gain,
        }
    }

    pub const fn prev(self) -> Self {
        match self {
            Self::Gain => Self::Speakers,
            Self::Sink => Self::Gain,
            Self::Speakers => Self::Sink,
        }
    }
}

/// Real-time stereo metering & gain snapshot passed to `render_stream_view`.
pub struct StreamMetrics {
    pub cur_l: f32,
    pub cur_r: f32,
    pub peak_hold_l: f32,
    pub peak_hold_r: f32,
    pub is_clipped_l: bool,
    pub is_clipped_r: bool,
    pub volume_percent: f32,
}

pub fn render_stream_view(
    frame: &mut Frame,
    area: Rect,
    state: &SharedAudioState,
    metrics: &StreamMetrics,
    focus: StreamControl,
    theme: &Theme,
    hit_areas: &mut HitAreas,
) {
    hit_areas.gain_bar = None;
    if area.width < 12 || area.height < 6 {
        return;
    }

    let is_connected = state.is_connected();
    let vu_h = 9.min(area.height.saturating_sub(5).max(4));
    let deck_chunks = Layout::vertical([Constraint::Length(vu_h), Constraint::Fill(1)]).split(area);

    // =========================================================================
    // TOP CARD: MASTER VU CONSOLE & PIPEWIRE TELEMETRY
    // =========================================================================
    let vu_block = theme.rack_block("MASTER VU CONSOLE", false);
    let vu_inner = vu_block.inner(deck_chunks[0]);
    frame.render_widget(vu_block, deck_chunks[0]);

    let vu_rows = Layout::vertical([
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Fill(1),
    ])
    .split(vu_inner);

    let peak_max = metrics.cur_l.max(metrics.cur_r);
    let (peak_str, peak_color) = if !is_connected {
        ("UNAVAILABLE (USB DISCONNECTED)".to_string(), theme.fg_muted)
    } else if peak_max <= -59.5 {
        ("-∞ dBFS".to_string(), theme.fg_secondary)
    } else {
        let color = if peak_max >= -0.1 {
            theme.err
        } else if peak_max >= -12.0 {
            theme.warn
        } else {
            theme.fg_secondary
        };
        (format!("{peak_max:.1} dBFS"), color)
    };

    if vu_rows[0].height > 0 {
        let peak_line = Line::from(vec![
            Span::styled("MAX PEAK: ", Style::default().fg(theme.fg_muted)),
            Span::styled(
                peak_str,
                Style::default().fg(peak_color).add_modifier(Modifier::BOLD),
            ),
            Span::raw("   "),
            theme.key_span("c"),
            theme.label_span(" Reset Clip"),
        ]);
        frame.render_widget(Paragraph::new(peak_line), vu_rows[0]);
    }

    if vu_rows[1].height > 0 {
        frame.render_widget(
            VuMeterWidget::new(
                "L",
                metrics.cur_l,
                metrics.peak_hold_l,
                metrics.is_clipped_l,
                is_connected,
                theme,
            ),
            vu_rows[1],
        );
    }
    if vu_rows[2].height > 0 {
        frame.render_widget(
            VuMeterWidget::new(
                "R",
                metrics.cur_r,
                metrics.peak_hold_r,
                metrics.is_clipped_r,
                is_connected,
                theme,
            ),
            vu_rows[2],
        );
    }
    if vu_rows[3].height > 0 {
        frame.render_widget(VuScaleWidget::new(theme), vu_rows[3]);
    }

    let max_dev_w = vu_inner.width.saturating_sub(11).max(12) as usize;
    let device_desc = truncate_display(&state.device_name.read(), max_dev_w);
    if vu_rows[4].height > 0 {
        frame.render_widget(
            Paragraph::new(Line::from(vec![
                Span::styled("DEVICE:   ", Style::default().fg(theme.fg_muted)),
                Span::styled(
                    device_desc,
                    Style::default().fg(theme.fg).add_modifier(Modifier::BOLD),
                ),
            ])),
            vu_rows[4],
        );
    }

    if vu_rows[5].height > 0 {
        let (pw_text, pw_color) = if is_connected {
            ("● 48kHz Stereo Float32 (Active Link)", theme.ok)
        } else {
            (
                "○ Standby (Plug in SP-404MKII via USB-C Audio)",
                theme.fg_muted,
            )
        };
        frame.render_widget(
            Paragraph::new(Line::from(vec![
                Span::styled("PIPEWIRE: ", Style::default().fg(theme.fg_muted)),
                Span::styled(pw_text, Style::default().fg(pw_color)),
            ])),
            vu_rows[5],
        );
    }

    if vu_rows[6].height > 0 {
        frame.render_widget(
            Paragraph::new(Line::from(vec![
                Span::styled("TARGET:   ", Style::default().fg(theme.fg_muted)),
                Span::styled(
                    "Discord / Vesktop / OBS Studio (sp404_streamer_playback)",
                    Style::default().fg(theme.fg_secondary),
                ),
            ])),
            vu_rows[6],
        );
    }

    // =========================================================================
    // BOTTOM CARD: MONITOR & OUTPUT ROUTING
    // =========================================================================
    let monitor_block = theme.rack_block("MONITOR & OUTPUT ROUTING", true);
    let mon_inner = monitor_block.inner(deck_chunks[1]);
    frame.render_widget(monitor_block, deck_chunks[1]);

    let mon_rows = Layout::vertical([
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Fill(1),
    ])
    .split(mon_inner);

    // Row 0: Monitor Gain
    if mon_rows[0].height > 0 {
        let gain_selected = focus == StreamControl::Gain;
        let label_w = 16.min(mon_rows[0].width);
        let readout_w = 28.min(mon_rows[0].width.saturating_sub(label_w));
        let gain_row = Layout::horizontal([
            Constraint::Length(label_w),
            Constraint::Fill(1),
            Constraint::Length(readout_w),
        ])
        .split(mon_rows[0]);

        let marker_gain = if gain_selected { "▶ " } else { "  " };
        frame.render_widget(
            Paragraph::new(Line::from(vec![
                Span::styled(
                    marker_gain,
                    Style::default()
                        .fg(theme.accent)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::styled(
                    "MONITOR GAIN:",
                    Style::default()
                        .fg(if gain_selected {
                            theme.fg
                        } else {
                            theme.fg_secondary
                        })
                        .add_modifier(Modifier::BOLD),
                ),
            ])),
            gain_row[0],
        );

        hit_areas.gain_bar = Some(gain_row[1]);
        let bar_w = gain_row[1].width as usize;
        if bar_w > 2 {
            let ratio = (metrics.volume_percent / 150.0).clamp(0.0, 1.0);
            let filled = ((ratio * (bar_w as f32)).round() as usize).min(bar_w);
            let unity_idx = (((100.0 / 150.0) * (bar_w as f32)).round() as usize).min(bar_w - 1);
            let mut bar_spans = Vec::with_capacity(bar_w);
            for i in 0..bar_w {
                if i == filled.saturating_sub(1) && filled > 0 {
                    bar_spans.push(Span::styled(
                        "●",
                        Style::default()
                            .fg(theme.accent_alt)
                            .bg(theme.well)
                            .add_modifier(Modifier::BOLD),
                    ));
                } else if i < filled {
                    let col = if i > unity_idx {
                        theme.accent_alt
                    } else {
                        theme.accent
                    };
                    bar_spans.push(Span::styled("━", Style::default().fg(col).bg(theme.well)));
                } else if i == unity_idx {
                    bar_spans.push(Span::styled(
                        "│",
                        Style::default().fg(theme.fg_muted).bg(theme.well),
                    ));
                } else {
                    bar_spans.push(Span::styled(
                        "─",
                        Style::default().fg(theme.meter_off).bg(theme.well),
                    ));
                }
            }
            frame.render_widget(Paragraph::new(Line::from(bar_spans)), gain_row[1]);
        }

        let (chip_color, chip_text) = if metrics.volume_percent <= 0.01 {
            (theme.err, "MUTED (0%)".to_string())
        } else if (metrics.volume_percent - 100.0).abs() < 0.5 {
            (theme.accent_alt, "100% (+0.0 dB)".to_string())
        } else {
            let db = 20.0 * (metrics.volume_percent / 100.0).log10();
            (
                theme.fg,
                format!("{:.0}% ({db:+.1} dB)", metrics.volume_percent),
            )
        };
        frame.render_widget(
            Paragraph::new(Line::from(vec![
                Span::raw(" "),
                Span::styled(
                    format!("[{chip_text}]"),
                    Style::default().fg(chip_color).add_modifier(Modifier::BOLD),
                ),
                Span::raw(" "),
                theme.key_span("0"),
                theme.label_span(" Unity"),
            ])),
            gain_row[2],
        );
    }

    // Row 1: Audio Sink
    if mon_rows[1].height > 0 {
        let sink_selected = focus == StreamControl::Sink;
        let current_sink = state.selected_sink_name.read().clone();
        let available_sinks = state.available_sinks.read().clone();
        let max_sink_w = mon_inner.width.saturating_sub(38).max(16) as usize;
        let sink_label = truncate_display(
            &match &current_sink {
                None => "System Default (Follow OS)".to_string(),
                Some(name) => available_sinks
                    .iter()
                    .find(|s| &s.name == name)
                    .map(|s| s.description.clone())
                    .unwrap_or_else(|| name.clone()),
            },
            max_sink_w,
        );

        let marker_sink = if sink_selected { "▶ " } else { "  " };
        frame.render_widget(
            Paragraph::new(Line::from(vec![
                Span::styled(
                    marker_sink,
                    Style::default()
                        .fg(theme.accent)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::styled(
                    "AUDIO SINK:   ",
                    Style::default()
                        .fg(if sink_selected {
                            theme.fg
                        } else {
                            theme.fg_secondary
                        })
                        .add_modifier(Modifier::BOLD),
                ),
                Span::styled(
                    sink_label,
                    Style::default().fg(theme.info).add_modifier(Modifier::BOLD),
                ),
                Span::raw("  "),
                theme.key_span("s"),
                theme.label_span(" Cycle  "),
                theme.key_span("r"),
                theme.label_span(" Refresh"),
            ])),
            mon_rows[1],
        );
    }

    // Row 2: PC Speakers Pass-Through
    if mon_rows[2].height > 0 {
        let spk_selected = focus == StreamControl::Speakers;
        let is_unlinked = state.is_local_monitor_unlinked();
        let (spk_text, spk_color) = if is_unlinked {
            ("● MUTED (STREAM ONLY)", theme.warn)
        } else {
            ("● LIVE (PASS-THROUGH)", theme.ok)
        };
        let marker_spk = if spk_selected { "▶ " } else { "  " };
        frame.render_widget(
            Paragraph::new(Line::from(vec![
                Span::styled(
                    marker_spk,
                    Style::default()
                        .fg(theme.accent)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::styled(
                    "PC SPEAKERS:  ",
                    Style::default()
                        .fg(if spk_selected {
                            theme.fg
                        } else {
                            theme.fg_secondary
                        })
                        .add_modifier(Modifier::BOLD),
                ),
                Span::styled(
                    spk_text,
                    Style::default().fg(spk_color).add_modifier(Modifier::BOLD),
                ),
                Span::raw("  "),
                theme.key_span("m / Space"),
                theme.label_span(" Toggle"),
            ])),
            mon_rows[2],
        );
    }

    // Row 3: Quick inline tips
    if mon_rows[3].height > 0 {
        frame.render_widget(
            Paragraph::new(Line::from(vec![
                Span::raw("  "),
                theme.key_span("↑/↓"),
                theme.label_span(" Select   "),
                theme.key_span("←/→"),
                theme.label_span(" Adjust Gain / Sink   "),
                Span::styled(
                    "(Direct SP-404 headphone monitoring? Press [m] to mute PC speakers)",
                    Style::default().fg(theme.fg_muted),
                ),
            ])),
            mon_rows[3],
        );
    }
}
