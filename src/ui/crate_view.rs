//! Native TUI Sample Crate view (`yazi`-style Browser + Staged Crate + Modal Export).
//!
//! Keeps panels pure data with zero fake toolbars, adapts across wide/tall-narrow/compact
//! viewports, and delegates decoding, slicing, and SD writes asynchronously to `UiWorker`.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use parking_lot::{Mutex, RwLock};
use ratatui::Frame;
use ratatui::layout::{Alignment, Constraint, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{
    Cell, Clear, Gauge, List, ListItem, ListState, Paragraph, Row, Table, TableState,
};

use crate::audio::PreviewPlayer;
use crate::sample_crate::conformer::{DecodedAudio, decode_audio_file, export_conformed_wav};
use crate::sample_crate::model::{ConformOptions, SdCardInfo, StagedSample, UnmountedCard};
use crate::ui::app::HitAreas;
use crate::ui::file_browser::{BrowserFilter, FileBrowserState, render_file_browser};
use crate::ui::theme::{Theme, sanitize_display, truncate_display};
use crate::ui::widgets::WaveformWidget;
use crate::ui::worker::UiEffect;

/// Live progress report for background batch export operations.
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
    pub const fn is_exporting(&self) -> bool {
        matches!(self, Self::Exporting { .. })
    }
}

/// Active focus pane inside the Sample Crate tab.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CratePane {
    #[default]
    Browser,
    Staged,
}

impl CratePane {
    pub const fn toggle(self) -> Self {
        match self {
            Self::Browser => Self::Staged,
            Self::Staged => Self::Browser,
        }
    }
}

/// Navigable fields inside the Conform & Export modal (`w`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ExportField {
    #[default]
    KitName,
    Normalize,
    TrimSilence,
    MicroFades,
    TpdfDither,
    PadPrefix,
    StartExport,
}

impl ExportField {
    pub const fn next(self) -> Self {
        match self {
            Self::KitName => Self::Normalize,
            Self::Normalize => Self::TrimSilence,
            Self::TrimSilence => Self::MicroFades,
            Self::MicroFades => Self::TpdfDither,
            Self::TpdfDither => Self::PadPrefix,
            Self::PadPrefix => Self::StartExport,
            Self::StartExport => Self::KitName,
        }
    }

    pub const fn prev(self) -> Self {
        match self {
            Self::KitName => Self::StartExport,
            Self::Normalize => Self::KitName,
            Self::TrimSilence => Self::Normalize,
            Self::MicroFades => Self::TrimSilence,
            Self::TpdfDither => Self::MicroFades,
            Self::PadPrefix => Self::TpdfDither,
            Self::StartExport => Self::PadPrefix,
        }
    }

    pub const fn index(self) -> usize {
        match self {
            Self::KitName => 0,
            Self::Normalize => 1,
            Self::TrimSilence => 2,
            Self::MicroFades => 3,
            Self::TpdfDither => 4,
            Self::PadPrefix => 5,
            Self::StartExport => 6,
        }
    }
}

/// Text-input focus states inside the Sample Crate tab or Export modal.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CrateInputMode {
    #[default]
    Normal,
    EditingFilter,
    EditingKitName,
}

/// Pure state container for the Sample Crate tab.
pub struct CrateState {
    pub active_pane: CratePane,
    pub browser: FileBrowserState,
    pub staged_samples: Vec<StagedSample>,
    pub decoded_cache: Arc<RwLock<HashMap<PathBuf, DecodedAudio>>>,
    pub selected_path: Option<PathBuf>,
    pub input_mode: CrateInputMode,
    pub export_focus: ExportField,
    pub target_folder_name: String,
    pub options: ConformOptions,
    pub detected_sd: Option<SdCardInfo>,
    pub unmounted_cards: Vec<UnmountedCard>,
    pub status_message: Option<(String, bool)>,
    pub export_status: Arc<Mutex<ExportProgress>>,
    pub export_cancel_flag: Arc<AtomicBool>,
    pub ingesting_count: usize,

    // Auto-Chop async state
    pub auto_chop_enabled: bool,
    pub chop_slice_count: usize,
    pub chop_even_grid: bool,
    pub chop_sensitivity: f32,
    pub active_slice_request_id: u64,
    pub slices_loading: bool,
    pub cached_slice_path: Option<PathBuf>,
    pub cached_slice_frames: Vec<usize>,
    pub cached_slice_ratios: Vec<f32>,

    pub search_filter: String,
}

impl Default for CrateState {
    fn default() -> Self {
        Self::with_start_dir(FileBrowserState::default_start_dir())
    }
}

impl CrateState {
    pub fn with_start_dir(start_dir: PathBuf) -> Self {
        Self {
            active_pane: CratePane::Browser,
            browser: FileBrowserState::new(start_dir, BrowserFilter::Audio),
            staged_samples: Vec::new(),
            decoded_cache: Arc::new(RwLock::new(HashMap::new())),
            selected_path: None,
            input_mode: CrateInputMode::Normal,
            export_focus: ExportField::KitName,
            target_folder_name: "Kit_01".to_string(),
            options: ConformOptions::default(),
            detected_sd: None,
            unmounted_cards: Vec::new(),
            status_message: None,
            export_status: Arc::new(Mutex::new(ExportProgress::Idle)),
            export_cancel_flag: Arc::new(AtomicBool::new(false)),
            ingesting_count: 0,
            auto_chop_enabled: false,
            chop_slice_count: 16,
            chop_even_grid: false,
            chop_sensitivity: 0.65,
            active_slice_request_id: 0,
            slices_loading: false,
            cached_slice_path: None,
            cached_slice_frames: Vec::new(),
            cached_slice_ratios: Vec::new(),
            search_filter: String::new(),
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

    pub fn selected_index(&self) -> Option<usize> {
        let path = self.selected_path.as_ref()?;
        self.staged_samples
            .iter()
            .position(|s| &s.source_path == path)
    }

    pub fn selected_sample(&self) -> Option<&StagedSample> {
        self.selected_index()
            .and_then(|i| self.staged_samples.get(i))
    }

    pub fn push_staged_sample(&mut self, sample: StagedSample, suggested_kit: Option<String>) {
        if self
            .staged_samples
            .iter()
            .any(|s| s.source_path == sample.source_path)
        {
            return;
        }
        if self.staged_samples.is_empty()
            && let Some(kit) = suggested_kit
        {
            self.target_folder_name = kit;
        }
        if self.selected_path.is_none() {
            self.selected_path = Some(sample.source_path.clone());
        }
        self.staged_samples.push(sample);
    }

    pub fn select_next(&mut self) {
        let visible = self.filtered_indices();
        if visible.is_empty() {
            self.selected_path = None;
            return;
        }
        let next_vis = match self
            .selected_index()
            .and_then(|sel| visible.iter().position(|&i| i == sel))
        {
            Some(pos) if pos + 1 < visible.len() => pos + 1,
            Some(pos) => pos,
            None => 0,
        };
        let next_path = self.staged_samples[visible[next_vis]].source_path.clone();
        if self.selected_path.as_ref() != Some(&next_path) {
            self.selected_path = Some(next_path);
            self.invalidate_slices();
        }
    }

    pub fn select_prev(&mut self) {
        let visible = self.filtered_indices();
        if visible.is_empty() {
            self.selected_path = None;
            return;
        }
        let prev_vis = match self
            .selected_index()
            .and_then(|sel| visible.iter().position(|&i| i == sel))
        {
            Some(pos) => pos.saturating_sub(1),
            None => 0,
        };
        let prev_path = self.staged_samples[visible[prev_vis]].source_path.clone();
        if self.selected_path.as_ref() != Some(&prev_path) {
            self.selected_path = Some(prev_path);
            self.invalidate_slices();
        }
    }

    pub fn select_by_index(&mut self, orig_idx: usize) {
        if let Some(sample) = self.staged_samples.get(orig_idx) {
            let new_path = sample.source_path.clone();
            if self.selected_path.as_ref() != Some(&new_path) {
                self.selected_path = Some(new_path);
                self.invalidate_slices();
            }
        }
    }

    pub fn move_selected_up(&mut self) {
        if let Some(idx) = self.selected_index()
            && idx > 0
        {
            self.staged_samples.swap(idx, idx - 1);
        }
    }

    pub fn move_selected_down(&mut self) {
        if let Some(idx) = self.selected_index()
            && idx + 1 < self.staged_samples.len()
        {
            self.staged_samples.swap(idx, idx + 1);
        }
    }

    /// Removes the selected sample and moves selection cleanly to the next surviving neighbor.
    pub fn remove_selected(&mut self, preview_player: &PreviewPlayer) {
        let Some(idx) = self.selected_index() else {
            return;
        };
        let visible_before = self.filtered_indices();
        let vis_pos = visible_before.iter().position(|&i| i == idx);

        preview_player.stop();
        self.staged_samples.remove(idx);
        self.invalidate_slices();

        if self.staged_samples.is_empty() {
            self.selected_path = None;
            return;
        }

        let visible_after = self.filtered_indices();
        if !visible_after.is_empty() {
            let next_pos = vis_pos.unwrap_or(0).min(visible_after.len() - 1);
            let target_idx = visible_after[next_pos];
            self.selected_path = Some(self.staged_samples[target_idx].source_path.clone());
        } else {
            let fallback_idx = idx.min(self.staged_samples.len() - 1);
            self.selected_path = Some(self.staged_samples[fallback_idx].source_path.clone());
        }
    }

    pub fn clear_all(&mut self, preview_player: &PreviewPlayer) {
        preview_player.stop();
        self.staged_samples.clear();
        self.selected_path = None;
        self.search_filter.clear();
        self.invalidate_slices();
    }

    pub fn invalidate_slices(&mut self) {
        self.active_slice_request_id = self.active_slice_request_id.wrapping_add(1);
        self.slices_loading = false;
        self.cached_slice_path = None;
        self.cached_slice_frames.clear();
        self.cached_slice_ratios.clear();
    }

    pub fn request_slices_if_needed(&mut self) -> Option<UiEffect> {
        if !self.auto_chop_enabled {
            return None;
        }
        let path = self.selected_sample()?.source_path.clone();
        self.active_slice_request_id = self.active_slice_request_id.wrapping_add(1);
        self.slices_loading = true;
        Some(UiEffect::ComputeSlices {
            request_id: self.active_slice_request_id,
            path,
            slice_count: self.chop_slice_count,
            even_grid: self.chop_even_grid,
            sensitivity: self.chop_sensitivity,
        })
    }

    /// Applies an async slice calculation result only if its request identity matches current state.
    pub fn apply_slices_result(
        &mut self,
        request_id: u64,
        path: PathBuf,
        frames: Vec<usize>,
        ratios: Vec<f32>,
    ) -> bool {
        if request_id != self.active_slice_request_id || self.selected_path.as_ref() != Some(&path)
        {
            return false;
        }
        self.slices_loading = false;
        self.cached_slice_path = Some(path);
        self.cached_slice_frames = frames;
        self.cached_slice_ratios = ratios;
        true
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

    pub fn build_chop_export_effect(&mut self) -> Option<UiEffect> {
        let Some(ref sd) = self.detected_sd else {
            self.status_message =
                Some(("Mount an SD card before exporting slices".to_string(), true));
            return None;
        };
        if sd.is_read_only {
            self.status_message = Some(("SD card is read-only".to_string(), true));
            return None;
        }
        let sample = self.selected_sample()?.clone();
        let dest_dir = sd.import_path.join(self.target_folder_name.trim());
        Some(UiEffect::ExportChoppedSlices {
            path: sample.source_path,
            base_name: sample.clean_name,
            dest_dir,
            slice_count: self.chop_slice_count,
            even_grid: self.chop_even_grid,
            sensitivity: self.chop_sensitivity,
            options: self.options.clone(),
        })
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

/// Pure multi-breakpoint render function for Sample Crate (`Browser` + `Staged` + `Waveform`).
pub fn render_crate_view(
    frame: &mut Frame,
    area: Rect,
    state: &CrateState,
    (browser_list_state, table_state): (&mut ListState, &mut TableState),
    preview_player: &PreviewPlayer,
    theme: &Theme,
    hit_areas: &mut HitAreas,
) {
    hit_areas.browser_list = None;
    hit_areas.sample_table = None;
    hit_areas.waveform = None;

    if area.width < 12 || area.height < 6 {
        return;
    }

    let browser_focused = state.active_pane == CratePane::Browser;

    if area.width >= 84 {
        // Wide: yazi-style 42% Files | 58% Staged Crate + Waveform
        let cols = Layout::horizontal([Constraint::Percentage(42), Constraint::Percentage(58)])
            .split(area);
        hit_areas.browser_list = render_file_browser(
            frame,
            cols[0],
            &state.browser,
            browser_list_state,
            browser_focused,
            "FILES",
            theme,
        );
        render_staged_column(
            frame,
            cols[1],
            state,
            table_state,
            preview_player,
            theme,
            hit_areas,
        );
    } else if area.height >= 24 {
        // Tall-Narrow: stacked 45% Files | 55% Staged Crate
        let rows =
            Layout::vertical([Constraint::Percentage(45), Constraint::Percentage(55)]).split(area);
        hit_areas.browser_list = render_file_browser(
            frame,
            rows[0],
            &state.browser,
            browser_list_state,
            browser_focused,
            "FILES",
            theme,
        );
        render_staged_column(
            frame,
            rows[1],
            state,
            table_state,
            preview_player,
            theme,
            hit_areas,
        );
    } else {
        // Compact: full viewport dedicated to whichever pane is focused (`Tab` switches)
        match state.active_pane {
            CratePane::Browser => {
                hit_areas.browser_list = render_file_browser(
                    frame,
                    area,
                    &state.browser,
                    browser_list_state,
                    true,
                    "FILES (Tab: Crate)",
                    theme,
                );
            }
            CratePane::Staged => {
                render_staged_column(
                    frame,
                    area,
                    state,
                    table_state,
                    preview_player,
                    theme,
                    hit_areas,
                );
            }
        }
    }
}

fn render_staged_column(
    frame: &mut Frame,
    area: Rect,
    state: &CrateState,
    table_state: &mut TableState,
    preview_player: &PreviewPlayer,
    theme: &Theme,
    hit_areas: &mut HitAreas,
) {
    let selected_sample = state.selected_sample();
    let export_progress = state.export_status.lock().clone();
    let gauge_h: u16 = u16::from(export_progress.is_exporting());

    let waveform_h: u16 = if selected_sample.is_none() || area.height < 14 {
        0
    } else if state.auto_chop_enabled && area.height >= 17 {
        7
    } else {
        6
    };

    let chunks = Layout::vertical([
        Constraint::Fill(1),
        Constraint::Length(waveform_h),
        Constraint::Length(gauge_h),
    ])
    .split(area);

    render_staged_table(
        frame,
        chunks[0],
        state,
        table_state,
        preview_player,
        theme,
        hit_areas,
    );

    if let Some(sample) = selected_sample
        && waveform_h > 0
    {
        render_waveform_pane(
            frame,
            chunks[1],
            state,
            sample,
            preview_player,
            theme,
            hit_areas,
        );
    }

    if let ExportProgress::Exporting {
        current,
        total,
        current_name,
    } = export_progress
        && gauge_h > 0
    {
        let ratio = (current as f64 / total.max(1) as f64).clamp(0.0, 1.0);
        let clean_item = sanitize_display(&current_name);
        let gauge = Gauge::default()
            .ratio(ratio)
            .gauge_style(Style::default().fg(theme.accent).bg(theme.bg))
            .label(format!(
                "Conforming {current}/{total}: {clean_item} (Esc cancel)"
            ));
        frame.render_widget(gauge, chunks[2]);
    }
}

fn render_staged_table(
    frame: &mut Frame,
    area: Rect,
    state: &CrateState,
    table_state: &mut TableState,
    preview_player: &PreviewPlayer,
    theme: &Theme,
    hit_areas: &mut HitAreas,
) {
    let focused = state.active_pane == CratePane::Staged;
    let count = state.staged_samples.len();
    let kit = truncate_display(&state.target_folder_name, 16);
    let title = if state.ingesting_count > 0 {
        format!("CRATE ({count}) · {kit} · staging...")
    } else {
        format!("CRATE ({count}) · {kit}")
    };

    let block = theme.pane_block(
        &title,
        focused || state.input_mode == CrateInputMode::EditingFilter,
    );
    let inner = block.inner(area);
    frame.render_widget(block, area);

    if state.staged_samples.is_empty() {
        let v_center = Layout::vertical([
            Constraint::Fill(1),
            Constraint::Length(3),
            Constraint::Fill(1),
        ])
        .split(inner);
        let empty = vec![
            Line::from(Span::styled(
                "Crate empty",
                Style::default()
                    .fg(theme.fg_secondary)
                    .add_modifier(Modifier::BOLD),
            )),
            Line::from(Span::styled(
                "Select files/folders on the left and press Enter or Space",
                Style::default().fg(theme.fg_muted),
            )),
        ];
        frame.render_widget(
            Paragraph::new(empty).alignment(Alignment::Center),
            v_center[1],
        );
        return;
    }

    let show_filter =
        state.input_mode == CrateInputMode::EditingFilter || !state.search_filter.is_empty();
    let rows = Layout::vertical([
        Constraint::Length(u16::from(show_filter)),
        Constraint::Fill(1),
    ])
    .split(inner);

    if show_filter && rows[0].height > 0 {
        let is_editing = state.input_mode == CrateInputMode::EditingFilter;
        let cursor = if is_editing { "█" } else { "" };
        frame.render_widget(
            Paragraph::new(Line::from(vec![
                Span::styled("/ ", Style::default().fg(theme.accent_alt)),
                Span::styled(
                    format!("{}{}", sanitize_display(&state.search_filter), cursor),
                    Style::default().fg(theme.fg),
                ),
            ])),
            rows[0],
        );
    }

    let visible_indices = state.filtered_indices();
    let selected_orig = state.selected_index();
    let selected_vis_pos =
        selected_orig.and_then(|sel| visible_indices.iter().position(|&idx| idx == sel));
    table_state.select(selected_vis_pos);

    let table_w = rows[1].width;
    let is_playing = preview_player.is_playing();

    let table_rows = visible_indices.iter().map(|&idx| {
        let sample = &state.staged_samples[idx];
        let is_curr = selected_orig == Some(idx);

        let pad_cell =
            Cell::from(format!("{:02}", idx + 1)).style(Style::default().fg(theme.accent_alt));

        let name_prefix = if is_curr && is_playing {
            "▶ "
        } else if is_curr {
            "▸ "
        } else {
            "  "
        };
        let clean_name = sanitize_display(&sample.clean_name);
        let name_cell = Cell::from(format!("{name_prefix}{clean_name}")).style(
            Style::default().fg(if is_curr {
                theme.fg
            } else {
                theme.fg_secondary
            }),
        );

        let (ch_str, ch_col) = if sample.is_mono {
            ("MONO", theme.ok)
        } else {
            ("STEREO", theme.info)
        };
        let ch_cell = Cell::from(ch_str).style(Style::default().fg(ch_col));
        let dur_cell =
            Cell::from(sample.duration_formatted()).style(Style::default().fg(theme.fg_muted));
        let peak_cell =
            Cell::from(sample.peak_db_formatted()).style(Style::default().fg(theme.fg_muted));

        if table_w >= 46 {
            Row::new(vec![pad_cell, name_cell, ch_cell, dur_cell, peak_cell])
        } else if table_w >= 32 {
            Row::new(vec![pad_cell, name_cell, ch_cell, dur_cell])
        } else {
            Row::new(vec![pad_cell, name_cell])
        }
    });

    let (header, widths): (Row<'_>, Vec<Constraint>) = if table_w >= 46 {
        (
            Row::new(vec!["#", "  Sample", "CH", "Dur", "Peak"]),
            vec![
                Constraint::Length(3),
                Constraint::Fill(1),
                Constraint::Length(7),
                Constraint::Length(6),
                Constraint::Length(8),
            ],
        )
    } else if table_w >= 32 {
        (
            Row::new(vec!["#", "  Sample", "CH", "Dur"]),
            vec![
                Constraint::Length(3),
                Constraint::Fill(1),
                Constraint::Length(7),
                Constraint::Length(6),
            ],
        )
    } else {
        (
            Row::new(vec!["#", "  Sample"]),
            vec![Constraint::Length(3), Constraint::Fill(1)],
        )
    };

    let table = Table::new(table_rows, widths)
        .header(
            header.style(
                Style::default()
                    .fg(theme.fg_muted)
                    .add_modifier(Modifier::BOLD),
            ),
        )
        .highlight_style(theme.selected_row_style(focused));

    if rows[1].height > 1 {
        hit_areas.sample_table = Some(Rect {
            x: rows[1].x,
            y: rows[1].y + 1,
            width: rows[1].width,
            height: rows[1].height - 1,
        });
    }

    frame.render_stateful_widget(table, rows[1], table_state);
}

fn render_waveform_pane(
    frame: &mut Frame,
    area: Rect,
    state: &CrateState,
    sample: &StagedSample,
    preview_player: &PreviewPlayer,
    theme: &Theme,
    hit_areas: &mut HitAreas,
) {
    let clean_name = sanitize_display(&sample.clean_name);
    let title = format!(
        "{clean_name}.wav · {} · {} · {}Hz/{}ch",
        sample.peak_db_formatted(),
        sample.duration_formatted(),
        sample.sample_rate,
        sample.channels,
    );
    let block = theme.pane_block(&title, false);
    let inner = block.inner(area);
    frame.render_widget(block, area);

    let rows = if state.auto_chop_enabled && inner.height >= 2 {
        Layout::vertical([Constraint::Fill(1), Constraint::Length(1)]).split(inner)
    } else {
        Layout::vertical([Constraint::Fill(1)]).split(inner)
    };

    let slice_ratios: &[f32] = if state.auto_chop_enabled
        && state.cached_slice_path.as_ref() == Some(&sample.source_path)
    {
        &state.cached_slice_ratios
    } else {
        &[]
    };

    if rows[0].height > 0 {
        hit_areas.waveform = Some(rows[0]);
        frame.render_widget(
            WaveformWidget::new(
                &sample.waveform_overview,
                preview_player.is_playing(),
                preview_player.progress(),
                slice_ratios,
                theme,
            ),
            rows[0],
        );
    }

    if state.auto_chop_enabled && rows.len() > 1 && rows[1].height > 0 {
        let mode_str = if state.chop_even_grid {
            "Even Grid".to_string()
        } else {
            format!("Transient ({:.2})", state.chop_sensitivity)
        };
        let status_str = if state.slices_loading {
            "calculating…".to_string()
        } else {
            let cnt = if state.cached_slice_path.as_ref() == Some(&sample.source_path) {
                state.cached_slice_frames.len()
            } else {
                state.chop_slice_count
            };
            format!("{cnt} slices")
        };
        frame.render_widget(
            Paragraph::new(Line::from(vec![
                Span::styled(
                    format!("Auto-Chop: {status_str}"),
                    Style::default().fg(theme.info).add_modifier(Modifier::BOLD),
                ),
                Span::styled(
                    format!(" · {mode_str} · "),
                    Style::default().fg(theme.fg_secondary),
                ),
                theme.key_span("[/]"),
                theme.label_span(" count  "),
                theme.key_span("g"),
                theme.label_span(" mode  "),
                theme.key_span("-/+"),
                theme.label_span(" sens  "),
                theme.key_span("X"),
                theme.label_span(" export slices"),
            ])),
            rows[1],
        );
    }
}

/// Renders the centered Conform & Export modal opened with `w` on Sample Crate.
pub fn render_export_modal(frame: &mut Frame, area: Rect, state: &CrateState, theme: &Theme) {
    let w = 58.min(area.width.saturating_sub(2)).max(24);
    let h = 13.min(area.height.saturating_sub(2)).max(9);
    let popup = Rect {
        x: area.x + (area.width.saturating_sub(w)) / 2,
        y: area.y + (area.height.saturating_sub(h)) / 2,
        width: w,
        height: h,
    };

    frame.render_widget(Clear, popup);
    let block = theme.modal_block("CONFORM & SD EXPORT (48kHz / 16-BIT)");
    let inner = block.inner(popup);
    frame.render_widget(block, popup);

    let rows = Layout::vertical([
        Constraint::Length(1),
        Constraint::Fill(1),
        Constraint::Length(1),
    ])
    .split(inner);

    // Top SD destination summary
    let clean_kit = sanitize_display(&state.target_folder_name);
    let target_line = match &state.detected_sd {
        Some(sd) => {
            let ro = if sd.is_read_only { " [READ-ONLY]" } else { "" };
            let dup = if sd.existing_kits.contains(&state.target_folder_name) {
                " [exists]"
            } else {
                ""
            };
            format!(
                "SD: {} ({}) -> {}/{clean_kit}/{ro}{dup}",
                sanitize_display(&sd.label),
                sd.free_space_formatted(),
                sanitize_display(&sd.relative_import_path())
            )
        }
        None => format!("No SD mounted -> IMPORT/{clean_kit}/ (press B to choose folder)"),
    };
    if rows[0].height > 0 {
        frame.render_widget(
            Paragraph::new(Span::styled(
                truncate_display(&target_line, rows[0].width as usize),
                Style::default().fg(if state.detected_sd.is_some() {
                    theme.ok
                } else {
                    theme.warn
                }),
            )),
            rows[0],
        );
    }

    // Parameter list
    let is_editing_kit = state.input_mode == CrateInputMode::EditingKitName;
    let kit_val = if is_editing_kit {
        format!("{clean_kit}█")
    } else {
        clean_kit
    };
    let toggle_str = |b: bool| if b { "[x] On" } else { "[ ] Off" };

    let items = vec![
        export_list_row(
            state.export_focus == ExportField::KitName,
            "Kit Name",
            &kit_val,
            theme,
        ),
        export_list_row(
            state.export_focus == ExportField::Normalize,
            "Normalize",
            &format!("{} (-0.5 dBFS)", toggle_str(state.options.normalize_peak)),
            theme,
        ),
        export_list_row(
            state.export_focus == ExportField::TrimSilence,
            "Trim Start",
            toggle_str(state.options.trim_start_silence),
            theme,
        ),
        export_list_row(
            state.export_focus == ExportField::MicroFades,
            "De-Click",
            toggle_str(state.options.micro_fades),
            theme,
        ),
        export_list_row(
            state.export_focus == ExportField::TpdfDither,
            "TPDF Dither",
            toggle_str(state.options.tpdf_dither),
            theme,
        ),
        export_list_row(
            state.export_focus == ExportField::PadPrefix,
            "Pad Prefix",
            &format!("{} (01-16)", toggle_str(state.options.pad_numbered)),
            theme,
        ),
        {
            let sel = state.export_focus == ExportField::StartExport;
            let prefix = if sel { "▸ " } else { "  " };
            let can = state.can_export();
            let text = if can {
                format!(
                    "Write {} WAVs to SD now (Enter)",
                    state.staged_samples.len()
                )
            } else if state.detected_sd.is_none() {
                "Blocked: mount or browse SD folder first".to_string()
            } else {
                "Blocked: stage samples or unlock SD".to_string()
            };
            ListItem::new(Line::from(vec![
                Span::styled(prefix, Style::default().fg(theme.accent)),
                Span::styled(
                    text,
                    Style::default()
                        .fg(if can { theme.accent } else { theme.fg_muted })
                        .add_modifier(Modifier::BOLD),
                ),
            ]))
        },
    ];

    let mut list_state = ListState::default();
    list_state.select(Some(state.export_focus.index()));
    let list = List::new(items).highlight_style(theme.selected_row_style(true));
    frame.render_stateful_widget(list, rows[1], &mut list_state);

    if rows[2].height > 0 {
        frame.render_widget(
            Paragraph::new(Line::from(vec![
                theme.key_span("j/k"),
                theme.label_span(" select  "),
                theme.key_span("Space/Enter"),
                theme.label_span(" toggle/write  "),
                theme.key_span("e"),
                theme.label_span(" rename  "),
                theme.key_span("Esc"),
                theme.label_span(" close"),
            ])),
            rows[2],
        );
    }
}

fn export_list_row<'a>(selected: bool, label: &str, value: &str, theme: &Theme) -> ListItem<'a> {
    let prefix = if selected { "▸ " } else { "  " };
    ListItem::new(Line::from(vec![
        Span::styled(
            prefix,
            Style::default()
                .fg(theme.accent)
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled(
            format!("{label:<13}"),
            Style::default().fg(if selected {
                theme.fg
            } else {
                theme.fg_secondary
            }),
        ),
        Span::styled(value.to_string(), Style::default().fg(theme.info)),
    ]))
}
