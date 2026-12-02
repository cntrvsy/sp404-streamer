//! OLED Screen Studio TUI view (`128 × 64` 1-bit Startup & Screensaver Animator).
//!
//! Renders animated GIFs, images, or built-in procedural presets on an exact
//! `64 × 16` Unicode Braille `128 × 64` simulator, provides real-time 1-bit dithering,
//! and writes hardware-compliant BMP packs directly to `EXPORT/PROJECT/PROJECT_XX/PICTURE/`.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Clear, Paragraph, Wrap};
use strum::IntoEnumIterator;

use crate::oled_studio::{
    DemoPreset, DitherMode, GrayFrame, MAX_SCREENSAVER_FRAMES, MonoFrame, OledAdjustments,
    OledExportTarget, dither_frame, export_oled_pack_to_dir, generate_demo_preset,
    image_to_gray_frame, load_frames_from_path,
};
use crate::sample_crate::model::SdCardInfo;
use crate::ui::app::HitAreas;
use crate::ui::theme::RolandTheme;
use crate::ui::widgets::OledDisplayWidget;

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
    pub show_hardware_guide: bool,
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
            show_hardware_guide: false,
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

    pub fn load_file(&mut self, path: &Path) {
        match load_frames_from_path(path) {
            Ok(frames) => {
                let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("image");
                self.source_label = name.to_string();
                self.gray_frames = frames;
                self.current_frame = 0;
                self.redither_all();
                self.status_message = Some((
                    format!("Loaded {} ({} frames)", name, self.mono_frames.len()),
                    false,
                ));
            }
            Err(e) => {
                self.status_message = Some((format!("Failed to decode image: {e}"), true));
            }
        }
    }

    pub fn open_load_image_dialog(&mut self) {
        if let Some(path) = rfd::FileDialog::new()
            .set_title("Load Image or Animated GIF for SP-404MKII OLED")
            .add_filter(
                "Animations & Images",
                &["gif", "png", "jpg", "jpeg", "webp", "bmp"],
            )
            .pick_file()
        {
            self.load_file(&path);
        }
    }

    pub fn paste_from_clipboard(&mut self) {
        let Ok(mut clipboard) = arboard::Clipboard::new() else {
            self.status_message = Some(("Clipboard unavailable on this session".to_string(), true));
            return;
        };

        // 1. Try raw RGBA image data from clipboard
        if let Ok(img_data) = clipboard.get_image()
            && let Some(rgba) = image::RgbaImage::from_raw(
                img_data.width as u32,
                img_data.height as u32,
                img_data.bytes.into_owned(),
            )
        {
            let dyn_img = image::DynamicImage::ImageRgba8(rgba);
            let frame = image_to_gray_frame(&dyn_img);
            self.gray_frames = vec![frame; MAX_SCREENSAVER_FRAMES];
            self.source_label = "Clipboard Image".to_string();
            self.current_frame = 0;
            self.redither_all();
            self.status_message = Some(("Loaded image from clipboard (128×64)".to_string(), false));
            return;
        }

        // 2. Try file path text from clipboard
        if let Ok(text) = clipboard.get_text() {
            let trimmed = text.trim().trim_start_matches("file://");
            let path = PathBuf::from(trimmed);
            if path.is_file() {
                self.load_file(&path);
                return;
            }
        }

        self.status_message = Some((
            "No image or valid file path found in clipboard".to_string(),
            true,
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
        let next = STEPS.iter().copied().find(|&f| f > self.fps).unwrap_or(16);
        self.fps = next;
    }

    pub fn cycle_fps_down(&mut self) {
        const STEPS: &[u32] = &[4, 6, 8, 10, 12, 16];
        let prev = STEPS
            .iter()
            .rev()
            .copied()
            .find(|&f| f < self.fps)
            .unwrap_or(4);
        self.fps = prev;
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

    pub fn sync_to_sd(&mut self, detected_sd: Option<&SdCardInfo>) {
        let Some(sd) = detected_sd else {
            self.status_message = Some(("No SD card mounted to sync OLED pack".to_string(), true));
            return;
        };
        if sd.is_read_only {
            self.status_message =
                Some(("SD card is read-only (check lock switch)".to_string(), true));
            return;
        }
        let picture_dir = sd.project_picture_dir(&self.target_project_name);
        match export_oled_pack_to_dir(&self.mono_frames, &picture_dir, self.export_target) {
            Ok(files) => {
                self.status_message = Some((
                    format!(
                        "Synced {} BMPs to {}/PICTURE/ (Re-import project on SP-404)",
                        files.len(),
                        self.target_project_name
                    ),
                    false,
                ));
                self.show_hardware_guide = true;
            }
            Err(e) => {
                self.status_message = Some((format!("SD Sync error: {e}"), true));
            }
        }
    }

    pub fn open_export_folder_dialog(&mut self) {
        if let Some(folder) = rfd::FileDialog::new()
            .set_title("Export SP-404MKII 1-Bit BMP Pack to Folder")
            .pick_folder()
        {
            match export_oled_pack_to_dir(&self.mono_frames, &folder, self.export_target) {
                Ok(files) => {
                    self.status_message = Some((
                        format!("Exported {} BMPs to {}", files.len(), folder.display()),
                        false,
                    ));
                }
                Err(e) => {
                    self.status_message = Some((format!("Export error: {e}"), true));
                }
            }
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

pub fn render_screen_view(
    frame: &mut Frame,
    area: Rect,
    state: &ScreenStudioState,
    detected_sd: Option<&SdCardInfo>,
    hit_areas: &mut HitAreas,
) {
    hit_areas.oled_bezel = None;

    if area.width >= 108 {
        let cols = Layout::horizontal([Constraint::Length(68), Constraint::Fill(1)]).split(area);
        let left_rows =
            Layout::vertical([Constraint::Length(18), Constraint::Fill(1)]).split(cols[0]);
        let right_rows =
            Layout::vertical([Constraint::Length(10), Constraint::Fill(1)]).split(cols[1]);

        render_oled_bezel(frame, left_rows[0], state, hit_areas);
        render_transport_card(frame, left_rows[1], state);
        render_dither_card(frame, right_rows[0], state);
        render_sync_card(frame, right_rows[1], state, detected_sd);
    } else {
        let top_h = 22.min(area.height.saturating_sub(11).max(10));
        let v_split =
            Layout::vertical([Constraint::Length(top_h), Constraint::Fill(1)]).split(area);
        let top_rows =
            Layout::vertical([Constraint::Fill(1), Constraint::Length(4)]).split(v_split[0]);
        let bottom_cols =
            Layout::horizontal([Constraint::Percentage(50), Constraint::Percentage(50)])
                .split(v_split[1]);

        render_oled_bezel(frame, top_rows[0], state, hit_areas);
        render_transport_card(frame, top_rows[1], state);
        render_dither_card(frame, bottom_cols[0], state);
        render_sync_card(frame, bottom_cols[1], state, detected_sd);
    }

    if state.show_hardware_guide {
        render_hardware_guide_modal(frame, area);
    }
}

fn render_oled_bezel(
    frame: &mut Frame,
    area: Rect,
    state: &ScreenStudioState,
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
            ),
            area,
        );
    }
}

fn render_transport_card(frame: &mut Frame, area: Rect, state: &ScreenStudioState) {
    let block = RolandTheme::rack_block("TRANSPORT & INGEST", false);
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
        ("Amber", RolandTheme::ACCENT_AMBER)
    } else {
        ("White", RolandTheme::TEXT_PRIMARY)
    };

    if rows[0].height > 0 {
        frame.render_widget(
            Paragraph::new(Line::from(vec![
                RolandTheme::key_span("Space"),
                RolandTheme::label_span(if state.is_playing {
                    " Pause  "
                } else {
                    " Play   "
                }),
                RolandTheme::key_span("←/→"),
                RolandTheme::label_span(" Step  "),
                Span::styled(scrub_bar, Style::default().fg(RolandTheme::ACCENT_ORANGE)),
                Span::raw(" "),
                RolandTheme::key_span("[/]"),
                Span::styled(
                    format!(" {} FPS  ", state.fps),
                    Style::default().fg(RolandTheme::TEXT_PRIMARY),
                ),
                RolandTheme::key_span("t"),
                Span::styled(format!(" {tint_label}"), Style::default().fg(tint_col)),
            ])),
            rows[0],
        );
    }

    if rows[1].height > 0 {
        frame.render_widget(
            Paragraph::new(Line::from(vec![
                Span::styled("SOURCE: ", Style::default().fg(RolandTheme::TEXT_MUTED)),
                Span::styled(
                    &state.source_label,
                    Style::default()
                        .fg(RolandTheme::TEXT_PRIMARY)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::raw("   "),
                RolandTheme::key_span("o"),
                RolandTheme::label_span(" Load  "),
                RolandTheme::key_span("p"),
                RolandTheme::label_span(" Paste  "),
                RolandTheme::key_span("d"),
                RolandTheme::label_span(" Preset"),
            ])),
            rows[1],
        );
    }

    if rows[2].height > 0 {
        frame.render_widget(
            Paragraph::new(Line::from(vec![Span::styled(
                "Tip: Drop any .gif/.png/.jpg onto terminal or click OLED bezel to Play/Pause",
                Style::default().fg(RolandTheme::TEXT_MUTED),
            )])),
            rows[2],
        );
    }
}

fn render_dither_card(frame: &mut Frame, area: Rect, state: &ScreenStudioState) {
    let block = RolandTheme::rack_block("1. DITHER ENGINE", false);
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
                Span::styled("MODE:   ", Style::default().fg(RolandTheme::TEXT_MUTED)),
                Span::styled(
                    state.adjustments.dither_mode.to_string(),
                    Style::default()
                        .fg(RolandTheme::ACCENT_CYAN)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::raw(" "),
                RolandTheme::key_span("m"),
            ])),
            rows[0],
        );
    }

    if rows[1].height > 0 {
        let norm = (f32::from(state.adjustments.threshold) - 8.0) / 240.0;
        let bar_w = (inner.width as usize).saturating_sub(24).clamp(6, 20);
        frame.render_widget(
            Paragraph::new(Line::from(vec![
                Span::styled("THRESH: ", Style::default().fg(RolandTheme::TEXT_MUTED)),
                Span::styled(
                    render_slider_bar(norm, bar_w),
                    Style::default().fg(RolandTheme::ACCENT_ORANGE),
                ),
                Span::styled(
                    format!(" {:>3} ", state.adjustments.threshold),
                    Style::default()
                        .fg(RolandTheme::TEXT_PRIMARY)
                        .add_modifier(Modifier::BOLD),
                ),
                RolandTheme::key_span("-/+"),
            ])),
            rows[1],
        );
    }

    if rows[2].height > 0 {
        let norm = (state.adjustments.contrast + 0.70) / 1.60;
        let bar_w = (inner.width as usize).saturating_sub(25).clamp(6, 20);
        frame.render_widget(
            Paragraph::new(Line::from(vec![
                Span::styled("CONTR:  ", Style::default().fg(RolandTheme::TEXT_MUTED)),
                Span::styled(
                    render_slider_bar(norm, bar_w),
                    Style::default().fg(RolandTheme::ACCENT_AMBER),
                ),
                Span::styled(
                    format!(" {:+.2} ", state.adjustments.contrast),
                    Style::default()
                        .fg(RolandTheme::TEXT_PRIMARY)
                        .add_modifier(Modifier::BOLD),
                ),
                RolandTheme::key_span(",/."),
            ])),
            rows[2],
        );
    }

    if rows[3].height > 0 {
        let (inv_txt, inv_col) = if state.adjustments.invert {
            ("[ON] ", RolandTheme::ACCENT_ORANGE)
        } else {
            ("[OFF]", RolandTheme::TEXT_MUTED)
        };
        frame.render_widget(
            Paragraph::new(Line::from(vec![
                Span::styled("INVERT: ", Style::default().fg(RolandTheme::TEXT_MUTED)),
                Span::styled(
                    inv_txt,
                    Style::default().fg(inv_col).add_modifier(Modifier::BOLD),
                ),
                Span::raw(" "),
                RolandTheme::key_span("i"),
                RolandTheme::label_span(" Invert  "),
                RolandTheme::key_span("0"),
                RolandTheme::label_span(" Reset"),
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
) {
    let block = RolandTheme::rack_block("2. SD PROJECT SYNC", true);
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
            ("[LOCKED]", RolandTheme::METER_RED)
        } else if sd.exported_projects.contains(&state.target_project_name) {
            ("[ON SD]", RolandTheme::METER_GREEN)
        } else {
            ("[NEW]", RolandTheme::ACCENT_AMBER)
        }
    } else {
        ("[NO SD]", RolandTheme::TEXT_MUTED)
    };

    if rows[0].height > 0 {
        frame.render_widget(
            Paragraph::new(Line::from(vec![
                Span::styled("SLOT:   ", Style::default().fg(RolandTheme::TEXT_MUTED)),
                Span::styled(
                    &state.target_project_name,
                    Style::default()
                        .fg(RolandTheme::TEXT_PRIMARY)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::raw(" "),
                Span::styled(sd_badge, Style::default().fg(sd_badge_col)),
                Span::raw(" "),
                RolandTheme::key_span("s/S"),
            ])),
            rows[0],
        );
    }

    if rows[1].height > 0 {
        frame.render_widget(
            Paragraph::new(Line::from(vec![
                Span::styled("PACK:   ", Style::default().fg(RolandTheme::TEXT_MUTED)),
                Span::styled(
                    state.export_target.to_string(),
                    Style::default().fg(RolandTheme::ACCENT_CYAN),
                ),
                Span::raw(" "),
                RolandTheme::key_span("k"),
            ])),
            rows[1],
        );
    }

    let sd_ready = detected_sd.is_some_and(|sd| !sd.is_read_only);
    if rows[2].height > 0 {
        let sync_style = if sd_ready {
            Style::default()
                .fg(RolandTheme::TEXT_ON_ACCENT)
                .bg(RolandTheme::ACCENT_ORANGE)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default()
                .fg(RolandTheme::TEXT_MUTED)
                .bg(RolandTheme::WELL_BG)
        };
        frame.render_widget(
            Paragraph::new(Line::from(vec![
                Span::styled(" [w / Enter] SYNC TO SD PROJECT ", sync_style),
                Span::raw("  "),
                RolandTheme::key_span("f"),
                RolandTheme::label_span(" Folder  "),
                RolandTheme::key_span("g"),
                RolandTheme::label_span(" Steps"),
            ])),
            rows[2],
        );
    }

    if rows[3].height > 0
        && let Some((ref msg, is_err)) = state.status_message
    {
        frame.render_widget(
            Paragraph::new(Line::from(Span::styled(
                msg,
                Style::default().fg(if is_err {
                    RolandTheme::METER_RED
                } else {
                    RolandTheme::METER_GREEN
                }),
            ))),
            rows[3],
        );
    }
}

fn render_hardware_guide_modal(frame: &mut Frame, area: Rect) {
    let w = 68.min(area.width.saturating_sub(4)).max(24);
    let h = 9.min(area.height.saturating_sub(2)).max(6);
    let popup = Rect {
        x: area.x + (area.width.saturating_sub(w)) / 2,
        y: area.y + (area.height.saturating_sub(h)) / 2,
        width: w,
        height: h,
    };

    frame.render_widget(Clear, popup);
    let block = RolandTheme::rack_block("SP-404MKII HARDWARE IMPORT STEPS", true);
    let inner = block.inner(popup);
    frame.render_widget(block, popup);

    let text = vec![
        Line::from(vec![
            Span::styled(
                "1. ",
                Style::default()
                    .fg(RolandTheme::ACCENT_AMBER)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::raw("On SP-404MKII: SHIFT + PAD 14 -> EXPORT -> PROJECT to SD card."),
        ]),
        Line::from(vec![
            Span::styled(
                "2. ",
                Style::default()
                    .fg(RolandTheme::ACCENT_AMBER)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::raw("Press [w / Enter] in OLED Studio to write 1-bit BMPs into PICTURE/."),
        ]),
        Line::from(vec![
            Span::styled(
                "3. ",
                Style::default()
                    .fg(RolandTheme::ACCENT_AMBER)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::raw("On SP-404MKII: SHIFT + PAD 13 (UTILITY) -> SYSTEM -> Screen Saver: Custom."),
        ]),
        Line::from(vec![
            Span::styled(
                "4. ",
                Style::default()
                    .fg(RolandTheme::ACCENT_AMBER)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::raw("Then SHIFT + PAD 14 -> IMPORT -> PROJECT to load your animation."),
        ]),
        Line::from(""),
        Line::from(vec![
            RolandTheme::key_span("g / Esc"),
            RolandTheme::label_span(" Close steps guide"),
        ]),
    ];

    frame.render_widget(Paragraph::new(text).wrap(Wrap { trim: true }), inner);
}
