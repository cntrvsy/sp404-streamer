//! Native TUI Stream HUD view: Stereo VU Console & Uniform `j/k` + `h/l` Routing List.

use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{List, ListItem, ListState, Paragraph};

use crate::audio::state::SharedAudioState;
use crate::ui::app::HitAreas;
use crate::ui::theme::{Theme, truncate_display};
use crate::ui::widgets::{VuMeterWidget, VuScaleWidget};

/// Interactive parameter rows in the Monitor Routing list.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum StreamItem {
    #[default]
    Gain,
    Sink,
    Speakers,
    ResetClip,
}

impl StreamItem {
    pub const fn next(self) -> Self {
        match self {
            Self::Gain => Self::Sink,
            Self::Sink => Self::Speakers,
            Self::Speakers => Self::ResetClip,
            Self::ResetClip => Self::Gain,
        }
    }

    pub const fn prev(self) -> Self {
        match self {
            Self::Gain => Self::ResetClip,
            Self::Sink => Self::Gain,
            Self::Speakers => Self::Sink,
            Self::ResetClip => Self::Speakers,
        }
    }

    pub const fn index(self) -> usize {
        match self {
            Self::Gain => 0,
            Self::Sink => 1,
            Self::Speakers => 2,
            Self::ResetClip => 3,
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
    focus: StreamItem,
    theme: &Theme,
    hit_areas: &mut HitAreas,
) {
    hit_areas.gain_bar = None;
    if area.width < 12 || area.height < 6 {
        return;
    }

    // Adaptive layout: side-by-side on short-wide strips, vertical stack otherwise
    if area.height < 14 && area.width >= 60 {
        let cols = Layout::horizontal([Constraint::Percentage(54), Constraint::Percentage(46)])
            .split(area);
        render_vu_console(frame, cols[0], state, metrics, theme);
        render_routing_list(frame, cols[1], state, metrics, focus, theme, hit_areas);
    } else {
        let list_h = 7.min(area.height.saturating_sub(4).max(4));
        let chunks =
            Layout::vertical([Constraint::Fill(1), Constraint::Length(list_h)]).split(area);
        render_vu_console(frame, chunks[0], state, metrics, theme);
        render_routing_list(frame, chunks[1], state, metrics, focus, theme, hit_areas);
    }
}

fn render_vu_console(
    frame: &mut Frame,
    area: Rect,
    state: &SharedAudioState,
    metrics: &StreamMetrics,
    theme: &Theme,
) {
    let is_connected = state.is_connected();
    let block = theme.pane_block("STREAM TELEMETRY", false);
    let inner = block.inner(area);
    frame.render_widget(block, area);

    let rows = Layout::vertical([
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Fill(1),
    ])
    .split(inner);

    let peak_max = metrics.cur_l.max(metrics.cur_r);
    let (peak_str, peak_color) = if !is_connected {
        ("USB DISCONNECTED".to_string(), theme.fg_muted)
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

    if rows[0].height > 0 {
        frame.render_widget(
            Paragraph::new(Line::from(vec![
                Span::styled("Peak      ", Style::default().fg(theme.fg_muted)),
                Span::styled(
                    peak_str,
                    Style::default().fg(peak_color).add_modifier(Modifier::BOLD),
                ),
            ])),
            rows[0],
        );
    }

    if rows[1].height > 0 {
        frame.render_widget(
            VuMeterWidget::new(
                "L",
                metrics.cur_l,
                metrics.peak_hold_l,
                metrics.is_clipped_l,
                is_connected,
                theme,
            ),
            rows[1],
        );
    }
    if rows[2].height > 0 {
        frame.render_widget(
            VuMeterWidget::new(
                "R",
                metrics.cur_r,
                metrics.peak_hold_r,
                metrics.is_clipped_r,
                is_connected,
                theme,
            ),
            rows[2],
        );
    }
    if rows[3].height > 0 {
        frame.render_widget(VuScaleWidget::new(theme), rows[3]);
    }

    if rows[4].height > 0 {
        let max_dev_w = inner.width.saturating_sub(11).max(10) as usize;
        let device_desc = truncate_display(&state.device_name.read(), max_dev_w);
        frame.render_widget(
            Paragraph::new(Line::from(vec![
                Span::styled("Device    ", Style::default().fg(theme.fg_muted)),
                Span::styled(
                    device_desc,
                    Style::default().fg(theme.fg).add_modifier(Modifier::BOLD),
                ),
            ])),
            rows[4],
        );
    }

    if rows[5].height > 0 {
        let (pw_text, pw_color) = if is_connected {
            ("● 48kHz Stereo Float32 -> Discord / OBS", theme.ok)
        } else {
            ("○ Waiting for SP-404MKII USB audio", theme.fg_muted)
        };
        frame.render_widget(
            Paragraph::new(Line::from(vec![
                Span::styled("PipeWire  ", Style::default().fg(theme.fg_muted)),
                Span::styled(pw_text, Style::default().fg(pw_color)),
            ])),
            rows[5],
        );
    }
}

fn render_routing_list(
    frame: &mut Frame,
    area: Rect,
    state: &SharedAudioState,
    metrics: &StreamMetrics,
    focus: StreamItem,
    theme: &Theme,
    hit_areas: &mut HitAreas,
) {
    let block = theme.pane_block("MONITOR ROUTING", true);
    let inner = block.inner(area);
    frame.render_widget(block, area);

    if inner.width < 10 || inner.height == 0 {
        return;
    }

    // Track gain bar hit area directly over Row 0 value region
    let label_col_w = 12u16;
    if inner.width > label_col_w + 4 {
        hit_areas.gain_bar = Some(Rect {
            x: inner.x + label_col_w,
            y: inner.y,
            width: inner.width.saturating_sub(label_col_w + 15).max(4),
            height: 1,
        });
    }

    let bar_w = (inner.width as usize).saturating_sub(30).clamp(6, 22);
    let ratio = (metrics.volume_percent / 150.0).clamp(0.0, 1.0);
    let filled = ((ratio * (bar_w as f32)).round() as usize).min(bar_w);
    let mut bar_str = String::with_capacity(bar_w);
    for i in 0..bar_w {
        if i == filled.saturating_sub(1) && filled > 0 {
            bar_str.push('●');
        } else if i < filled {
            bar_str.push('━');
        } else {
            bar_str.push('─');
        }
    }

    let gain_val = if metrics.volume_percent <= 0.01 {
        "MUTED".to_string()
    } else if (metrics.volume_percent - 100.0).abs() < 0.5 {
        "100% (0dB)".to_string()
    } else {
        let db = 20.0 * (metrics.volume_percent / 100.0).log10();
        format!("{:.0}% ({db:+.1}dB)", metrics.volume_percent)
    };

    let current_sink = state.selected_sink_name.read().clone();
    let available_sinks = state.available_sinks.read().clone();
    let max_sink_w = inner.width.saturating_sub(14).max(10) as usize;
    let sink_label = truncate_display(
        &match &current_sink {
            None => "System Default".to_string(),
            Some(name) => available_sinks
                .iter()
                .find(|s| &s.name == name)
                .map(|s| s.description.clone())
                .unwrap_or_else(|| name.clone()),
        },
        max_sink_w,
    );

    let is_unlinked = state.is_local_monitor_unlinked();
    let (spk_text, spk_col) = if is_unlinked {
        ("○ Muted (Stream Only)", theme.warn)
    } else {
        ("● Live (Pass-Through)", theme.ok)
    };

    let any_clip = metrics.is_clipped_l || metrics.is_clipped_r;
    let (clip_text, clip_col) = if any_clip {
        ("● CLIPPING (Enter to clear)", theme.err)
    } else {
        ("○ Clean", theme.fg_muted)
    };

    let row_item =
        |item: StreamItem, label: &str, spans: Vec<Span<'static>>| -> ListItem<'static> {
            let sel = focus == item;
            let prefix = if sel { "▸ " } else { "  " };
            let mut all = vec![
                Span::styled(
                    prefix,
                    Style::default()
                        .fg(theme.accent)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::styled(
                    format!("{label:<10}"),
                    Style::default().fg(if sel { theme.fg } else { theme.fg_secondary }),
                ),
            ];
            all.extend(spans);
            ListItem::new(Line::from(all))
        };

    let items = vec![
        row_item(
            StreamItem::Gain,
            "Gain",
            vec![
                Span::styled(bar_str, Style::default().fg(theme.accent)),
                Span::styled(format!(" {gain_val}"), Style::default().fg(theme.fg)),
            ],
        ),
        row_item(
            StreamItem::Sink,
            "Output",
            vec![Span::styled(sink_label, Style::default().fg(theme.info))],
        ),
        row_item(
            StreamItem::Speakers,
            "Speakers",
            vec![Span::styled(
                spk_text.to_string(),
                Style::default().fg(spk_col),
            )],
        ),
        row_item(
            StreamItem::ResetClip,
            "Clip LED",
            vec![Span::styled(
                clip_text.to_string(),
                Style::default().fg(clip_col),
            )],
        ),
    ];

    let mut list_state = ListState::default();
    list_state.select(Some(focus.index()));
    let list = List::new(items).highlight_style(theme.selected_row_style(true));
    frame.render_stateful_widget(list, inner, &mut list_state);
}
