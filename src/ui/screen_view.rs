//! Native TUI OLED Studio view (`128 × 64` 1-bit Startup & Screensaver Animator).
//!
//! Combines an aspect-preserving Braille OLED display with one unified `j/k` + `h/l`
//! parameter list across Wide, Short-Wide, and Narrow terminal geometries.

use std::time::{Duration, Instant};

use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{List, ListItem, ListState};
use strum::IntoEnumIterator;

use crate::oled_studio::{
    DemoPreset, DitherMode, GrayFrame, MonoFrame, OledAdjustments, OledExportTarget, dither_frame,
    generate_demo_preset,
};
use crate::sample_crate::model::SdCardInfo;
use crate::ui::app::HitAreas;
use crate::ui::theme::{Theme, truncate_display};
use crate::ui::widgets::OledDisplayWidget;
use crate::ui::worker::UiEffect;

/// Unified interactive parameter rows for OLED Studio (`j/k` move, `h/l` adjust, `Enter` run).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum OledParam {
    #[default]
    Source,
    Playback,
    Fps,
    Tint,
    DitherMode,
    Threshold,
    Contrast,
    Invert,
    ProjectSlot,
    ExportPack,
    SyncToSd,
    ExportFolder,
}

impl OledParam {
    pub const fn next(self) -> Self {
        match self {
            Self::Source => Self::Playback,
            Self::Playback => Self::Fps,
            Self::Fps => Self::Tint,
            Self::Tint => Self::DitherMode,
            Self::DitherMode => Self::Threshold,
            Self::Threshold => Self::Contrast,
            Self::Contrast => Self::Invert,
            Self::Invert => Self::ProjectSlot,
            Self::ProjectSlot => Self::ExportPack,
            Self::ExportPack => Self::SyncToSd,
            Self::SyncToSd => Self::ExportFolder,
            Self::ExportFolder => Self::Source,
        }
    }

    pub const fn prev(self) -> Self {
        match self {
            Self::Source => Self::ExportFolder,
            Self::Playback => Self::Source,
            Self::Fps => Self::Playback,
            Self::Tint => Self::Fps,
            Self::DitherMode => Self::Tint,
            Self::Threshold => Self::DitherMode,
            Self::Contrast => Self::Threshold,
            Self::Invert => Self::Contrast,
            Self::ProjectSlot => Self::Invert,
            Self::ExportPack => Self::ProjectSlot,
            Self::SyncToSd => Self::ExportPack,
            Self::ExportFolder => Self::SyncToSd,
        }
    }

    pub const fn index(self) -> usize {
        match self {
            Self::Source => 0,
            Self::Playback => 1,
            Self::Fps => 2,
            Self::Tint => 3,
            Self::DitherMode => 4,
            Self::Threshold => 5,
            Self::Contrast => 6,
            Self::Invert => 7,
            Self::ProjectSlot => 8,
            Self::ExportPack => 9,
            Self::SyncToSd => 10,
            Self::ExportFolder => 11,
        }
    }
}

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
    pub selected_param: OledParam,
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
            selected_param: OledParam::Source,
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

    pub fn cycle_preset(&mut self, forward: bool) {
        let presets: Vec<DemoPreset> = DemoPreset::iter().collect();
        let idx = presets
            .iter()
            .position(|&p| p == self.active_preset)
            .unwrap_or(0);
        let next = if forward {
            (idx + 1) % presets.len()
        } else {
            idx.checked_sub(1).unwrap_or(presets.len() - 1)
        };
        self.load_preset(presets[next]);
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

    pub fn cycle_dither_mode(&mut self, forward: bool) {
        let modes: Vec<DitherMode> = DitherMode::iter().collect();
        let idx = modes
            .iter()
            .position(|&m| m == self.adjustments.dither_mode)
            .unwrap_or(0);
        let next = if forward {
            (idx + 1) % modes.len()
        } else {
            idx.checked_sub(1).unwrap_or(modes.len() - 1)
        };
        self.adjustments.dither_mode = modes[next];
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

    pub fn cycle_export_target(&mut self, forward: bool) {
        let targets: Vec<OledExportTarget> = OledExportTarget::iter().collect();
        let idx = targets
            .iter()
            .position(|&t| t == self.export_target)
            .unwrap_or(0);
        let next = if forward {
            (idx + 1) % targets.len()
        } else {
            idx.checked_sub(1).unwrap_or(targets.len() - 1)
        };
        self.export_target = targets[next];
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

/// Pure responsive render function for OLED Studio across Wide, Short-Wide, and Narrow viewports.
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

    if area.width >= 96 && area.height >= 20 {
        // Wide: exact 64×16 Braille OLED box (66 cols = 64 + 2 borders) + Controls list
        let cols = Layout::horizontal([Constraint::Length(66), Constraint::Fill(1)]).split(area);
        render_oled_bezel(frame, cols[0], state, theme, hit_areas);
        render_controls_list(frame, cols[1], state, detected_sd, theme);
    } else if area.width >= 74 && area.height < 20 {
        // Short-Wide strip: 52% aspect-scaled OLED | 48% Controls list
        let cols = Layout::horizontal([Constraint::Percentage(52), Constraint::Percentage(48)])
            .split(area);
        render_oled_bezel(frame, cols[0], state, theme, hit_areas);
        render_controls_list(frame, cols[1], state, detected_sd, theme);
    } else {
        // Narrow / Tall: aspect-scaled OLED stacked over scrollable Controls list
        let target_rows = ((area.width.saturating_sub(2) / 4).clamp(4, 16) + 2)
            .min(area.height.saturating_sub(6).max(4));
        let v_split =
            Layout::vertical([Constraint::Length(target_rows), Constraint::Fill(1)]).split(area);
        render_oled_bezel(frame, v_split[0], state, theme, hit_areas);
        render_controls_list(frame, v_split[1], state, detected_sd, theme);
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
                theme,
            )
            .playback(state.fps, state.is_playing),
            area,
        );
    }
}

fn render_controls_list(
    frame: &mut Frame,
    area: Rect,
    state: &ScreenStudioState,
    detected_sd: Option<&SdCardInfo>,
    theme: &Theme,
) {
    let block = theme.pane_block("CONTROLS", true);
    let inner = block.inner(area);
    frame.render_widget(block, area);

    if inner.width < 12 || inner.height == 0 {
        return;
    }

    let val_w = inner.width.saturating_sub(15).max(8) as usize;
    let bar_w = val_w.saturating_sub(8).clamp(5, 14);

    let thresh_norm = (f32::from(state.adjustments.threshold) - 8.0) / 240.0;
    let contr_norm = (state.adjustments.contrast + 0.70) / 1.60;

    let sd_ready = detected_sd.is_some_and(|sd| !sd.is_read_only);
    let slot_badge = match detected_sd {
        Some(sd) if sd.is_read_only => "read-only",
        Some(sd) if sd.exported_projects.contains(&state.target_project_name) => "on SD",
        Some(_) => "new",
        None => "no SD",
    };

    let dither_name = match state.adjustments.dither_mode {
        DitherMode::FloydSteinberg => "Floyd-Steinberg",
        DitherMode::Bayer4x4 => "Bayer 4×4",
        DitherMode::Threshold => "Threshold",
    };
    let pack_name = match state.export_target {
        OledExportTarget::Both => "All 18 BMPs",
        OledExportTarget::ScreensaverOnly => "16 Screensaver",
        OledExportTarget::StartupOnly => "2 Startup",
    };

    let row = |param: OledParam, label: &str, value: String, color| -> ListItem<'static> {
        let sel = state.selected_param == param;
        let prefix = if sel { "▸ " } else { "  " };
        ListItem::new(Line::from(vec![
            Span::styled(
                prefix,
                Style::default()
                    .fg(theme.accent)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                format!("{label:<11}"),
                Style::default().fg(if sel { theme.fg } else { theme.fg_secondary }),
            ),
            Span::styled(truncate_display(&value, val_w), Style::default().fg(color)),
        ]))
    };

    let items = vec![
        row(
            OledParam::Source,
            "Source",
            state.source_label.clone(),
            theme.fg,
        ),
        row(
            OledParam::Playback,
            "Playback",
            if state.is_playing {
                format!(
                    "▶ Playing ({}/{})",
                    state.current_frame + 1,
                    state.mono_frames.len()
                )
            } else {
                format!(
                    "⏸ Paused ({}/{})",
                    state.current_frame + 1,
                    state.mono_frames.len()
                )
            },
            if state.is_playing {
                theme.ok
            } else {
                theme.warn
            },
        ),
        row(
            OledParam::Fps,
            "Speed",
            format!("{} fps", state.fps),
            theme.fg,
        ),
        row(
            OledParam::Tint,
            "Tint",
            if state.amber_preview {
                "Amber"
            } else {
                "White"
            }
            .to_string(),
            if state.amber_preview {
                theme.accent_alt
            } else {
                theme.fg
            },
        ),
        row(
            OledParam::DitherMode,
            "Dither",
            dither_name.to_string(),
            theme.info,
        ),
        row(
            OledParam::Threshold,
            "Threshold",
            format!(
                "{} {}",
                render_slider_bar(thresh_norm, bar_w),
                state.adjustments.threshold
            ),
            theme.accent,
        ),
        row(
            OledParam::Contrast,
            "Contrast",
            format!(
                "{} {:+.2}",
                render_slider_bar(contr_norm, bar_w),
                state.adjustments.contrast
            ),
            theme.accent_alt,
        ),
        row(
            OledParam::Invert,
            "Invert",
            if state.adjustments.invert {
                "On"
            } else {
                "Off"
            }
            .to_string(),
            if state.adjustments.invert {
                theme.accent
            } else {
                theme.fg_muted
            },
        ),
        row(
            OledParam::ProjectSlot,
            "Project",
            format!("{} ({slot_badge})", state.target_project_name),
            if sd_ready { theme.ok } else { theme.fg_muted },
        ),
        row(
            OledParam::ExportPack,
            "Pack",
            pack_name.to_string(),
            theme.info,
        ),
        row(
            OledParam::SyncToSd,
            "Sync SD",
            if sd_ready {
                "Enter to write BMPs".to_string()
            } else {
                "Mount or browse SD (B)".to_string()
            },
            if sd_ready {
                theme.accent
            } else {
                theme.fg_muted
            },
        ),
        row(
            OledParam::ExportFolder,
            "Export Dir",
            "Enter to choose folder".to_string(),
            theme.fg_secondary,
        ),
    ];

    let mut list_state = ListState::default();
    list_state.select(Some(state.selected_param.index()));
    let list = List::new(items).highlight_style(theme.selected_row_style(true));
    frame.render_stateful_widget(list, inner, &mut list_state);
}
