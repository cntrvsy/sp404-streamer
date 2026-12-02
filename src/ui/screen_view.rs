//! OLED Screen Studio TUI state & pure renderer (`128 × 64` 1-bit Animator).
//!
//! Renders animated GIFs, images, or built-in procedural presets on an exact
//! `64 × 16` Unicode Braille `128 × 64` simulator, provides real-time 1-bit dithering,
//! and delegates file dialogs, clipboard paste, and SD BMP writes to `UiWorker`.

use std::time::{Duration, Instant};

use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use strum::IntoEnumIterator;

use crate::oled_studio::{
    DemoPreset, DitherMode, GrayFrame, MonoFrame, OledAdjustments, OledExportTarget, dither_frame,
    generate_demo_preset,
};
use crate::sample_crate::model::SdCardInfo;
use crate::ui::app::HitAreas;
use crate::ui::theme::{Theme, sanitize_display};
use crate::ui::widgets::OledDisplayWidget;
use crate::ui::worker::UiEffect;

pub struct ScreenStudioState {
    pub source_label: String,
    pub active_preset: DemoPreset,
    pub gray_frames: Vec<GrayFrame>,
    pub mono_frames: Vec<MonoFrame>,
    pub adjustments: OledAdjustments,
    pub export_target: OledExportTarget,
    pub target_project_name: String,
    pub is_playing: bool,
    pub current_frame: usize,
    pub fps: u32,
    pub last_frame_step: Instant,
    pub amber_preview: bool,
    pub status_message: Option<(String, bool)>,
}

impl Default for ScreenStudioState {
    fn default() -> Self {
        let preset = DemoPreset::TapeReels;
        let gray_frames = generate_demo_preset(preset);
        let adjustments = OledAdjustments::default();
        let mono_frames = gray_frames
            .iter()
            .map(|g| dither_frame(g, &adjustments))
            .collect();

        Self {
            source_label: format!("Preset: {preset}"),
            active_preset: preset,
            gray_frames,
            mono_frames,
            adjustments,
            export_target: OledExportTarget::Both,
            target_project_name: "PROJECT_01".to_string(),
            is_playing: true,
            current_frame: 0,
            fps: 8,
            last_frame_step: Instant::now(),
            amber_preview: false,
            status_message: None,
        }
    }
}

impl ScreenStudioState {
    pub fn redither_all(&mut self) {
        self.mono_frames = self
            .gray_frames
            .iter()
            .map(|g| dither_frame(g, &self.adjustments))
            .collect();
        if self.current_frame >= self.mono_frames.len() {
            self.current_frame = 0;
        }
    }

    pub fn load_preset(&mut self, preset: DemoPreset) {
        self.active_preset = preset;
        self.source_label = format!("Preset: {preset}");
        self.gray_frames = generate_demo_preset(preset);
        self.current_frame = 0;
        self.redither_all();
    }

    pub fn cycle_preset(&mut self) {
        let presets: Vec<DemoPreset> = DemoPreset::iter().collect();
        let idx = presets
            .iter()
            .position(|&p| p == self.active_preset)
            .unwrap_or(0);
        let next = presets[(idx + 1) % presets.len()];
        self.load_preset(next);
    }

    pub fn apply_loaded_source(&mut self, source_label: String, gray_frames: Vec<GrayFrame>) {
        self.source_label = source_label;
        self.gray_frames = gray_frames;
        self.current_frame = 0;
        self.redither_all();
        self.status_message = Some((
            format!(
                "Loaded {} ({} frames)",
                self.source_label,
                self.mono_frames.len()
            ),
            false,
        ));
    }

    pub fn tick_animation(&mut self) {
        if self.is_playing && !self.mono_frames.is_empty() {
            let interval = Duration::from_millis((1000 / self.fps.max(1)) as u64);
            if self.last_frame_step.elapsed() >= interval {
                self.last_frame_step = Instant::now();
                self.current_frame = (self.current_frame + 1) % self.mono_frames.len();
            }
        }
    }

    pub fn sync_default_project(&mut self, detected_sd: Option<&SdCardInfo>) {
        if let Some(card) = detected_sd
            && !card.exported_projects.is_empty()
            && !card.exported_projects.contains(&self.target_project_name)
            && self.target_project_name == "PROJECT_01"
            && let Some(first_proj) = card.exported_projects.first()
        {
            self.target_project_name = first_proj.clone();
        }
    }

    pub fn step_back(&mut self) {
        if !self.mono_frames.is_empty() {
            self.is_playing = false;
            let n = self.mono_frames.len();
            self.current_frame = self.current_frame.checked_sub(1).unwrap_or(n - 1);
        }
    }

    pub fn step_forward(&mut self) {
        if !self.mono_frames.is_empty() {
            self.is_playing = false;
            self.current_frame = (self.current_frame + 1) % self.mono_frames.len();
        }
    }

    pub fn cycle_fps_up(&mut self) {
        const STEPS: &[u32] = &[4, 6, 8, 10, 12, 16];
        self.fps = STEPS.iter().copied().find(|&f| f > self.fps).unwrap_or(16);
    }

    pub fn cycle_fps_down(&mut self) {
        const STEPS: &[u32] = &[4, 6, 8, 10, 12, 16];
        self.fps = STEPS
            .iter()
            .rev()
            .copied()
            .find(|&f| f < self.fps)
            .unwrap_or(4);
    }

    pub fn cycle_dither_mode(&mut self) {
        let modes: Vec<DitherMode> = DitherMode::iter().collect();
        let idx = modes
            .iter()
            .position(|&m| m == self.adjustments.dither_mode)
            .unwrap_or(0);
        self.adjustments.dither_mode = modes[(idx + 1) % modes.len()];
        self.redither_all();
    }

    pub fn adjust_threshold(&mut self, delta: i16) {
        let next = (i16::from(self.adjustments.threshold) + delta).clamp(8, 248) as u8;
        if next != self.adjustments.threshold {
            self.adjustments.threshold = next;
            self.redither_all();
        }
    }

    pub fn adjust_contrast(&mut self, delta: f32) {
        let next = ((self.adjustments.contrast + delta) * 100.0).round() / 100.0;
        let clamped = next.clamp(-0.70, 0.90);
        if (clamped - self.adjustments.contrast).abs() > f32::EPSILON {
            self.adjustments.contrast = clamped;
            self.redither_all();
        }
    }

    pub fn cycle_export_target(&mut self) {
        let targets: Vec<OledExportTarget> = OledExportTarget::iter().collect();
        let idx = targets
            .iter()
            .position(|&t| t == self.export_target)
            .unwrap_or(0);
        self.export_target = targets[(idx + 1) % targets.len()];
    }

    pub fn step_project_slot(&mut self, delta: isize) {
        let current_num = self
            .target_project_name
            .strip_prefix("PROJECT_")
            .and_then(|s| s.parse::<isize>().ok())
            .unwrap_or(1);
        let next = (current_num - 1 + delta).rem_euclid(16) + 1;
        self.target_project_name = format!("PROJECT_{next:02}");
    }

    pub fn build_sd_sync_effect(&mut self, detected_sd: Option<&SdCardInfo>) -> Option<UiEffect> {
        let Some(sd) = detected_sd else {
            self.status_message = Some(("No SD card mounted to sync OLED pack".to_string(), true));
            return None;
        };
        if sd.is_read_only {
            self.status_message =
                Some(("SD card is read-only (check lock switch)".to_string(), true));
            return None;
        }
        Some(UiEffect::SyncOledToSd {
            frames: self.mono_frames.clone(),
            picture_dir: sd.project_picture_dir(&self.target_project_name),
            target: self.export_target,
            project_name: self.target_project_name.clone(),
        })
    }

    pub fn build_folder_export_effect(&self) -> UiEffect {
        UiEffect::ExportOledToFolder {
            frames: self.mono_frames.clone(),
            target: self.export_target,
        }
    }
}

fn render_slider_bar(value_norm: f32, width: usize) -> String {
    if width < 3 {
        return String::new();
    }
    let clamped = value_norm.clamp(0.0, 1.0);
    let pos = ((clamped * (width.saturating_sub(1)) as f32).round() as usize).min(width - 1);
    let mut s = String::with_capacity(width);
    for i in 0..width {
        if i == pos {
            s.push('●');
        } else if i < pos {
            s.push('━');
        } else {
            s.push('─');
        }
    }
    s
}

/// Pure render function for OLED Studio with Wide / Medium / Narrow responsive breakpoints.
pub fn render_screen_view(
    frame: &mut Frame,
    area: Rect,
    state: &ScreenStudioState,
    detected_sd: Option<&SdCardInfo>,
    theme: &Theme,
    hit_areas: &mut HitAreas,
) {
    hit_areas.oled_bezel = None;
    if area.width < 12 || area.height < 6 {
        return;
    }

    if area.width >= 108 {
        // Wide: Side-by-side (68 cols exact 64x16 Braille OLED + controls)
        let cols = Layout::horizontal([Constraint::Length(68), Constraint::Fill(1)]).split(area);
        let left_rows =
            Layout::vertical([Constraint::Length(18), Constraint::Fill(1)]).split(cols[0]);
        let right_rows =
            Layout::vertical([Constraint::Length(10), Constraint::Fill(1)]).split(cols[1]);

        render_oled_bezel(frame, left_rows[0], state, theme, hit_areas);
        render_transport_card(frame, left_rows[1], state, theme);
        render_dither_card(frame, right_rows[0], state, theme);
        render_sync_card(frame, right_rows[1], state, detected_sd, theme);
    } else if area.width >= 72 {
        // Medium: Stacked OLED + Transport over 2-column Dither/Sync
        let top_h = 22.min(area.height.saturating_sub(11).max(10));
        let v_split =
            Layout::vertical([Constraint::Length(top_h), Constraint::Fill(1)]).split(area);
        let top_rows =
            Layout::vertical([Constraint::Fill(1), Constraint::Length(4)]).split(v_split[0]);
        let bottom_cols =
            Layout::horizontal([Constraint::Percentage(50), Constraint::Percentage(50)])
                .split(v_split[1]);

        render_oled_bezel(frame, top_rows[0], state, theme, hit_areas);
        render_transport_card(frame, top_rows[1], state, theme);
        render_dither_card(frame, bottom_cols[0], state, theme);
        render_sync_card(frame, bottom_cols[1], state, detected_sd, theme);
    } else {
        // Narrow: Vertical stack keeping OLED + essential controls usable
        let oled_h = 10.min(area.height.saturating_sub(12).max(5));
        let v_split = Layout::vertical([
            Constraint::Length(oled_h),
            Constraint::Length(4),
            Constraint::Length(6),
            Constraint::Fill(1),
        ])
        .split(area);

        render_oled_bezel(frame, v_split[0], state, theme, hit_areas);
        render_transport_card(frame, v_split[1], state, theme);
        render_dither_card(frame, v_split[2], state, theme);
        render_sync_card(frame, v_split[3], state, detected_sd, theme);
    }
}

fn render_oled_bezel(
    frame: &mut Frame,
    area: Rect,
    state: &ScreenStudioState,
    theme: &Theme,
    hit_areas: &mut HitAreas,
) {
    hit_areas.oled_bezel = Some(area);
    if let Some(mono) = state.mono_frames.get(state.current_frame) {
        frame.render_widget(
            OledDisplayWidget::new(
                mono,
                state.amber_preview,
                state.current_frame,
                state.mono_frames.len(),
                state.is_playing,
                false,
                theme,
            ),
            area,
        );
    }
}

fn render_transport_card(frame: &mut Frame, area: Rect, state: &ScreenStudioState, theme: &Theme) {
    let block = theme.rack_block("TRANSPORT & INGEST", false);
    let inner = block.inner(area);
    frame.render_widget(block, area);

    let total = state.mono_frames.len().max(1);
    let progress = if total > 1 {
        state.current_frame as f32 / (total - 1) as f32
    } else {
        0.0
    };
    let bar_w = (inner.width as usize).saturating_sub(34).clamp(6, 24);
    let scrub_bar = render_slider_bar(progress, bar_w);

    let rows = Layout::vertical([
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Fill(1),
    ])
    .split(inner);

    let (tint_label, tint_col) = if state.amber_preview {
        ("Amber", theme.accent_alt)
    } else {
        ("White", theme.fg)
    };

    if rows[0].height > 0 {
        frame.render_widget(
            Paragraph::new(Line::from(vec![
                theme.key_span("Space"),
                theme.label_span(if state.is_playing {
                    " Pause  "
                } else {
                    " Play   "
                }),
                theme.key_span("←/→"),
                theme.label_span(" Step  "),
                Span::styled(scrub_bar, Style::default().fg(theme.accent)),
                Span::raw(" "),
                theme.key_span("[/]"),
                Span::styled(
                    format!(" {} FPS  ", state.fps),
                    Style::default().fg(theme.fg),
                ),
                theme.key_span("t"),
                Span::styled(format!(" {tint_label}"), Style::default().fg(tint_col)),
            ])),
            rows[0],
        );
    }

    if rows[1].height > 0 {
        frame.render_widget(
            Paragraph::new(Line::from(vec![
                Span::styled("SOURCE: ", Style::default().fg(theme.fg_muted)),
                Span::styled(
                    sanitize_display(&state.source_label),
                    Style::default().fg(theme.fg).add_modifier(Modifier::BOLD),
                ),
                Span::raw("   "),
                theme.key_span("o"),
                theme.label_span(" Load  "),
                theme.key_span("p"),
                theme.label_span(" Paste  "),
                theme.key_span("d"),
                theme.label_span(" Preset"),
            ])),
            rows[1],
        );
    }

    if rows[2].height > 0 {
        frame.render_widget(
            Paragraph::new(Line::from(vec![Span::styled(
                "Tip: Drop any .gif/.png/.jpg onto terminal or click OLED bezel to Play/Pause",
                Style::default().fg(theme.fg_muted),
            )])),
            rows[2],
        );
    }
}

fn render_dither_card(frame: &mut Frame, area: Rect, state: &ScreenStudioState, theme: &Theme) {
    let block = theme.rack_block("1. DITHER ENGINE", false);
    let inner = block.inner(area);
    frame.render_widget(block, area);

    let rows = Layout::vertical([
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Fill(1),
    ])
    .split(inner);

    if rows[0].height > 0 {
        frame.render_widget(
            Paragraph::new(Line::from(vec![
                Span::styled("MODE:   ", Style::default().fg(theme.fg_muted)),
                Span::styled(
                    state.adjustments.dither_mode.to_string(),
                    Style::default().fg(theme.info).add_modifier(Modifier::BOLD),
                ),
                Span::raw(" "),
                theme.key_span("m"),
            ])),
            rows[0],
        );
    }

    if rows[1].height > 0 {
        let norm = (f32::from(state.adjustments.threshold) - 8.0) / 240.0;
        let bar_w = (inner.width as usize).saturating_sub(24).clamp(6, 20);
        frame.render_widget(
            Paragraph::new(Line::from(vec![
                Span::styled("THRESH: ", Style::default().fg(theme.fg_muted)),
                Span::styled(
                    render_slider_bar(norm, bar_w),
                    Style::default().fg(theme.accent),
                ),
                Span::styled(
                    format!(" {:>3} ", state.adjustments.threshold),
                    Style::default().fg(theme.fg).add_modifier(Modifier::BOLD),
                ),
                theme.key_span("-/+"),
            ])),
            rows[1],
        );
    }

    if rows[2].height > 0 {
        let norm = (state.adjustments.contrast + 0.70) / 1.60;
        let bar_w = (inner.width as usize).saturating_sub(25).clamp(6, 20);
        frame.render_widget(
            Paragraph::new(Line::from(vec![
                Span::styled("CONTR:  ", Style::default().fg(theme.fg_muted)),
                Span::styled(
                    render_slider_bar(norm, bar_w),
                    Style::default().fg(theme.accent_alt),
                ),
                Span::styled(
                    format!(" {:+.2} ", state.adjustments.contrast),
                    Style::default().fg(theme.fg).add_modifier(Modifier::BOLD),
                ),
                theme.key_span(",/."),
            ])),
            rows[2],
        );
    }

    if rows[3].height > 0 {
        let (inv_txt, inv_col) = if state.adjustments.invert {
            ("[ON] ", theme.accent)
        } else {
            ("[OFF]", theme.fg_muted)
        };
        frame.render_widget(
            Paragraph::new(Line::from(vec![
                Span::styled("INVERT: ", Style::default().fg(theme.fg_muted)),
                Span::styled(
                    inv_txt,
                    Style::default().fg(inv_col).add_modifier(Modifier::BOLD),
                ),
                Span::raw(" "),
                theme.key_span("i"),
                theme.label_span(" Invert  "),
                theme.key_span("0"),
                theme.label_span(" Reset"),
            ])),
            rows[3],
        );
    }
}

fn render_sync_card(
    frame: &mut Frame,
    area: Rect,
    state: &ScreenStudioState,
    detected_sd: Option<&SdCardInfo>,
    theme: &Theme,
) {
    let block = theme.rack_block("2. SD PROJECT SYNC", true);
    let inner = block.inner(area);
    frame.render_widget(block, area);

    let rows = Layout::vertical([
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Fill(1),
    ])
    .split(inner);

    let (sd_badge, sd_badge_col) = if let Some(sd) = detected_sd {
        if sd.is_read_only {
            ("[LOCKED]", theme.err)
        } else if sd.exported_projects.contains(&state.target_project_name) {
            ("[ON SD]", theme.ok)
        } else {
            ("[NEW]", theme.warn)
        }
    } else {
        ("[NO SD]", theme.fg_muted)
    };

    if rows[0].height > 0 {
        frame.render_widget(
            Paragraph::new(Line::from(vec![
                Span::styled("SLOT:   ", Style::default().fg(theme.fg_muted)),
                Span::styled(
                    sanitize_display(&state.target_project_name),
                    Style::default().fg(theme.fg).add_modifier(Modifier::BOLD),
                ),
                Span::raw(" "),
                Span::styled(sd_badge, Style::default().fg(sd_badge_col)),
                Span::raw(" "),
                theme.key_span("s/S"),
            ])),
            rows[0],
        );
    }

    if rows[1].height > 0 {
        frame.render_widget(
            Paragraph::new(Line::from(vec![
                Span::styled("PACK:   ", Style::default().fg(theme.fg_muted)),
                Span::styled(
                    state.export_target.to_string(),
                    Style::default().fg(theme.info),
                ),
                Span::raw(" "),
                theme.key_span("k"),
            ])),
            rows[1],
        );
    }

    let sd_ready = detected_sd.is_some_and(|sd| !sd.is_read_only);
    if rows[2].height > 0 {
        let sync_style = if sd_ready {
            theme.active_pill_style()
        } else {
            Style::default().fg(theme.fg_muted).bg(theme.well)
        };
        frame.render_widget(
            Paragraph::new(Line::from(vec![
                Span::styled(" [w / Enter] SYNC TO SD PROJECT ", sync_style),
                Span::raw("  "),
                theme.key_span("f"),
                theme.label_span(" Folder  "),
                theme.key_span("g"),
                theme.label_span(" Steps"),
            ])),
            rows[2],
        );
    }

    if rows[3].height > 0
        && let Some((ref msg, is_err)) = state.status_message
    {
        frame.render_widget(
            Paragraph::new(Line::from(Span::styled(
                sanitize_display(msg),
                Style::default().fg(if is_err { theme.err } else { theme.ok }),
            ))),
            rows[3],
        );
    }
}
