//! Sample Crate TUI state, transitions, and pure renderer.
//!
//! Uses stable `selected_path: Option<PathBuf>` identity across filtering, reordering,
//! and deletion, and keeps all decoding, slicing, file dialogs, and SD I/O off the UI thread.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use parking_lot::{Mutex, RwLock};
use ratatui::Frame;
use ratatui::layout::{Alignment, Constraint, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Cell, Gauge, Paragraph, Row, Table, TableState};

use crate::audio::PreviewPlayer;
use crate::sample_crate::conformer::{DecodedAudio, decode_audio_file, export_conformed_wav};
use crate::sample_crate::model::{ConformOptions, SdCardInfo, StagedSample, UnmountedCard};
use crate::ui::app::HitAreas;
use crate::ui::theme::{Theme, sanitize_display};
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

/// Text-input focus states inside the Sample Crate tab.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CrateInputMode {
    #[default]
    Normal,
    EditingFilter,
    EditingKitName,
}

/// Pure state container for the Sample Crate tab.
pub struct CrateState {
    pub staged_samples: Vec<StagedSample>,
    pub decoded_cache: Arc<RwLock<HashMap<PathBuf, DecodedAudio>>>,
    pub selected_path: Option<PathBuf>,
    pub input_mode: CrateInputMode,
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
        Self {
            staged_samples: Vec::new(),
            decoded_cache: Arc::new(RwLock::new(HashMap::new())),
            selected_path: None,
            input_mode: CrateInputMode::Normal,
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
}

impl CrateState {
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

/// Pure render function for Sample Crate — never mutates domain state or performs I/O.
pub fn render_crate_view(
    frame: &mut Frame,
    area: Rect,
    state: &CrateState,
    table_state: &mut TableState,
    preview_player: &PreviewPlayer,
    theme: &Theme,
    hit_areas: &mut HitAreas,
) {
    hit_areas.sample_table = None;
    hit_areas.waveform = None;

    if area.width < 12 || area.height < 6 {
        return;
    }

    let export_progress = state.export_status.lock().clone();
    let selected_sample = state.selected_sample();

    let waveform_h: u16 = if selected_sample.is_none() || area.height < 16 {
        0
    } else if area.height < 22 {
        5
    } else if state.auto_chop_enabled {
        9
    } else {
        7
    };

    let export_h = 8.min(area.height.saturating_sub(4).max(4));
    let chunks = Layout::vertical([
        Constraint::Fill(1),
        Constraint::Length(waveform_h),
        Constraint::Length(export_h),
    ])
    .split(area);

    render_staging_deck(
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
        render_waveform_deck(
            frame,
            chunks[1],
            state,
            sample,
            preview_player,
            theme,
            hit_areas,
        );
    }

    render_export_deck(frame, chunks[2], state, &export_progress, theme);
}

fn render_staging_deck(
    frame: &mut Frame,
    area: Rect,
    state: &CrateState,
    table_state: &mut TableState,
    preview_player: &PreviewPlayer,
    theme: &Theme,
    hit_areas: &mut HitAreas,
) {
    let count = state.staged_samples.len();
    let title = if state.ingesting_count > 0 {
        format!("STAGED SAMPLES ({count}) • STAGING...")
    } else {
        format!("STAGED SAMPLES & AUDITION ({count})")
    };
    let focused = state.input_mode == CrateInputMode::EditingFilter
        || state.input_mode == CrateInputMode::Normal;
    let block = theme.rack_block(&title, focused);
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
                Style::default().fg(theme.fg).add_modifier(Modifier::BOLD),
            )),
            Line::from(Span::styled(
                "Conforms to 48kHz / 16-bit PCM WAV • Preserves Mono Polyphony",
                Style::default().fg(theme.fg_secondary),
            )),
            Line::from(""),
            Line::from(vec![
                theme.key_span("a"),
                theme.label_span(" Add Files   "),
                theme.key_span("A"),
                theme.label_span(" Add Folder   "),
                Span::styled(
                    "or drag & drop audio files onto terminal",
                    Style::default().fg(theme.fg_muted),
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

    let toolbar_split = if show_filter_bar {
        Layout::vertical([Constraint::Length(1), Constraint::Length(1)]).split(rows[0])
    } else {
        Layout::vertical([Constraint::Length(1)]).split(rows[0])
    };

    if toolbar_split[0].height > 0 {
        frame.render_widget(
            Paragraph::new(Line::from(vec![
                theme.key_span("a"),
                theme.label_span(" +Files  "),
                theme.key_span("A"),
                theme.label_span(" +Folder  "),
                theme.key_span("/"),
                theme.label_span(" Filter  "),
                theme.key_span("Ctrl+↑/↓"),
                theme.label_span(" Reorder  "),
                theme.key_span("Del"),
                theme.label_span(" Remove  "),
                theme.key_span("C"),
                theme.label_span(" Clear"),
            ])),
            toolbar_split[0],
        );
    }

    if show_filter_bar && toolbar_split.len() > 1 && toolbar_split[1].height > 0 {
        let is_editing = state.input_mode == CrateInputMode::EditingFilter;
        let cursor = if is_editing { "█" } else { "" };
        frame.render_widget(
            Paragraph::new(Line::from(vec![
                Span::styled("FILTER: ", Style::default().fg(theme.accent_alt)),
                Span::styled(
                    format!("{}{}", sanitize_display(&state.search_filter), cursor),
                    Style::default().fg(theme.fg).bg(theme.well),
                ),
                Span::raw("  "),
                theme.key_span(if is_editing { "Enter/Esc" } else { "Esc" }),
                theme.label_span(if is_editing { " Done" } else { " Clear filter" }),
            ])),
            toolbar_split[1],
        );
    }

    let visible_indices = state.filtered_indices();
    let selected_orig = state.selected_index();
    let selected_vis_pos =
        selected_orig.and_then(|sel| visible_indices.iter().position(|&idx| idx == sel));
    table_state.select(selected_vis_pos);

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

        let row_style = if is_curr {
            Style::default()
                .bg(theme.row_highlight)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().bg(theme.surface)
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
            .fg(theme.fg_muted)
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
    .highlight_style(
        Style::default()
            .bg(theme.row_highlight)
            .add_modifier(Modifier::BOLD),
    );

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

fn render_waveform_deck(
    frame: &mut Frame,
    area: Rect,
    state: &CrateState,
    sample: &StagedSample,
    preview_player: &PreviewPlayer,
    theme: &Theme,
    hit_areas: &mut HitAreas,
) {
    let block = theme.rack_block("WAVEFORM & AUTO-CHOP", false);
    let inner = block.inner(area);
    frame.render_widget(block, area);

    let rows = if state.auto_chop_enabled && inner.height >= 3 {
        Layout::vertical([
            Constraint::Length(1),
            Constraint::Fill(1),
            Constraint::Length(1),
        ])
        .split(inner)
    } else {
        Layout::vertical([Constraint::Length(1), Constraint::Fill(1)]).split(inner)
    };

    let (chop_label, chop_col) = if state.auto_chop_enabled {
        if state.slices_loading {
            ("CALC...", theme.warn)
        } else {
            ("ON", theme.info)
        }
    } else {
        ("OFF", theme.fg_muted)
    };

    if rows[0].height > 0 {
        let clean_name = sanitize_display(&sample.clean_name);
        frame.render_widget(
            Paragraph::new(Line::from(vec![
                Span::styled(
                    format!("{clean_name}.wav"),
                    Style::default().fg(theme.fg).add_modifier(Modifier::BOLD),
                ),
                Span::styled(
                    format!(
                        "  {} | {} | {}Hz | {}ch",
                        sample.peak_db_formatted(),
                        sample.duration_formatted(),
                        sample.sample_rate,
                        sample.channels,
                    ),
                    Style::default().fg(theme.fg_muted),
                ),
                Span::raw("   "),
                theme.key_span("Space"),
                theme.label_span(if preview_player.is_playing() {
                    " Stop  "
                } else {
                    " Play  "
                }),
                theme.key_span("h"),
                Span::styled(
                    format!(" Auto-Chop [{chop_label}]"),
                    Style::default().fg(chop_col).add_modifier(Modifier::BOLD),
                ),
            ])),
            rows[0],
        );
    }

    let slice_ratios: &[f32] = if state.auto_chop_enabled
        && state.cached_slice_path.as_ref() == Some(&sample.source_path)
    {
        &state.cached_slice_ratios
    } else {
        &[]
    };

    if rows[1].height > 0 {
        hit_areas.waveform = Some(rows[1]);
        frame.render_widget(
            WaveformWidget::new(
                &sample.waveform_overview,
                preview_player.is_playing(),
                preview_player.progress(),
                slice_ratios,
                theme,
            ),
            rows[1],
        );
    }

    if state.auto_chop_enabled && rows.len() > 2 && rows[2].height > 0 {
        let mode_label = if state.chop_even_grid {
            "Even Grid".to_string()
        } else {
            format!("Transient (Sens {:.2})", state.chop_sensitivity)
        };
        let slice_cnt = if state.cached_slice_path.as_ref() == Some(&sample.source_path) {
            state.cached_slice_frames.len()
        } else {
            state.chop_slice_count
        };
        let mut chop_spans = vec![
            Span::styled(
                "SLICES: ",
                Style::default().fg(theme.info).add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                format!("[{}] ", state.chop_slice_count),
                Style::default().fg(theme.fg).add_modifier(Modifier::BOLD),
            ),
            theme.key_span("[/]"),
            theme.label_span(" Count  "),
            theme.key_span("g"),
            Span::styled(
                format!(" {mode_label}  "),
                Style::default().fg(theme.fg_secondary),
            ),
        ];
        if !state.chop_even_grid {
            chop_spans.push(theme.key_span("-/+"));
            chop_spans.push(theme.label_span(" Sens  "));
        }
        chop_spans.push(theme.key_span("X"));
        chop_spans.push(Span::styled(
            format!(" Export {slice_cnt} Slices"),
            Style::default()
                .fg(theme.accent)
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
    theme: &Theme,
) {
    let clean_kit = sanitize_display(&state.target_folder_name);
    let target_prefix = state.detected_sd.as_ref().map_or_else(
        || format!("IMPORT/{clean_kit}/"),
        |sd| {
            format!(
                "{}/{clean_kit}/",
                sanitize_display(&sd.relative_import_path())
            )
        },
    );

    let is_editing_kit = state.input_mode == CrateInputMode::EditingKitName;
    let block = theme.rack_block("CONFORM & SD EXPORT (16-BIT / 48kHz WAV)", is_editing_kit);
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
    if rows[0].height > 0 {
        let is_dup = state
            .detected_sd
            .as_ref()
            .is_some_and(|sd| sd.existing_kits.contains(&state.target_folder_name));
        let cursor = if is_editing_kit { "█" } else { "" };
        let mut kit_spans = vec![
            Span::styled("TARGET KIT: ", Style::default().fg(theme.fg_muted)),
            Span::styled(
                format!("{target_prefix}{cursor}"),
                Style::default().fg(theme.fg).add_modifier(Modifier::BOLD),
            ),
            Span::raw("  "),
            theme.key_span(if is_editing_kit { "Enter/Esc" } else { "e" }),
            theme.label_span(if is_editing_kit { " Done" } else { " Rename" }),
        ];
        if is_dup {
            kit_spans.push(Span::styled(
                "  [Folder Exists]",
                Style::default().fg(theme.warn),
            ));
        }
        frame.render_widget(Paragraph::new(Line::from(kit_spans)), rows[0]);
    }

    // Row 1: Audio DSP checkboxes
    let dsp_toggle = |key: &str, label: &str, active: bool| -> Vec<Span<'static>> {
        let (box_str, col) = if active {
            ("[x]", theme.ok)
        } else {
            ("[ ]", theme.fg_muted)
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
                    .fg(theme.accent_alt)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                format!(" {label}  "),
                Style::default().fg(theme.fg_secondary),
            ),
        ]
    };

    if rows[1].height > 0 {
        let mut row1_spans = vec![Span::styled(
            "AUDIO DSP:  ",
            Style::default().fg(theme.fg_muted),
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
    }

    // Row 2: Pad Order + Storage Diagnostics
    if rows[2].height > 0 {
        let mut row2_spans = vec![Span::styled(
            "PAD ORDER:  ",
            Style::default().fg(theme.fg_muted),
        )];
        row2_spans.extend(dsp_toggle("p", "Prefix 01-16", state.options.pad_numbered));

        if let Some(ref sd) = state.detected_sd
            && sd.is_read_only
        {
            row2_spans.push(Span::styled(
                "  [SD LOCKED - FLIP WRITE LOCK SWITCH]",
                Style::default().fg(theme.err).add_modifier(Modifier::BOLD),
            ));
        }
        frame.render_widget(Paragraph::new(Line::from(row2_spans)), rows[2]);
    }

    // Row 4: Export Action / Progress Gauge
    if rows[4].height > 0 {
        match export_progress {
            ExportProgress::Exporting {
                current,
                total,
                current_name,
            } => {
                let ratio = (*current as f64 / (*total).max(1) as f64).clamp(0.0, 1.0);
                let clean_item = sanitize_display(current_name);
                let gauge = Gauge::default()
                    .ratio(ratio)
                    .gauge_style(Style::default().fg(theme.accent).bg(theme.well))
                    .label(format!(
                        "Conforming {current}/{total}: {clean_item}   [Esc] Cancel"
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
                    theme.active_pill_style()
                } else {
                    Style::default().fg(theme.fg_muted).bg(theme.well)
                };

                frame.render_widget(
                    Paragraph::new(Line::from(Span::styled(btn_label, btn_style))),
                    rows[4],
                );
            }
        }
    }

    // Row 5: Status Message
    if rows[5].height > 0
        && let Some((ref msg, is_err)) = state.status_message
    {
        frame.render_widget(
            Paragraph::new(Line::from(Span::styled(
                sanitize_display(msg),
                Style::default().fg(if is_err { theme.err } else { theme.ok }),
            ))),
            rows[5],
        );
    }
}
