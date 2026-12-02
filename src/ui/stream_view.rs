//! Stream HUD tab view: Master Stereo VU Console & Monitor Output Routing.

use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;

use crate::audio::state::SharedAudioState;
use crate::ui::app::HitAreas;
use crate::ui::theme::RolandTheme;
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

/// Real-time stereo metering snapshot passed to `render_stream_view`.
pub struct StreamMetrics {
    pub cur_l: f32,
    pub cur_r: f32,
    pub peak_hold_l: f32,
    pub peak_hold_r: f32,
    pub is_clipped_l: bool,
    pub is_clipped_r: bool,
}

pub fn render_stream_view(
    frame: &mut Frame,
    area: Rect,
    state: &SharedAudioState,
    volume_percent: f32,
    metrics: &StreamMetrics,
    focus: StreamControl,
    hit_areas: &mut HitAreas,
) {
    hit_areas.gain_bar = None;

    let deck_chunks = Layout::vertical([Constraint::Length(9), Constraint::Fill(1)]).split(area);

    // =========================================================================
    // TOP CARD: MASTER VU CONSOLE & PIPEWIRE TELEMETRY
    // =========================================================================
    let vu_block = RolandTheme::rack_block("MASTER VU CONSOLE", false);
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
    let peak_color = if peak_max >= -0.1 {
        RolandTheme::METER_RED
    } else if peak_max >= -12.0 {
        RolandTheme::METER_AMBER
    } else {
        RolandTheme::TEXT_SECONDARY
    };
    let peak_str = if peak_max <= -59.5 {
        "-∞ dB".to_string()
    } else {
        format!("{peak_max:.1} dBFS")
    };

    let peak_line = Line::from(vec![
        Span::styled("MAX PEAK: ", Style::default().fg(RolandTheme::TEXT_MUTED)),
        Span::styled(
            peak_str,
            Style::default().fg(peak_color).add_modifier(Modifier::BOLD),
        ),
        Span::raw("   "),
        RolandTheme::key_span("c"),
        RolandTheme::label_span(" Reset Clip"),
    ]);
    frame.render_widget(Paragraph::new(peak_line), vu_rows[0]);

    frame.render_widget(
        VuMeterWidget::new(
            "L",
            metrics.cur_l,
            metrics.peak_hold_l,
            metrics.is_clipped_l,
        ),
        vu_rows[1],
    );
    frame.render_widget(
        VuMeterWidget::new(
            "R",
            metrics.cur_r,
            metrics.peak_hold_r,
            metrics.is_clipped_r,
        ),
        vu_rows[2],
    );
    frame.render_widget(VuScaleWidget, vu_rows[3]);

    let is_connected = state.is_connected();
    let device_desc = state.device_name.read().clone();

    frame.render_widget(
        Paragraph::new(Line::from(vec![
            Span::styled("DEVICE:   ", Style::default().fg(RolandTheme::TEXT_MUTED)),
            Span::styled(
                device_desc,
                Style::default()
                    .fg(RolandTheme::TEXT_PRIMARY)
                    .add_modifier(Modifier::BOLD),
            ),
        ])),
        vu_rows[4],
    );

    let (pw_text, pw_color) = if is_connected {
        (
            "● 48kHz Stereo Float32 (Active Link)",
            RolandTheme::METER_GREEN,
        )
    } else {
        (
            "○ Idle / Searching for SP-404MKII...",
            RolandTheme::TEXT_MUTED,
        )
    };
    frame.render_widget(
        Paragraph::new(Line::from(vec![
            Span::styled("PIPEWIRE: ", Style::default().fg(RolandTheme::TEXT_MUTED)),
            Span::styled(pw_text, Style::default().fg(pw_color)),
        ])),
        vu_rows[5],
    );

    if vu_rows[6].height > 0 {
        frame.render_widget(
            Paragraph::new(Line::from(vec![
                Span::styled("TARGET:   ", Style::default().fg(RolandTheme::TEXT_MUTED)),
                Span::styled(
                    "Discord / Vesktop / OBS Studio (sp404_streamer_playback)",
                    Style::default().fg(RolandTheme::TEXT_SECONDARY),
                ),
            ])),
            vu_rows[6],
        );
    }

    // =========================================================================
    // BOTTOM CARD: MONITOR & OUTPUT ROUTING
    // =========================================================================
    let monitor_block = RolandTheme::rack_block("MONITOR & OUTPUT ROUTING", true);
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
    let gain_selected = focus == StreamControl::Gain;
    let gain_row = Layout::horizontal([
        Constraint::Length(16),
        Constraint::Fill(1),
        Constraint::Length(28),
    ])
    .split(mon_rows[0]);

    let marker_gain = if gain_selected { "▶ " } else { "  " };
    frame.render_widget(
        Paragraph::new(Line::from(vec![
            Span::styled(
                marker_gain,
                Style::default()
                    .fg(RolandTheme::ACCENT_ORANGE)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                "MONITOR GAIN:",
                Style::default()
                    .fg(if gain_selected {
                        RolandTheme::TEXT_PRIMARY
                    } else {
                        RolandTheme::TEXT_SECONDARY
                    })
                    .add_modifier(Modifier::BOLD),
            ),
        ])),
        gain_row[0],
    );

    hit_areas.gain_bar = Some(gain_row[1]);
    let bar_w = gain_row[1].width as usize;
    if bar_w > 2 {
        let ratio = (volume_percent / 150.0).clamp(0.0, 1.0);
        let filled = ((ratio * (bar_w as f32)).round() as usize).min(bar_w);
        let unity_idx = (((100.0 / 150.0) * (bar_w as f32)).round() as usize).min(bar_w - 1);
        let mut bar_spans = Vec::with_capacity(bar_w);
        for i in 0..bar_w {
            if i == filled.saturating_sub(1) && filled > 0 {
                bar_spans.push(Span::styled(
                    "●",
                    Style::default()
                        .fg(RolandTheme::ACCENT_AMBER)
                        .bg(RolandTheme::WELL_BG)
                        .add_modifier(Modifier::BOLD),
                ));
            } else if i < filled {
                let col = if i > unity_idx {
                    RolandTheme::ACCENT_AMBER
                } else {
                    RolandTheme::ACCENT_ORANGE
                };
                bar_spans.push(Span::styled(
                    "━",
                    Style::default().fg(col).bg(RolandTheme::WELL_BG),
                ));
            } else if i == unity_idx {
                bar_spans.push(Span::styled(
                    "│",
                    Style::default()
                        .fg(RolandTheme::TEXT_MUTED)
                        .bg(RolandTheme::WELL_BG),
                ));
            } else {
                bar_spans.push(Span::styled(
                    "─",
                    Style::default()
                        .fg(RolandTheme::METER_OFF)
                        .bg(RolandTheme::WELL_BG),
                ));
            }
        }
        frame.render_widget(Paragraph::new(Line::from(bar_spans)), gain_row[1]);
    }

    let (chip_color, chip_text) = if volume_percent <= 0.01 {
        (RolandTheme::METER_RED, "MUTED (0%)".to_string())
    } else if (volume_percent - 100.0).abs() < 0.5 {
        (RolandTheme::ACCENT_AMBER, "100% (+0.0 dB)".to_string())
    } else {
        let db = 20.0 * (volume_percent / 100.0).log10();
        (
            RolandTheme::TEXT_PRIMARY,
            format!("{volume_percent:.0}% ({db:+.1} dB)"),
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
            RolandTheme::key_span("0"),
            RolandTheme::label_span(" Unity"),
        ])),
        gain_row[2],
    );

    // Row 1: Audio Sink
    let sink_selected = focus == StreamControl::Sink;
    let current_sink = state.selected_sink_name.read().clone();
    let available_sinks = state.available_sinks.read().clone();
    let sink_label = match &current_sink {
        None => "System Default (Follow OS)".to_string(),
        Some(name) => available_sinks
            .iter()
            .find(|s| &s.name == name)
            .map(|s| s.description.clone())
            .unwrap_or_else(|| name.clone()),
    };

    let marker_sink = if sink_selected { "▶ " } else { "  " };
    frame.render_widget(
        Paragraph::new(Line::from(vec![
            Span::styled(
                marker_sink,
                Style::default()
                    .fg(RolandTheme::ACCENT_ORANGE)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                "AUDIO SINK:   ",
                Style::default()
                    .fg(if sink_selected {
                        RolandTheme::TEXT_PRIMARY
                    } else {
                        RolandTheme::TEXT_SECONDARY
                    })
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                sink_label,
                Style::default()
                    .fg(RolandTheme::ACCENT_CYAN)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::raw("  "),
            RolandTheme::key_span("s"),
            RolandTheme::label_span(" Cycle  "),
            RolandTheme::key_span("r"),
            RolandTheme::label_span(" Refresh"),
        ])),
        mon_rows[1],
    );

    // Row 2: PC Speakers Pass-Through
    let spk_selected = focus == StreamControl::Speakers;
    let is_unlinked = state.is_local_monitor_unlinked();
    let (spk_text, spk_color) = if is_unlinked {
        ("● MUTED (STREAM ONLY)", RolandTheme::ACCENT_AMBER)
    } else {
        ("● LIVE (PASS-THROUGH)", RolandTheme::METER_GREEN)
    };
    let marker_spk = if spk_selected { "▶ " } else { "  " };
    frame.render_widget(
        Paragraph::new(Line::from(vec![
            Span::styled(
                marker_spk,
                Style::default()
                    .fg(RolandTheme::ACCENT_ORANGE)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                "PC SPEAKERS:  ",
                Style::default()
                    .fg(if spk_selected {
                        RolandTheme::TEXT_PRIMARY
                    } else {
                        RolandTheme::TEXT_SECONDARY
                    })
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                spk_text,
                Style::default().fg(spk_color).add_modifier(Modifier::BOLD),
            ),
            Span::raw("  "),
            RolandTheme::key_span("m / Space"),
            RolandTheme::label_span(" Toggle"),
        ])),
        mon_rows[2],
    );

    // Row 3: Quick inline tips
    frame.render_widget(
        Paragraph::new(Line::from(vec![
            Span::raw("  "),
            RolandTheme::key_span("↑/↓"),
            RolandTheme::label_span(" Select   "),
            RolandTheme::key_span("←/→"),
            RolandTheme::label_span(" Adjust Gain / Sink   "),
            Span::styled(
                "(Direct SP-404 headphone monitoring? Press [m] to mute PC speakers)",
                Style::default().fg(RolandTheme::TEXT_MUTED),
            ),
        ])),
        mon_rows[3],
    );
}
