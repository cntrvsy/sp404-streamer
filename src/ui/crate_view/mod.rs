//! Sample Crate TEA state model (`Browser` + `Staged` + Auto-Chop + Export state).
//!
//! Pure UI rendering lives in [`render`].

mod render;

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;

use parking_lot::{Mutex, RwLock};

use crate::audio::PreviewPlayer;
use crate::sample_crate::conformer::{DecodedAudio, decode_audio_file, export_conformed_wav};
use crate::sample_crate::model::{ConformOptions, SdCardInfo, StagedSample, UnmountedCard};
use crate::ui::file_browser::{BrowserFilter, FileBrowserState};
use crate::ui::worker::UiEffect;

pub use render::{render_crate_view, render_export_modal};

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

    pub fn execute_export(&self) {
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

        let status_for_spawn_err = Arc::clone(&export_status);
        let spawn_res = thread::Builder::new()
            .name("sp404-crate-export".into())
            .spawn(move || {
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

        if let Err(e) = spawn_res {
            *status_for_spawn_err.lock() =
                ExportProgress::Error(format!("Failed to start export thread: {e}"));
        }
    }
}
