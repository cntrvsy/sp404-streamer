//! Keyboard, mouse, and paste input handlers for `Sp404TuiApp`.

use std::path::PathBuf;
use std::sync::atomic::Ordering;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use ratatui::layout::Rect;

use crate::audio::command::AudioCommand;
use crate::ui::crate_view::{CrateInputMode, CratePane, ExportField};
use crate::ui::file_browser::is_supported_image;
use crate::ui::screen_view::OledParam;
use crate::ui::stream_view::StreamItem;
use crate::ui::theme::sanitize_display;
use crate::ui::worker::{LogLevel, UiEffect, is_supported_audio_extension};

use super::{ActiveModal, AppTab, PickerPurpose, Sp404TuiApp};

impl Sp404TuiApp {
    pub fn handle_key(&mut self, key: KeyEvent) {
        if key.modifiers.contains(KeyModifiers::CONTROL)
            && matches!(key.code, KeyCode::Char('c') | KeyCode::Char('C'))
        {
            self.crate_state
                .export_cancel_flag
                .store(true, Ordering::Relaxed);
            self.should_quit = true;
            return;
        }

        if key.code == KeyCode::F(2) {
            self.pending_toggle_mouse = true;
            return;
        }

        if self.active_modal != ActiveModal::None {
            self.handle_modal_key(key);
            return;
        }

        if self.current_tab == AppTab::SampleCrate
            && self.crate_state.input_mode != CrateInputMode::Normal
        {
            self.handle_crate_text_input(key);
            return;
        }

        if key.code == KeyCode::Esc && self.crate_state.export_status.lock().is_exporting() {
            self.crate_state
                .export_cancel_flag
                .store(true, Ordering::Relaxed);
            return;
        }

        // Global keys (only when no modal and no text input active)
        match key.code {
            KeyCode::Char('1') => {
                self.current_tab = AppTab::StreamHud;
                return;
            }
            KeyCode::Char('2') => {
                self.current_tab = AppTab::SampleCrate;
                return;
            }
            KeyCode::Char('3') => {
                self.current_tab = AppTab::OledStudio;
                return;
            }
            KeyCode::Tab => {
                if self.current_tab == AppTab::SampleCrate {
                    self.crate_state.active_pane = self.crate_state.active_pane.toggle();
                } else {
                    self.current_tab = self.current_tab.next();
                }
                return;
            }
            KeyCode::BackTab => {
                self.current_tab = self.current_tab.prev();
                return;
            }
            KeyCode::Char('?') => {
                self.active_modal = ActiveModal::Help;
                return;
            }
            KeyCode::Char('L') => {
                self.log_scroll = 0;
                self.active_modal = ActiveModal::EventLog;
                return;
            }
            KeyCode::Char('q') => {
                self.should_quit = true;
                return;
            }
            KeyCode::Char('M') => {
                if let Some(unmounted) = self.crate_state.unmounted_cards.first() {
                    self.worker
                        .send(UiEffect::MountSd(unmounted.device_node.clone()));
                } else {
                    self.push_log(LogLevel::Warn, "No unmounted card candidate found");
                }
                return;
            }
            KeyCode::Char('E') => {
                if let Some(ref sd) = self.crate_state.detected_sd {
                    self.crate_state
                        .export_cancel_flag
                        .store(true, Ordering::Relaxed);
                    self.worker.send(UiEffect::EjectSd {
                        mount: sd.mount_path.clone(),
                        dev: sd.device_node.clone(),
                    });
                }
                return;
            }
            KeyCode::Char('B') => {
                self.open_file_picker(PickerPurpose::SdMountFolder);
                return;
            }
            KeyCode::Char('R') => {
                self.worker.send(UiEffect::ScanSd);
                self.push_log(LogLevel::Info, "Rescanning SD storage devices…");
                return;
            }
            _ => {}
        }

        match self.current_tab {
            AppTab::StreamHud => self.handle_stream_key(key),
            AppTab::SampleCrate => self.handle_crate_key(key),
            AppTab::OledStudio => self.handle_screen_key(key),
        }
    }

    fn handle_modal_key(&mut self, key: KeyEvent) {
        match self.active_modal {
            ActiveModal::None => {}
            ActiveModal::Help => {
                if matches!(
                    key.code,
                    KeyCode::Esc | KeyCode::Char('?') | KeyCode::Char('q')
                ) {
                    self.active_modal = ActiveModal::None;
                }
            }
            ActiveModal::HardwareGuide => {
                if matches!(
                    key.code,
                    KeyCode::Esc | KeyCode::Char('g') | KeyCode::Char('q')
                ) {
                    self.active_modal = ActiveModal::None;
                }
            }
            ActiveModal::ConfirmClearCrate => match key.code {
                KeyCode::Char('y') | KeyCode::Char('Y') | KeyCode::Enter => {
                    let count = self.crate_state.staged_samples.len();
                    self.crate_state.clear_all(&self.preview_player);
                    self.push_log(LogLevel::Warn, format!("Cleared {count} staged samples"));
                    self.active_modal = ActiveModal::None;
                }
                KeyCode::Char('n') | KeyCode::Char('N') | KeyCode::Esc | KeyCode::Char('q') => {
                    self.active_modal = ActiveModal::None;
                }
                _ => {}
            },
            ActiveModal::EventLog => match key.code {
                KeyCode::Up | KeyCode::Char('k') => {
                    self.log_scroll = self.log_scroll.saturating_add(1).min(self.event_log.len());
                }
                KeyCode::Down | KeyCode::Char('j') => {
                    self.log_scroll = self.log_scroll.saturating_sub(1);
                }
                KeyCode::Esc | KeyCode::Char('L') | KeyCode::Char('q') => {
                    self.active_modal = ActiveModal::None;
                }
                _ => {}
            },
            ActiveModal::ExportCrate => self.handle_export_modal_key(key),
            ActiveModal::FilePicker(purpose) => self.handle_file_picker_key(key, purpose),
        }
    }

    fn handle_export_modal_key(&mut self, key: KeyEvent) {
        if self.crate_state.input_mode == CrateInputMode::EditingKitName {
            self.handle_crate_text_input(key);
            return;
        }
        match key.code {
            KeyCode::Esc | KeyCode::Char('q') => {
                self.active_modal = ActiveModal::None;
            }
            KeyCode::Down | KeyCode::Char('j') => {
                self.crate_state.export_focus = self.crate_state.export_focus.next();
            }
            KeyCode::Up | KeyCode::Char('k') => {
                self.crate_state.export_focus = self.crate_state.export_focus.prev();
            }
            KeyCode::Char('e') => {
                self.crate_state.export_focus = ExportField::KitName;
                self.crate_state.input_mode = CrateInputMode::EditingKitName;
            }
            KeyCode::Char('B') => {
                self.open_file_picker(PickerPurpose::SdMountFolder);
            }
            KeyCode::Char(' ')
            | KeyCode::Enter
            | KeyCode::Left
            | KeyCode::Right
            | KeyCode::Char('h')
            | KeyCode::Char('l') => match self.crate_state.export_focus {
                ExportField::KitName => {
                    if matches!(key.code, KeyCode::Enter | KeyCode::Char(' ')) {
                        self.crate_state.input_mode = CrateInputMode::EditingKitName;
                    }
                }
                ExportField::Normalize => {
                    self.crate_state.options.normalize_peak =
                        !self.crate_state.options.normalize_peak;
                }
                ExportField::TrimSilence => {
                    self.crate_state.options.trim_start_silence =
                        !self.crate_state.options.trim_start_silence;
                }
                ExportField::MicroFades => {
                    self.crate_state.options.micro_fades = !self.crate_state.options.micro_fades;
                }
                ExportField::TpdfDither => {
                    self.crate_state.options.tpdf_dither = !self.crate_state.options.tpdf_dither;
                }
                ExportField::PadPrefix => {
                    self.crate_state.options.pad_numbered = !self.crate_state.options.pad_numbered;
                }
                ExportField::StartExport => {
                    if matches!(key.code, KeyCode::Enter | KeyCode::Char(' '))
                        && self.crate_state.can_export()
                    {
                        self.crate_state.execute_export();
                        self.active_modal = ActiveModal::None;
                    }
                }
            },
            _ => {}
        }
    }

    fn handle_file_picker_key(&mut self, key: KeyEvent, purpose: PickerPurpose) {
        match key.code {
            KeyCode::Esc | KeyCode::Char('q') => {
                self.modal_browser = None;
                self.active_modal = ActiveModal::None;
            }
            KeyCode::Down | KeyCode::Char('j') => {
                if let Some(ref mut b) = self.modal_browser {
                    b.move_down();
                }
            }
            KeyCode::Up | KeyCode::Char('k') => {
                if let Some(ref mut b) = self.modal_browser {
                    b.move_up();
                }
            }
            KeyCode::Left | KeyCode::Char('h') | KeyCode::Backspace => {
                if let Some(ref mut b) = self.modal_browser {
                    b.go_parent();
                }
            }
            KeyCode::Char('.') => {
                if let Some(ref mut b) = self.modal_browser {
                    b.toggle_hidden();
                }
            }
            KeyCode::Right | KeyCode::Char('l') => {
                if let Some(ref mut b) = self.modal_browser
                    && let Some(file_path) = b.enter_selected()
                    && purpose == PickerPurpose::OledImage
                {
                    self.worker.send(UiEffect::LoadOledFile(file_path));
                    self.modal_browser = None;
                    self.active_modal = ActiveModal::None;
                }
            }
            KeyCode::Char('s') => {
                if matches!(
                    purpose,
                    PickerPurpose::OledExportDir | PickerPurpose::SdMountFolder
                ) && let Some(ref b) = self.modal_browser
                {
                    let dir = b
                        .selected_entry()
                        .filter(|e| e.is_dir)
                        .map_or_else(|| b.current_dir.clone(), |e| e.path.clone());
                    self.apply_picked_directory(purpose, dir);
                }
            }
            KeyCode::Enter | KeyCode::Char(' ') => {
                let picked_file = self.modal_browser.as_mut().and_then(|b| b.enter_selected());
                if let Some(path) = picked_file
                    && purpose == PickerPurpose::OledImage
                {
                    self.worker.send(UiEffect::LoadOledFile(path));
                    self.modal_browser = None;
                    self.active_modal = ActiveModal::None;
                } else if matches!(
                    purpose,
                    PickerPurpose::OledExportDir | PickerPurpose::SdMountFolder
                ) && key.code == KeyCode::Char(' ')
                    && let Some(ref b) = self.modal_browser
                {
                    let dir = b.current_dir.clone();
                    self.apply_picked_directory(purpose, dir);
                }
            }
            _ => {}
        }
    }

    fn apply_picked_directory(&mut self, purpose: PickerPurpose, dir: PathBuf) {
        match purpose {
            PickerPurpose::OledExportDir => {
                self.worker.send(UiEffect::ExportOledToDir {
                    frames: self.screen_state.mono_frames.clone(),
                    dir,
                    target: self.screen_state.export_target,
                });
            }
            PickerPurpose::SdMountFolder => {
                self.worker.send(UiEffect::SelectSdFolder(dir));
            }
            PickerPurpose::OledImage => {}
        }
        self.modal_browser = None;
        self.active_modal = ActiveModal::None;
    }

    fn handle_crate_text_input(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Enter | KeyCode::Esc => {
                if key.code == KeyCode::Esc
                    && self.crate_state.input_mode == CrateInputMode::EditingFilter
                {
                    self.crate_state.search_filter.clear();
                }
                self.crate_state.input_mode = CrateInputMode::Normal;
            }
            KeyCode::Backspace => match self.crate_state.input_mode {
                CrateInputMode::EditingFilter => {
                    self.crate_state.search_filter.pop();
                }
                CrateInputMode::EditingKitName => {
                    self.crate_state.target_folder_name.pop();
                }
                CrateInputMode::Normal => {}
            },
            KeyCode::Char(c) if !key.modifiers.contains(KeyModifiers::CONTROL) => {
                match self.crate_state.input_mode {
                    CrateInputMode::EditingFilter => {
                        self.crate_state.search_filter.push(c);
                    }
                    CrateInputMode::EditingKitName => {
                        if self.crate_state.target_folder_name.len() < 16
                            && !matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|')
                        {
                            self.crate_state.target_folder_name.push(c);
                        }
                    }
                    CrateInputMode::Normal => {}
                }
            }
            _ => {}
        }
    }

    fn handle_stream_key(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Up | KeyCode::Char('k') => self.stream_focus = self.stream_focus.prev(),
            KeyCode::Down | KeyCode::Char('j') => self.stream_focus = self.stream_focus.next(),
            KeyCode::Left | KeyCode::Char('h') => match self.stream_focus {
                StreamItem::Gain => self.adjust_gain(-5.0),
                StreamItem::Sink => self.cycle_sink(-1),
                StreamItem::Speakers => self.toggle_speakers(),
                StreamItem::ResetClip => self.reset_clips(),
            },
            KeyCode::Right | KeyCode::Char('l') => match self.stream_focus {
                StreamItem::Gain => self.adjust_gain(5.0),
                StreamItem::Sink => self.cycle_sink(1),
                StreamItem::Speakers => self.toggle_speakers(),
                StreamItem::ResetClip => self.reset_clips(),
            },
            KeyCode::Char('0') => {
                self.volume_percent = 100.0;
                self.state.set_monitor_gain(1.0);
            }
            KeyCode::Char('m') => self.toggle_speakers(),
            KeyCode::Char(' ') | KeyCode::Enter => match self.stream_focus {
                StreamItem::Gain => {}
                StreamItem::Sink => self.cycle_sink(1),
                StreamItem::Speakers => self.toggle_speakers(),
                StreamItem::ResetClip => self.reset_clips(),
            },
            KeyCode::Char('s') => self.cycle_sink(1),
            KeyCode::Char('r') => {
                let _ = self.command_sender.send(AudioCommand::RefreshSinks);
            }
            KeyCode::Char('c') => self.reset_clips(),
            _ => {}
        }
    }

    fn handle_crate_key(&mut self, key: KeyEvent) {
        if key.code == KeyCode::Char('w') {
            self.active_modal = ActiveModal::ExportCrate;
            return;
        }
        if key.code == KeyCode::Char('O') {
            self.worker.send(UiEffect::PickNativeAudioFiles {
                start_dir: self.crate_state.browser.current_dir.clone(),
                max_name_len: self.crate_state.options.max_name_len,
            });
            return;
        }
        if key.code == KeyCode::Char('A') {
            self.worker.send(UiEffect::PickNativeAudioFolder {
                start_dir: self.crate_state.browser.current_dir.clone(),
                max_name_len: self.crate_state.options.max_name_len,
            });
            return;
        }

        match self.crate_state.active_pane {
            CratePane::Browser => match key.code {
                KeyCode::Down | KeyCode::Char('j') => self.crate_state.browser.move_down(),
                KeyCode::Up | KeyCode::Char('k') => self.crate_state.browser.move_up(),
                KeyCode::Left | KeyCode::Char('h') | KeyCode::Backspace => {
                    self.crate_state.browser.go_parent();
                }
                KeyCode::Char('.') => self.crate_state.browser.toggle_hidden(),
                KeyCode::Right | KeyCode::Char('l') | KeyCode::Enter => {
                    if let Some(file_path) = self.crate_state.browser.enter_selected() {
                        self.worker.send(UiEffect::IngestAudioPaths {
                            paths: vec![file_path],
                            max_name_len: self.crate_state.options.max_name_len,
                        });
                    }
                }
                KeyCode::Char('a') => {
                    if let Some(entry) = self.crate_state.browser.selected_entry() {
                        self.worker.send(UiEffect::IngestAudioPaths {
                            paths: vec![entry.path.clone()],
                            max_name_len: self.crate_state.options.max_name_len,
                        });
                    }
                }
                KeyCode::Char(' ') => {
                    if self.preview_player.is_playing() {
                        self.preview_player.stop();
                    } else if let Some(entry) = self.crate_state.browser.selected_entry()
                        && !entry.is_dir
                    {
                        self.worker.send(UiEffect::DecodeAndAudition {
                            path: entry.path.clone(),
                            seek_ratio: None,
                        });
                    }
                }
                _ => {}
            },
            CratePane::Staged => {
                let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
                match key.code {
                    KeyCode::Up | KeyCode::Char('k') => {
                        if ctrl {
                            self.crate_state.move_selected_up();
                        } else {
                            self.crate_state.select_prev();
                            if let Some(eff) = self.crate_state.request_slices_if_needed() {
                                self.worker.send(eff);
                            }
                        }
                    }
                    KeyCode::Down | KeyCode::Char('j') => {
                        if ctrl {
                            self.crate_state.move_selected_down();
                        } else {
                            self.crate_state.select_next();
                            if let Some(eff) = self.crate_state.request_slices_if_needed() {
                                self.worker.send(eff);
                            }
                        }
                    }
                    KeyCode::Left => {
                        self.crate_state.active_pane = CratePane::Browser;
                    }
                    KeyCode::Char(' ') => {
                        if self.preview_player.is_playing() {
                            self.preview_player.stop();
                        } else if let Some(sample) = self.crate_state.selected_sample() {
                            self.worker.send(UiEffect::DecodeAndAudition {
                                path: sample.source_path.clone(),
                                seek_ratio: None,
                            });
                        }
                    }
                    KeyCode::Delete | KeyCode::Backspace | KeyCode::Char('x') => {
                        self.crate_state.remove_selected(&self.preview_player);
                        if let Some(eff) = self.crate_state.request_slices_if_needed() {
                            self.worker.send(eff);
                        }
                    }
                    KeyCode::Esc => {
                        if !self.crate_state.search_filter.is_empty() {
                            self.crate_state.search_filter.clear();
                        }
                    }
                    KeyCode::Char('/') => {
                        self.crate_state.input_mode = CrateInputMode::EditingFilter;
                    }
                    KeyCode::Char('C') => {
                        if !self.crate_state.staged_samples.is_empty() {
                            self.active_modal = ActiveModal::ConfirmClearCrate;
                        }
                    }
                    KeyCode::Char('h') => {
                        self.crate_state.auto_chop_enabled = !self.crate_state.auto_chop_enabled;
                        if let Some(eff) = self.crate_state.request_slices_if_needed() {
                            self.worker.send(eff);
                        }
                    }
                    KeyCode::Char('[') => {
                        self.crate_state.cycle_chop_slice_count(false);
                        if let Some(eff) = self.crate_state.request_slices_if_needed() {
                            self.worker.send(eff);
                        }
                    }
                    KeyCode::Char(']') => {
                        self.crate_state.cycle_chop_slice_count(true);
                        if let Some(eff) = self.crate_state.request_slices_if_needed() {
                            self.worker.send(eff);
                        }
                    }
                    KeyCode::Char('g') => {
                        self.crate_state.chop_even_grid = !self.crate_state.chop_even_grid;
                        if let Some(eff) = self.crate_state.request_slices_if_needed() {
                            self.worker.send(eff);
                        }
                    }
                    KeyCode::Char('-') => {
                        self.crate_state.adjust_chop_sensitivity(-0.05);
                        if let Some(eff) = self.crate_state.request_slices_if_needed() {
                            self.worker.send(eff);
                        }
                    }
                    KeyCode::Char('+') | KeyCode::Char('=') => {
                        self.crate_state.adjust_chop_sensitivity(0.05);
                        if let Some(eff) = self.crate_state.request_slices_if_needed() {
                            self.worker.send(eff);
                        }
                    }
                    KeyCode::Char('X') => {
                        if let Some(eff) = self.crate_state.build_chop_export_effect() {
                            self.worker.send(eff);
                        }
                    }
                    _ => {}
                }
            }
        }
    }

    fn handle_screen_key(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Down | KeyCode::Char('j') => {
                self.screen_state.selected_param = self.screen_state.selected_param.next();
            }
            KeyCode::Up | KeyCode::Char('k') => {
                self.screen_state.selected_param = self.screen_state.selected_param.prev();
            }
            KeyCode::Left | KeyCode::Char('h') => self.adjust_oled_param(false),
            KeyCode::Right | KeyCode::Char('l') => self.adjust_oled_param(true),
            KeyCode::Enter => self.activate_oled_param(),
            KeyCode::Char(' ') => {
                self.screen_state.is_playing = !self.screen_state.is_playing;
            }
            KeyCode::Char('o') => self.open_file_picker(PickerPurpose::OledImage),
            KeyCode::Char('p') => self.worker.send(UiEffect::PasteOledClipboard),
            KeyCode::Char('0') => {
                self.screen_state.adjustments = Default::default();
                self.screen_state.redither_all();
            }
            KeyCode::Char('w') => {
                if let Some(eff) = self
                    .screen_state
                    .build_sd_sync_effect(self.crate_state.detected_sd.as_ref())
                {
                    self.worker.send(eff);
                }
            }
            KeyCode::Char('g') => {
                self.active_modal = ActiveModal::HardwareGuide;
            }
            _ => {}
        }
    }

    fn adjust_oled_param(&mut self, forward: bool) {
        match self.screen_state.selected_param {
            OledParam::Source => self.screen_state.cycle_preset(forward),
            OledParam::Playback => {
                if forward {
                    self.screen_state.step_forward();
                } else {
                    self.screen_state.step_back();
                }
            }
            OledParam::Fps => {
                if forward {
                    self.screen_state.cycle_fps_up();
                } else {
                    self.screen_state.cycle_fps_down();
                }
            }
            OledParam::Tint => {
                self.screen_state.amber_preview = !self.screen_state.amber_preview;
            }
            OledParam::DitherMode => self.screen_state.cycle_dither_mode(forward),
            OledParam::Threshold => {
                self.screen_state
                    .adjust_threshold(if forward { 4 } else { -4 });
            }
            OledParam::Contrast => {
                self.screen_state
                    .adjust_contrast(if forward { 0.05 } else { -0.05 });
            }
            OledParam::Invert => {
                self.screen_state.adjustments.invert = !self.screen_state.adjustments.invert;
                self.screen_state.redither_all();
            }
            OledParam::ProjectSlot => {
                self.screen_state
                    .step_project_slot(if forward { 1 } else { -1 });
            }
            OledParam::ExportPack => self.screen_state.cycle_export_target(forward),
            OledParam::SyncToSd | OledParam::ExportFolder => {}
        }
    }

    fn activate_oled_param(&mut self) {
        match self.screen_state.selected_param {
            OledParam::Source => self.open_file_picker(PickerPurpose::OledImage),
            OledParam::Playback => {
                self.screen_state.is_playing = !self.screen_state.is_playing;
            }
            OledParam::Tint => {
                self.screen_state.amber_preview = !self.screen_state.amber_preview;
            }
            OledParam::Invert => {
                self.screen_state.adjustments.invert = !self.screen_state.adjustments.invert;
                self.screen_state.redither_all();
            }
            OledParam::SyncToSd => {
                if let Some(eff) = self
                    .screen_state
                    .build_sd_sync_effect(self.crate_state.detected_sd.as_ref())
                {
                    self.worker.send(eff);
                }
            }
            OledParam::ExportFolder => self.open_file_picker(PickerPurpose::OledExportDir),
            OledParam::Fps
            | OledParam::DitherMode
            | OledParam::Threshold
            | OledParam::Contrast
            | OledParam::ProjectSlot
            | OledParam::ExportPack => self.adjust_oled_param(true),
        }
    }

    pub(super) fn handle_mouse(&mut self, mouse: MouseEvent) {
        if self.active_modal != ActiveModal::None {
            return;
        }
        let col = mouse.column;
        let row = mouse.row;

        match mouse.kind {
            MouseEventKind::Down(MouseButton::Left) => {
                let tab_order = [AppTab::StreamHud, AppTab::SampleCrate, AppTab::OledStudio];
                for (i, rect) in self.hit_areas.tabs.iter().enumerate() {
                    if rect_contains(*rect, col, row) {
                        self.current_tab = tab_order[i];
                        return;
                    }
                }

                if self.current_tab == AppTab::StreamHud
                    && let Some(rect) = self.hit_areas.gain_bar
                    && rect_contains(rect, col, row)
                    && rect.width > 1
                {
                    let ratio = f32::from(col - rect.x) / f32::from(rect.width.saturating_sub(1));
                    self.volume_percent = (ratio * 150.0).clamp(0.0, 150.0);
                    self.state.set_monitor_gain(self.volume_percent / 100.0);
                    self.stream_focus = StreamItem::Gain;
                    return;
                }

                if self.current_tab == AppTab::SampleCrate
                    && let Some(rect) = self.hit_areas.browser_list
                    && rect_contains(rect, col, row)
                {
                    self.crate_state.active_pane = CratePane::Browser;
                    let idx = self.crate_browser_list_state.offset() + usize::from(row - rect.y);
                    self.crate_state.browser.select_by_index(idx);
                    return;
                }

                if self.current_tab == AppTab::SampleCrate
                    && let Some(rect) = self.hit_areas.sample_table
                    && rect_contains(rect, col, row)
                {
                    self.crate_state.active_pane = CratePane::Staged;
                    let visible = self.crate_state.filtered_indices();
                    let clicked_row = self.crate_table_state.offset() + usize::from(row - rect.y);
                    if let Some(&orig_idx) = visible.get(clicked_row) {
                        self.crate_state.select_by_index(orig_idx);
                        if let Some(eff) = self.crate_state.request_slices_if_needed() {
                            self.worker.send(eff);
                        }
                    }
                    return;
                }

                if self.current_tab == AppTab::SampleCrate
                    && let Some(rect) = self.hit_areas.waveform
                    && rect_contains(rect, col, row)
                    && rect.width > 1
                {
                    let ratio = f32::from(col - rect.x) / f32::from(rect.width.saturating_sub(1));
                    if let Some(sample) = self.crate_state.selected_sample() {
                        self.worker.send(UiEffect::DecodeAndAudition {
                            path: sample.source_path.clone(),
                            seek_ratio: Some(ratio.clamp(0.0, 1.0)),
                        });
                    }
                    return;
                }

                if self.current_tab == AppTab::OledStudio
                    && let Some(rect) = self.hit_areas.oled_bezel
                    && rect_contains(rect, col, row)
                {
                    self.screen_state.is_playing = !self.screen_state.is_playing;
                }
            }
            MouseEventKind::ScrollUp => {
                if self.current_tab == AppTab::SampleCrate {
                    match self.crate_state.active_pane {
                        CratePane::Browser => self.crate_state.browser.move_up(),
                        CratePane::Staged => self.crate_state.select_prev(),
                    }
                } else if self.current_tab == AppTab::StreamHud {
                    self.adjust_gain(5.0);
                }
            }
            MouseEventKind::ScrollDown => {
                if self.current_tab == AppTab::SampleCrate {
                    match self.crate_state.active_pane {
                        CratePane::Browser => self.crate_state.browser.move_down(),
                        CratePane::Staged => self.crate_state.select_next(),
                    }
                } else if self.current_tab == AppTab::StreamHud {
                    self.adjust_gain(-5.0);
                }
            }
            _ => {}
        }
    }

    pub(super) fn handle_paste(&mut self, text: &str) {
        let paths = parse_pasted_paths(text);
        if paths.is_empty() {
            if self.current_tab == AppTab::SampleCrate
                && self.crate_state.input_mode != CrateInputMode::Normal
            {
                let clean = sanitize_display(text);
                match self.crate_state.input_mode {
                    CrateInputMode::EditingFilter => {
                        self.crate_state.search_filter.push_str(&clean);
                    }
                    CrateInputMode::EditingKitName => {
                        for c in clean.chars() {
                            if self.crate_state.target_folder_name.len() < 16
                                && !matches!(
                                    c,
                                    '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|'
                                )
                            {
                                self.crate_state.target_folder_name.push(c);
                            }
                        }
                    }
                    CrateInputMode::Normal => {}
                }
            }
            return;
        }

        let mut image_paths = Vec::new();
        let mut audio_paths = Vec::new();
        for p in paths {
            if is_supported_image(&p) {
                image_paths.push(p);
            } else if p.is_dir() || is_supported_audio_extension(&p) {
                audio_paths.push(p);
            }
        }

        if let Some(first_img) = image_paths.first() {
            self.worker.send(UiEffect::LoadOledFile(first_img.clone()));
            if audio_paths.is_empty() {
                self.current_tab = AppTab::OledStudio;
            }
        }
        if !audio_paths.is_empty() {
            self.worker.send(UiEffect::IngestAudioPaths {
                paths: audio_paths,
                max_name_len: self.crate_state.options.max_name_len,
            });
            if image_paths.is_empty() {
                self.current_tab = AppTab::SampleCrate;
            }
        }
    }
}

const fn rect_contains(rect: Rect, col: u16, row: u16) -> bool {
    col >= rect.x && col < rect.x + rect.width && row >= rect.y && row < rect.y + rect.height
}

fn parse_pasted_paths(raw: &str) -> Vec<PathBuf> {
    let mut tokens = Vec::new();
    let mut current = String::new();
    let mut quote: Option<char> = None;

    for ch in raw.chars() {
        match quote {
            Some(q) if ch == q => {
                quote = None;
                if !current.is_empty() {
                    tokens.push(std::mem::take(&mut current));
                }
            }
            None if ch == '\'' || ch == '"' => {
                if !current.is_empty() {
                    tokens.push(std::mem::take(&mut current));
                }
                quote = Some(ch);
            }
            None if ch.is_whitespace() => {
                if !current.is_empty() {
                    tokens.push(std::mem::take(&mut current));
                }
            }
            Some(_) | None => current.push(ch),
        }
    }
    if !current.is_empty() {
        tokens.push(current);
    }

    tokens
        .into_iter()
        .map(|tok| {
            let unprefixed = tok.strip_prefix("file://").unwrap_or(&tok);
            let decoded = unprefixed.replace("%20", " ");
            PathBuf::from(decoded)
        })
        .filter(|p| p.exists())
        .collect()
}
