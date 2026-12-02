//! Sample Crate TUI view for fast auditioning, waveform chopping, conforming, and SD sync.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use parking_lot::{Mutex, RwLock};
use ratatui::Frame;
use ratatui::layout::{Alignment, Constraint, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Cell, Gauge, Paragraph, Row, Table, TableState};
use tracing::{error, warn};

use crate::audio::PreviewPlayer;
use crate::sample_crate::conformer::{
    DecodedAudio, decode_audio_file, export_conformed_wav, stage_audio_file,
};
use crate::sample_crate::model::{ConformOptions, SdCardInfo, StagedSample, UnmountedCard};
use crate::sample_crate::sd_detector::{
    build_sd_info, detect_sd_card_full, mount_block_device, resolve_import_path, safe_eject,
};
use crate::sample_crate::slicer::{
    ChopMode, compute_slice_frames, export_chopped_slices, slice_frames_to_ratios,
};
use crate::ui::app::HitAreas;
use crate::ui::theme::RolandTheme;
use crate::ui::widgets::WaveformWidget;

static NEXT_SAMPLE_ID: AtomicU64 = AtomicU64::new(1);

/// Live progress report for background export operations.
#[derive(Debug, Clone)]
pub enum ExportProgress {
    Idle,
    Exporting {
        current: usize,
        total: usize,
        current_name: String,
    },
    Success(String),
    Error(String),
}

impl ExportProgress {
    pub const fn is_idle(&self) -> bool {
        matches!(self, Self::Idle)
    }

    pub const fn is_exporting(&self) -> bool {
        matches!(self, Self::Exporting { .. })
    }

    pub const fn is_success(&self) -> bool {
        matches!(self, Self::Success(_))
    }

    pub const fn is_error(&self) -> bool {
        matches!(self, Self::Error(_))
    }
}

/// Text-input focus states inside the Sample Crate tab.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CrateInputMode {
    #[default]
    Normal,
    EditingFilter,
    EditingKitName,
}

/// State of the Sample Crate tab.
pub struct CrateState {
    pub staged_samples: Vec<StagedSample>,
    pub decoded_cache: Arc<RwLock<HashMap<PathBuf, DecodedAudio>>>,
    pub selected_index: Option<usize>,
    pub table_state: TableState,
    pub input_mode: CrateInputMode,
    pub target_folder_name: String,
    pub options: ConformOptions,
    pub detected_sd: Option<SdCardInfo>,
    pub unmounted_cards: Vec<UnmountedCard>,
    pub last_sd_scan: Instant,
    pub status_message: Option<(String, bool)>,
    pub export_status: Arc<Mutex<ExportProgress>>,
    pub export_cancel_flag: Arc<AtomicBool>,
    pub auto_chop_enabled: bool,
    pub chop_slice_count: usize,
    pub chop_even_grid: bool,
    pub chop_sensitivity: f32,
    pub search_filter: String,
}

impl Default for CrateState {
    fn default() -> Self {
        let status = detect_sd_card_full();
        Self {
            staged_samples: Vec::new(),
            decoded_cache: Arc::new(RwLock::new(HashMap::new())),
            selected_index: None,
            table_state: TableState::default(),
            input_mode: CrateInputMode::Normal,
            target_folder_name: "Kit_01".to_string(),
            options: ConformOptions::default(),
            detected_sd: status.card,
            unmounted_cards: status.unmounted_candidates,
            last_sd_scan: Instant::now(),
            status_message: None,
            export_status: Arc::new(Mutex::new(ExportProgress::Idle)),
            export_cancel_flag: Arc::new(AtomicBool::new(false)),
            auto_chop_enabled: false,
            chop_slice_count: 16,
            chop_even_grid: false,
            chop_sensitivity: 0.65,
            search_filter: String::new(),
        }
    }
}

impl CrateState {
    /// Rescans for SD cards every 2 seconds or fast-drops disconnected cards.
    pub fn refresh_sd_if_needed(&mut self) {
        if let Some(ref sd) = self.detected_sd
            && !sd.mount_path.exists()
        {
            self.detected_sd = None;
        }

        if self.last_sd_scan.elapsed() > Duration::from_secs(2) {
            self.force_refresh_sd();
        }
    }

    /// Immediate full hardware rescan.
    pub fn force_refresh_sd(&mut self) {
        let status = detect_sd_card_full();
        self.detected_sd = status.card;
        self.unmounted_cards = status.unmounted_candidates;
        self.last_sd_scan = Instant::now();
    }

    /// Stages a selected audio file or all audio files in a selected directory (recursive).
    pub fn ingest_path(&mut self, path: &Path) {
        if path.is_dir() {
            let mut files = Vec::new();
            Self::collect_audio_files(path, &mut files);
            files.sort();

            if self.staged_samples.is_empty()
                && let Some(dir_name) = path.file_name().and_then(|n| n.to_str())
            {
                self.target_folder_name = dir_name.to_string();
            }

            let before = self.staged_samples.len();
            for f in files {
                self.stage_single_file(&f);
            }
            let added = self.staged_samples.len().saturating_sub(before);
            self.status_message = Some((format!("Staged {added} samples from folder"), false));
        } else if is_supported_audio_extension(path) {
            let before = self.staged_samples.len();
            self.stage_single_file(path);
            if self.staged_samples.len() > before
                && let Some(name) = path.file_name().and_then(|n| n.to_str())
            {
                self.status_message = Some((format!("Staged {name}"), false));
            }
        }
    }

    fn collect_audio_files(dir: &Path, out: &mut Vec<PathBuf>) {
        if let Ok(entries) = fs::read_dir(dir) {
            for entry in entries.flatten() {
                let p = entry.path();
                if p.is_dir() {
                    Self::collect_audio_files(&p, out);
                } else if is_supported_audio_extension(&p) {
                    out.push(p);
                }
            }
        }
    }

    fn stage_single_file(&mut self, path: &Path) {
        if self.staged_samples.iter().any(|s| s.source_path == path) {
            return;
        }

        let id = NEXT_SAMPLE_ID.fetch_add(1, Ordering::Relaxed);
        match stage_audio_file(id, path, self.options.max_name_len) {
            Ok(sample) => {
                if self.selected_index.is_none() {
                    self.selected_index = Some(self.staged_samples.len());
                }
                self.staged_samples.push(sample);
            }
            Err(e) => {
                warn!("Failed to stage {}: {e}", path.display());
            }
        }
    }

    pub fn filtered_indices(&self) -> Vec<usize> {
        let filter = self.search_filter.trim().to_lowercase();
        self.staged_samples
            .iter()
            .enumerate()
            .filter(|(_, s)| filter.is_empty() || s.clean_name.to_lowercase().contains(&filter))
            .map(|(i, _)| i)
            .collect()
    }

    pub fn select_next(&mut self) {
        let visible = self.filtered_indices();
        if visible.is_empty() {
            self.selected_index = None;
            return;
        }
        let next_vis = match self
            .selected_index
            .and_then(|sel| visible.iter().position(|&i| i == sel))
        {
            Some(pos) if pos + 1 < visible.len() => pos + 1,
            Some(pos) => pos,
            None => 0,
        };
        self.selected_index = Some(visible[next_vis]);
    }

    pub fn select_prev(&mut self) {
        let visible = self.filtered_indices();
        if visible.is_empty() {
            self.selected_index = None;
            return;
        }
        let prev_vis = match self
            .selected_index
            .and_then(|sel| visible.iter().position(|&i| i == sel))
        {
            Some(pos) => pos.saturating_sub(1),
            None => 0,
        };
        self.selected_index = Some(visible[prev_vis]);
    }

    pub fn move_selected_up(&mut self) {
        if let Some(idx) = self.selected_index
            && idx > 0
            && idx < self.staged_samples.len()
        {
            self.staged_samples.swap(idx, idx - 1);
            self.selected_index = Some(idx - 1);
        }
    }

    pub fn move_selected_down(&mut self) {
        if let Some(idx) = self.selected_index
            && idx + 1 < self.staged_samples.len()
        {
            self.staged_samples.swap(idx, idx + 1);
            self.selected_index = Some(idx + 1);
        }
    }

    pub fn remove_selected(&mut self, preview_player: &PreviewPlayer) {
        if let Some(idx) = self.selected_index
            && idx < self.staged_samples.len()
        {
            preview_player.stop();
            self.staged_samples.remove(idx);
            if self.staged_samples.is_empty() {
                self.selected_index = None;
            } else {
                self.selected_index = Some(idx.min(self.staged_samples.len() - 1));
            }
        }
    }

    pub fn clear_all(&mut self, preview_player: &PreviewPlayer) {
        preview_player.stop();
        self.staged_samples.clear();
        self.selected_index = None;
        self.search_filter.clear();
    }

    pub fn toggle_audition(&mut self, preview_player: &PreviewPlayer) {
        if preview_player.is_playing() {
            preview_player.stop();
            return;
        }
        let Some(idx) = self.selected_index else {
            return;
        };
        let Some(sample) = self.staged_samples.get(idx) else {
            return;
        };
        if let Some(audio) = ensure_decoded(&sample.source_path, &self.decoded_cache)
            && !audio.samples.is_empty()
            && !audio.samples[0].is_empty()
        {
            preview_player.play(audio);
        }
    }

    pub fn seek_selected(&mut self, ratio: f32, preview_player: &PreviewPlayer) {
        let Some(idx) = self.selected_index else {
            return;
        };
        let Some(sample) = self.staged_samples.get(idx) else {
            return;
        };
        if let Some(audio) = ensure_decoded(&sample.source_path, &self.decoded_cache)
            && !audio.samples.is_empty()
            && !audio.samples[0].is_empty()
        {
            preview_player.play_at(audio, ratio);
        }
    }

    pub fn cycle_chop_slice_count(&mut self, forward: bool) {
        const COUNTS: &[usize] = &[4, 8, 12, 16];
        let pos = COUNTS
            .iter()
            .position(|&c| c == self.chop_slice_count)
            .unwrap_or(3);
        let next = if forward {
            (pos + 1) % COUNTS.len()
        } else {
            pos.checked_sub(1).unwrap_or(COUNTS.len() - 1)
        };
        self.chop_slice_count = COUNTS[next];
    }

    pub fn adjust_chop_sensitivity(&mut self, delta: f32) {
        let next = ((self.chop_sensitivity + delta) * 100.0).round() / 100.0;
        self.chop_sensitivity = next.clamp(0.10, 0.95);
    }

    pub fn export_selected_chop(&mut self) {
        let Some(ref sd) = self.detected_sd else {
            self.status_message =
                Some(("Mount an SD card before exporting slices".to_string(), true));
            return;
        };
        if sd.is_read_only {
            self.status_message = Some(("SD card is read-only".to_string(), true));
            return;
        }
        let Some(idx) = self.selected_index else {
            return;
        };
        let Some(sample) = self.staged_samples.get(idx).cloned() else {
            return;
        };
        let Some(decoded) = ensure_decoded(&sample.source_path, &self.decoded_cache) else {
            self.status_message = Some(("Failed to decode sample for chopping".to_string(), true));
            return;
        };
        let mode = if self.chop_even_grid {
            ChopMode::EvenGrid
        } else {
            ChopMode::Transient {
                sensitivity: self.chop_sensitivity,
            }
        };
        let slice_frames = compute_slice_frames(&decoded, self.chop_slice_count, mode);
        let dest_dir = sd.import_path.join(&self.target_folder_name);
        match export_chopped_slices(
            &decoded,
            &slice_frames,
            &sample.clean_name,
            &dest_dir,
            &self.options,
        ) {
            Ok(written) => {
                self.status_message = Some((
                    format!(
                        "Exported {} slices to {}/",
                        written.len(),
                        self.target_folder_name
                    ),
                    false,
                ));
            }
            Err(e) => {
                self.status_message = Some((format!("Auto-chop export error: {e}"), true));
            }
        }
    }

    pub fn open_add_files_dialog(&mut self) {
        let dialog = rfd::FileDialog::new()
            .set_title("Select Audio Samples (Hold Ctrl or Shift to select multiple)")
            .add_filter(
                "Audio Files (*.wav, *.mp3, *.flac, *.aiff, *.ogg, *.opus)",
                &[
                    "wav", "mp3", "flac", "aif", "aiff", "ogg", "opus", "m4a", "aac",
                ],
            )
            .add_filter("All Files (*.*)", &["*"]);

        if let Some(files) = dialog.pick_files() {
            for f in files {
                self.ingest_path(&f);
            }
        }
    }

    pub fn open_add_folder_dialog(&mut self) {
        let dialog = rfd::FileDialog::new()
            .set_title("Select Sample Pack Folder (Recursively imports all audio)");

        if let Some(folder) = dialog.pick_folder() {
            self.ingest_path(&folder);
        }
    }

    pub fn mount_first_unmounted(&mut self) {
        let Some(unmounted) = self.unmounted_cards.first().cloned() else {
            self.status_message = Some(("No unmounted card candidate found".to_string(), true));
            return;
        };
        match mount_block_device(&unmounted.device_node) {
            Ok(mount_path) => {
                let import_path = resolve_import_path(&mount_path);
                self.detected_sd =
                    build_sd_info(&mount_path, &import_path, Some(&unmounted.device_node));
                self.unmounted_cards.clear();
                self.status_message = Some(("SD Card mounted successfully.".into(), false));
            }
            Err(e) => {
                self.status_message = Some((
                    format!("Failed to mount {}: {e}", unmounted.device_node),
                    true,
                ));
            }
        }
    }

    pub fn eject_sd(&mut self) {
        let Some(ref sd) = self.detected_sd else {
            return;
        };
        self.export_cancel_flag.store(true, Ordering::Relaxed);
        let mount = sd.mount_path.clone();
        let dev = sd.device_node.clone();
        match safe_eject(&mount, dev.as_deref()) {
            Ok(()) => {
                self.detected_sd = None;
                self.status_message = Some(("SD Card safely unmounted.".into(), false));
                self.force_refresh_sd();
            }
            Err(err) => {
                self.status_message = Some((format!("Eject failed: {err}"), true));
            }
        }
    }

    pub fn browse_sd_folder(&mut self) {
        if let Some(path) = rfd::FileDialog::new()
            .set_title("Select Mounted SD Card or Export Folder")
            .pick_folder()
        {
            let import_path = resolve_import_path(&path);
            self.detected_sd = build_sd_info(&path, &import_path, None);
            self.status_message = Some((format!("Target folder set: {}", path.display()), false));
        }
    }

    pub fn can_export(&self) -> bool {
        let is_exporting = self.export_status.lock().is_exporting();
        let (has_sd, is_ro, free_bytes) = if let Some(ref sd) = self.detected_sd {
            (true, sd.is_read_only, sd.free_bytes)
        } else {
            (false, false, 0)
        };
        let total_duration: f32 = self.staged_samples.iter().map(|s| s.duration_secs).sum();
        let req_bytes = (total_duration * 192_000.0 * 1.05) as u64;
        let is_space_insufficient =
            has_sd && !self.staged_samples.is_empty() && free_bytes < req_bytes;
        let clean_folder = self.target_folder_name.trim();
        let is_folder_valid = !clean_folder.is_empty()
            && clean_folder.len() <= 16
            && !clean_folder
                .chars()
                .any(|c| matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|'));

        has_sd
            && !is_ro
            && !self.staged_samples.is_empty()
            && !is_exporting
            && !is_space_insufficient
            && is_folder_valid
    }

    pub fn execute_export(&mut self) {
        if !self.can_export() {
            return;
        }
        let Some(ref sd) = self.detected_sd else {
            return;
        };

        let target_dir = sd.import_path.join(self.target_folder_name.trim());
        let options = self.options.clone();
        let samples = self.staged_samples.clone();
        let cache = Arc::clone(&self.decoded_cache);
        let export_status = Arc::clone(&self.export_status);
        let target_folder_name = self.target_folder_name.trim().to_string();
        let rel_import_path = sd.relative_import_path();

        self.export_cancel_flag.store(false, Ordering::Relaxed);
        let cancel_flag = Arc::clone(&self.export_cancel_flag);

        *export_status.lock() = ExportProgress::Exporting {
            current: 0,
            total: samples.len(),
            current_name: "Starting export...".to_string(),
        };

        std::thread::spawn(move || {
            let total = samples.len();
            let mut success_count = 0usize;

            for (idx, sample) in samples.iter().enumerate() {
                if cancel_flag.load(Ordering::Relaxed) {
                    *export_status.lock() = ExportProgress::Idle;
                    return;
                }

                *export_status.lock() = ExportProgress::Exporting {
                    current: idx + 1,
                    total,
                    current_name: sample.clean_name.clone(),
                };

                let audio_res = {
                    let cache_read = cache.read();
                    cache_read.get(&sample.source_path).cloned()
                };

                let audio = match audio_res {
                    Some(a) => a,
                    None => match decode_audio_file(&sample.source_path) {
                        Ok(a) => {
                            cache.write().insert(sample.source_path.clone(), a.clone());
                            a
                        }
                        Err(e) => {
                            *export_status.lock() = ExportProgress::Error(format!(
                                "Failed to decode {}: {e}",
                                sample.clean_name
                            ));
                            return;
                        }
                    },
                };

                let file_name = if options.pad_numbered {
                    format!("{:02}_{}.wav", idx + 1, sample.clean_name)
                } else {
                    format!("{}.wav", sample.clean_name)
                };

                let dest_file = target_dir.join(file_name);
                if let Err(e) = export_conformed_wav(&audio, &dest_file, &options) {
                    *export_status.lock() = ExportProgress::Error(format!(
                        "Failed to export {}: {e}",
                        sample.clean_name
                    ));
                    return;
                }

                success_count += 1;
            }

            *export_status.lock() = ExportProgress::Success(format!(
                "Exported {success_count} WAVs to {rel_import_path}/{target_folder_name}!"
            ));
        });
    }
}

pub fn ensure_decoded(
    path: &Path,
    cache: &Arc<RwLock<HashMap<PathBuf, DecodedAudio>>>,
) -> Option<DecodedAudio> {
    if let Some(cached) = cache.read().get(path).cloned() {
        return Some(cached);
    }
    match decode_audio_file(path) {
        Ok(decoded) => {
            cache.write().insert(path.to_path_buf(), decoded.clone());
            Some(decoded)
        }
        Err(e) => {
            error!("Failed to decode sample: {e}");
            None
        }
    }
}

pub fn is_supported_audio_extension(path: &Path) -> bool {
    let Some(ext) = path.extension().and_then(|e| e.to_str()) else {
        return false;
    };
    matches!(
        ext.to_lowercase().as_str(),
        "wav" | "mp3" | "flac" | "aif" | "aiff" | "ogg" | "opus" | "m4a" | "aac"
    )
}

pub fn render_crate_view(
    frame: &mut Frame,
    area: Rect,
    state: &mut CrateState,
    preview_player: &PreviewPlayer,
    hit_areas: &mut HitAreas,
) {
    hit_areas.sample_table = None;
    hit_areas.waveform = None;

    // Handle export state transitions cleanly
    let export_progress = state.export_status.lock().clone();
    match &export_progress {
        ExportProgress::Success(msg) => {
            state.status_message = Some((msg.clone(), false));
            *state.export_status.lock() = ExportProgress::Idle;
        }
        ExportProgress::Error(err) => {
            state.status_message = Some((err.clone(), true));
            *state.export_status.lock() = ExportProgress::Idle;
        }
        _ => {}
    }

    let selected_sample = state
        .selected_index
        .and_then(|idx| state.staged_samples.get(idx))
        .cloned();

    let waveform_h: u16 = if selected_sample.is_some() {
        if state.auto_chop_enabled { 9 } else { 7 }
    } else {
        0
    };

    let chunks = Layout::vertical([
        Constraint::Fill(1),
        Constraint::Length(waveform_h),
        Constraint::Length(8),
    ])
    .split(area);

    render_staging_deck(frame, chunks[0], state, preview_player, hit_areas);

    if let Some(ref sample) = selected_sample
        && waveform_h > 0
    {
        render_waveform_deck(frame, chunks[1], state, sample, preview_player, hit_areas);
    }

    render_export_deck(frame, chunks[2], state, &export_progress);
}

fn render_staging_deck(
    frame: &mut Frame,
    area: Rect,
    state: &mut CrateState,
    preview_player: &PreviewPlayer,
    hit_areas: &mut HitAreas,
) {
    let count = state.staged_samples.len();
    let title = format!("STAGED SAMPLES & AUDITION ({count})");
    let block = RolandTheme::rack_block(&title, state.input_mode == CrateInputMode::EditingFilter);
    let inner = block.inner(area);
    frame.render_widget(block, area);

    if state.staged_samples.is_empty() {
        let v_center = Layout::vertical([
            Constraint::Fill(1),
            Constraint::Length(4),
            Constraint::Fill(1),
        ])
        .split(inner);
        let empty = vec![
            Line::from(Span::styled(
                "STAGE SAMPLES FOR SP-404 CONFORM & EXPORT",
                Style::default()
                    .fg(RolandTheme::TEXT_PRIMARY)
                    .add_modifier(Modifier::BOLD),
            )),
            Line::from(Span::styled(
                "Conforms to 48kHz / 16-bit PCM WAV • Preserves Mono Polyphony",
                Style::default().fg(RolandTheme::TEXT_SECONDARY),
            )),
            Line::from(""),
            Line::from(vec![
                RolandTheme::key_span("a"),
                RolandTheme::label_span(" Add Files   "),
                RolandTheme::key_span("A"),
                RolandTheme::label_span(" Add Folder   "),
                Span::styled(
                    "or drag & drop audio files onto terminal",
                    Style::default().fg(RolandTheme::TEXT_MUTED),
                ),
            ]),
        ];
        frame.render_widget(
            Paragraph::new(empty).alignment(Alignment::Center),
            v_center[1],
        );
        return;
    }

    let show_filter_bar =
        state.input_mode == CrateInputMode::EditingFilter || !state.search_filter.is_empty();
    let top_bar_h = if show_filter_bar { 2 } else { 1 };
    let rows = Layout::vertical([Constraint::Length(top_bar_h), Constraint::Fill(1)]).split(inner);

    // Toolbar + Optional Search Bar
    let toolbar_split = if show_filter_bar {
        Layout::vertical([Constraint::Length(1), Constraint::Length(1)]).split(rows[0])
    } else {
        Layout::vertical([Constraint::Length(1)]).split(rows[0])
    };

    frame.render_widget(
        Paragraph::new(Line::from(vec![
            RolandTheme::key_span("a"),
            RolandTheme::label_span(" +Files  "),
            RolandTheme::key_span("A"),
            RolandTheme::label_span(" +Folder  "),
            RolandTheme::key_span("/"),
            RolandTheme::label_span(" Filter  "),
            RolandTheme::key_span("Ctrl+↑/↓"),
            RolandTheme::label_span(" Reorder  "),
            RolandTheme::key_span("Del"),
            RolandTheme::label_span(" Remove  "),
            RolandTheme::key_span("C"),
            RolandTheme::label_span(" Clear"),
        ])),
        toolbar_split[0],
    );

    if show_filter_bar && toolbar_split.len() > 1 {
        let is_editing = state.input_mode == CrateInputMode::EditingFilter;
        let cursor = if is_editing { "█" } else { "" };
        frame.render_widget(
            Paragraph::new(Line::from(vec![
                Span::styled("FILTER: ", Style::default().fg(RolandTheme::ACCENT_AMBER)),
                Span::styled(
                    format!("{}{}", state.search_filter, cursor),
                    Style::default()
                        .fg(RolandTheme::TEXT_PRIMARY)
                        .bg(RolandTheme::WELL_BG),
                ),
                Span::raw("  "),
                RolandTheme::key_span(if is_editing { "Enter/Esc" } else { "Esc" }),
                RolandTheme::label_span(if is_editing { " Done" } else { " Clear filter" }),
            ])),
            toolbar_split[1],
        );
    }

    // Filtered Table
    let visible_indices = state.filtered_indices();
    let selected_vis_pos = state
        .selected_index
        .and_then(|sel| visible_indices.iter().position(|&idx| idx == sel));
    state.table_state.select(selected_vis_pos);

    let is_playing = preview_player.is_playing();
    let table_rows = visible_indices.iter().map(|&idx| {
        let sample = &state.staged_samples[idx];
        let is_curr = state.selected_index == Some(idx);

        let pad_cell = Cell::from(format!("{:02}", idx + 1))
            .style(Style::default().fg(RolandTheme::ACCENT_AMBER));

        let name_prefix = if is_curr && is_playing { "▶ " } else { "  " };
        let name_cell = Cell::from(format!("{name_prefix}{}", sample.clean_name)).style(
            Style::default().fg(if is_curr {
                RolandTheme::TEXT_PRIMARY
            } else {
                RolandTheme::TEXT_SECONDARY
            }),
        );

        let (ch_str, ch_col) = if sample.is_mono {
            ("MONO", RolandTheme::METER_GREEN)
        } else {
            ("STEREO", RolandTheme::ACCENT_CYAN)
        };
        let ch_cell = Cell::from(ch_str).style(Style::default().fg(ch_col));
        let dur_cell = Cell::from(sample.duration_formatted())
            .style(Style::default().fg(RolandTheme::TEXT_MUTED));
        let peak_cell = Cell::from(sample.peak_db_formatted())
            .style(Style::default().fg(RolandTheme::TEXT_MUTED));

        let row_style = if is_curr {
            Style::default()
                .bg(RolandTheme::ROW_HIGHLIGHT_BG)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().bg(RolandTheme::PANEL_BG)
        };

        Row::new(vec![pad_cell, name_cell, ch_cell, dur_cell, peak_cell]).style(row_style)
    });

    let header = Row::new(vec![
        Cell::from("#"),
        Cell::from("  SAMPLE"),
        Cell::from("CH"),
        Cell::from("DUR"),
        Cell::from("PEAK"),
    ])
    .style(
        Style::default()
            .fg(RolandTheme::TEXT_MUTED)
            .add_modifier(Modifier::BOLD),
    );

    let table = Table::new(
        table_rows,
        [
            Constraint::Length(3),
            Constraint::Fill(1),
            Constraint::Length(7),
            Constraint::Length(7),
            Constraint::Length(8),
        ],
    )
    .header(header)
    .highlight_style(Style::default().bg(RolandTheme::ROW_HIGHLIGHT_BG));

    // Record data-row hit area (below the 1-row header)
    if rows[1].height > 1 {
        hit_areas.sample_table = Some(Rect {
            x: rows[1].x,
            y: rows[1].y + 1,
            width: rows[1].width,
            height: rows[1].height - 1,
        });
    }

    frame.render_stateful_widget(table, rows[1], &mut state.table_state);
}

fn render_waveform_deck(
    frame: &mut Frame,
    area: Rect,
    state: &CrateState,
    sample: &StagedSample,
    preview_player: &PreviewPlayer,
    hit_areas: &mut HitAreas,
) {
    let block = RolandTheme::rack_block("WAVEFORM & AUTO-CHOP", false);
    let inner = block.inner(area);
    frame.render_widget(block, area);

    let rows = if state.auto_chop_enabled {
        Layout::vertical([
            Constraint::Length(1),
            Constraint::Fill(1),
            Constraint::Length(1),
        ])
        .split(inner)
    } else {
        Layout::vertical([Constraint::Length(1), Constraint::Fill(1)]).split(inner)
    };

    let (slice_frames, slice_ratios) = if state.auto_chop_enabled
        && let Some(decoded) = ensure_decoded(&sample.source_path, &state.decoded_cache)
    {
        let mode = if state.chop_even_grid {
            ChopMode::EvenGrid
        } else {
            ChopMode::Transient {
                sensitivity: state.chop_sensitivity,
            }
        };
        let frames = compute_slice_frames(&decoded, state.chop_slice_count, mode);
        let ratios = slice_frames_to_ratios(&decoded, &frames);
        (frames, ratios)
    } else {
        (Vec::new(), Vec::new())
    };

    let (chop_label, chop_col) = if state.auto_chop_enabled {
        ("ON", RolandTheme::ACCENT_CYAN)
    } else {
        ("OFF", RolandTheme::TEXT_MUTED)
    };

    frame.render_widget(
        Paragraph::new(Line::from(vec![
            Span::styled(
                format!("{}.wav", sample.clean_name),
                Style::default()
                    .fg(RolandTheme::TEXT_PRIMARY)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                format!(
                    "  {} | {} | {}Hz",
                    sample.peak_db_formatted(),
                    sample.duration_formatted(),
                    sample.sample_rate
                ),
                Style::default().fg(RolandTheme::TEXT_MUTED),
            ),
            Span::raw("   "),
            RolandTheme::key_span("Space"),
            RolandTheme::label_span(if preview_player.is_playing() {
                " Stop  "
            } else {
                " Play  "
            }),
            RolandTheme::key_span("h"),
            Span::styled(
                format!(" Auto-Chop [{chop_label}]"),
                Style::default().fg(chop_col).add_modifier(Modifier::BOLD),
            ),
        ])),
        rows[0],
    );

    hit_areas.waveform = Some(rows[1]);
    frame.render_widget(
        WaveformWidget::new(
            &sample.waveform_overview,
            preview_player.is_playing(),
            preview_player.progress(),
            &slice_ratios,
        ),
        rows[1],
    );

    if state.auto_chop_enabled && rows.len() > 2 {
        let mode_label = if state.chop_even_grid {
            "Even Grid".to_string()
        } else {
            format!("Transient (Sens {:.2})", state.chop_sensitivity)
        };
        let mut chop_spans = vec![
            Span::styled(
                "SLICES: ",
                Style::default()
                    .fg(RolandTheme::ACCENT_CYAN)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                format!("[{}] ", state.chop_slice_count),
                Style::default()
                    .fg(RolandTheme::TEXT_PRIMARY)
                    .add_modifier(Modifier::BOLD),
            ),
            RolandTheme::key_span("[/]"),
            RolandTheme::label_span(" Count  "),
            RolandTheme::key_span("g"),
            Span::styled(
                format!(" {mode_label}  "),
                Style::default().fg(RolandTheme::TEXT_SECONDARY),
            ),
        ];
        if !state.chop_even_grid {
            chop_spans.push(RolandTheme::key_span("-/+"));
            chop_spans.push(RolandTheme::label_span(" Sens  "));
        }
        chop_spans.push(RolandTheme::key_span("X"));
        chop_spans.push(Span::styled(
            format!(" Export {} Slices", slice_frames.len()),
            Style::default()
                .fg(RolandTheme::ACCENT_ORANGE)
                .add_modifier(Modifier::BOLD),
        ));
        frame.render_widget(Paragraph::new(Line::from(chop_spans)), rows[2]);
    }
}

fn render_export_deck(
    frame: &mut Frame,
    area: Rect,
    state: &CrateState,
    export_progress: &ExportProgress,
) {
    let target_prefix = state.detected_sd.as_ref().map_or_else(
        || format!("IMPORT/{}/", state.target_folder_name),
        |sd| {
            format!(
                "{}/{}/",
                sd.relative_import_path(),
                state.target_folder_name
            )
        },
    );

    let is_editing_kit = state.input_mode == CrateInputMode::EditingKitName;
    let block = RolandTheme::rack_block("CONFORM & SD EXPORT (16-BIT / 48kHz WAV)", is_editing_kit);
    let inner = block.inner(area);
    frame.render_widget(block, area);

    let rows = Layout::vertical([
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Fill(1),
    ])
    .split(inner);

    // Row 0: Target Kit
    let is_dup = state
        .detected_sd
        .as_ref()
        .is_some_and(|sd| sd.existing_kits.contains(&state.target_folder_name));
    let cursor = if is_editing_kit { "█" } else { "" };
    let mut kit_spans = vec![
        Span::styled("TARGET KIT: ", Style::default().fg(RolandTheme::TEXT_MUTED)),
        Span::styled(
            format!("{target_prefix}{cursor}"),
            Style::default()
                .fg(RolandTheme::TEXT_PRIMARY)
                .add_modifier(Modifier::BOLD),
        ),
        Span::raw("  "),
        RolandTheme::key_span(if is_editing_kit { "Enter/Esc" } else { "e" }),
        RolandTheme::label_span(if is_editing_kit { " Done" } else { " Rename" }),
    ];
    if is_dup {
        kit_spans.push(Span::styled(
            "  [Folder Exists]",
            Style::default().fg(RolandTheme::ACCENT_AMBER),
        ));
    }
    frame.render_widget(Paragraph::new(Line::from(kit_spans)), rows[0]);

    // Row 1: Audio DSP checkboxes
    let dsp_toggle = |key: &str, label: &str, active: bool| -> Vec<Span<'static>> {
        let (box_str, col) = if active {
            ("[x]", RolandTheme::METER_GREEN)
        } else {
            ("[ ]", RolandTheme::TEXT_MUTED)
        };
        vec![
            Span::styled(
                box_str.to_string(),
                Style::default().fg(col).add_modifier(Modifier::BOLD),
            ),
            Span::raw(" "),
            Span::styled(
                format!("[{key}]"),
                Style::default()
                    .fg(RolandTheme::ACCENT_AMBER)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                format!(" {label}  "),
                Style::default().fg(RolandTheme::TEXT_SECONDARY),
            ),
        ]
    };

    let mut row1_spans = vec![Span::styled(
        "AUDIO DSP:  ",
        Style::default().fg(RolandTheme::TEXT_MUTED),
    )];
    row1_spans.extend(dsp_toggle(
        "n",
        "Norm(-0.5dB)",
        state.options.normalize_peak,
    ));
    row1_spans.extend(dsp_toggle("t", "Trim", state.options.trim_start_silence));
    row1_spans.extend(dsp_toggle("f", "De-Click", state.options.micro_fades));
    row1_spans.extend(dsp_toggle("d", "TPDF", state.options.tpdf_dither));
    frame.render_widget(Paragraph::new(Line::from(row1_spans)), rows[1]);

    // Row 2: Pad Order + Storage Diagnostics
    let mut row2_spans = vec![Span::styled(
        "PAD ORDER:  ",
        Style::default().fg(RolandTheme::TEXT_MUTED),
    )];
    row2_spans.extend(dsp_toggle("p", "Prefix 01-16", state.options.pad_numbered));

    if let Some(ref sd) = state.detected_sd
        && sd.is_read_only
    {
        row2_spans.push(Span::styled(
            "  [SD LOCKED - FLIP WRITE LOCK SWITCH]",
            Style::default()
                .fg(RolandTheme::METER_RED)
                .add_modifier(Modifier::BOLD),
        ));
    }
    frame.render_widget(Paragraph::new(Line::from(row2_spans)), rows[2]);

    // Row 3: Export Action / Progress Gauge
    match export_progress {
        ExportProgress::Exporting {
            current,
            total,
            current_name,
        } => {
            let ratio = (*current as f64 / (*total).max(1) as f64).clamp(0.0, 1.0);
            let gauge = Gauge::default()
                .ratio(ratio)
                .gauge_style(
                    Style::default()
                        .fg(RolandTheme::ACCENT_ORANGE)
                        .bg(RolandTheme::WELL_BG),
                )
                .label(format!(
                    "Conforming {current}/{total}: {current_name}   [Esc] Cancel"
                ));
            frame.render_widget(gauge, rows[4]);
        }
        _ => {
            let can_export = state.can_export();
            let btn_label = if state.detected_sd.is_none() {
                " No SD Card Mounted (Press [M] Mount or [B] Browse) "
            } else if state.detected_sd.as_ref().is_some_and(|sd| sd.is_read_only) {
                " SD Card is Read-Only "
            } else if state.staged_samples.is_empty() {
                " Stage Samples ([a] Files / [A] Folder) to Export "
            } else {
                " [w / Enter] CONFORM & WRITE TO SD (16-BIT / 48kHz) "
            };

            let btn_style = if can_export {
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
                Paragraph::new(Line::from(Span::styled(btn_label, btn_style))),
                rows[4],
            );
        }
    }

    // Row 5: Status Message
    if rows[5].height > 0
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
            rows[5],
        );
    }
}
