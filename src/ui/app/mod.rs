//! Native TUI TEA application controller, state transitions, and background event loop.
//!
//! Layout rendering lives in [`render`], keyboard/mouse/paste handling lives in [`input`].

mod input;
mod render;
#[cfg(test)]
mod tests;

use std::collections::VecDeque;
use std::io;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use crossterm::event::{self, Event, KeyEventKind};
use ratatui::layout::Rect;
use ratatui::widgets::{ListState, TableState};
use strum::{Display, EnumIter, IntoStaticStr};

use crate::audio::command::AudioCommand;
use crate::audio::preview_player::PreviewPlayer;
use crate::audio::state::SharedAudioState;
use crate::ui::crate_view::{CrateState, ExportProgress};
use crate::ui::file_browser::{BrowserFilter, FileBrowserState};
use crate::ui::screen_view::ScreenStudioState;
use crate::ui::stream_view::StreamItem;
use crate::ui::terminal::TerminalGuard;
use crate::ui::theme::{Theme, sanitize_display};
use crate::ui::worker::{LogLevel, UiWorker, WorkerEvent};

const MAX_EVENT_LOG: usize = 200;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Display, EnumIter, IntoStaticStr)]
pub enum AppTab {
    #[strum(to_string = "Stream")]
    StreamHud,
    #[strum(to_string = "Crate")]
    SampleCrate,
    #[strum(to_string = "OLED")]
    OledStudio,
}

impl AppTab {
    pub const fn next(self) -> Self {
        match self {
            Self::StreamHud => Self::SampleCrate,
            Self::SampleCrate => Self::OledStudio,
            Self::OledStudio => Self::StreamHud,
        }
    }

    pub const fn prev(self) -> Self {
        match self {
            Self::StreamHud => Self::OledStudio,
            Self::SampleCrate => Self::StreamHud,
            Self::OledStudio => Self::SampleCrate,
        }
    }
}

/// What a native TUI modal file/directory picker returns upon confirmation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PickerPurpose {
    OledImage,
    OledExportDir,
    SdMountFolder,
}

/// Active modal dialog owning all keyboard focus until dismissed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ActiveModal {
    #[default]
    None,
    Help,
    HardwareGuide,
    ConfirmClearCrate,
    EventLog,
    ExportCrate,
    FilePicker(PickerPurpose),
}

/// Durable log entry preserved in the in-app Event Log ring buffer.
#[derive(Debug, Clone)]
pub struct LogEntry {
    pub level: LogLevel,
    pub timestamp: String,
    pub message: String,
}

/// Interactive screen rectangles updated each draw pass for mouse routing.
#[derive(Debug, Default, Clone, Copy)]
pub struct HitAreas {
    pub tabs: [Rect; 3],
    pub gain_bar: Option<Rect>,
    pub browser_list: Option<Rect>,
    pub waveform: Option<Rect>,
    pub sample_table: Option<Rect>,
    pub oled_bezel: Option<Rect>,
}

pub struct Sp404TuiApp {
    state: Arc<SharedAudioState>,
    command_sender: mpsc::Sender<AudioCommand>,
    preview_player: PreviewPlayer,
    worker: UiWorker,
    theme: Theme,

    crate_state: CrateState,
    crate_browser_list_state: ListState,
    crate_table_state: TableState,
    screen_state: ScreenStudioState,
    modal_browser: Option<FileBrowserState>,
    modal_browser_list_state: ListState,

    current_tab: AppTab,
    stream_focus: StreamItem,
    active_modal: ActiveModal,

    // Smooth peak hold
    peak_hold_l: f32,
    peak_hold_r: f32,
    last_peak_update: Instant,

    // Clip hold timer
    clip_l_time: Option<Instant>,
    clip_r_time: Option<Instant>,

    // Local monitor gain UI cache
    volume_percent: f32,

    // Durable activity & error log
    started_at: Instant,
    event_log: VecDeque<LogEntry>,
    log_scroll: usize,
    last_sd_label: Option<String>,
    transient_notice: Option<(LogLevel, String, Instant)>,

    mouse_enabled: bool,
    pending_toggle_mouse: bool,
    hit_areas: HitAreas,
    should_quit: bool,
}

impl Sp404TuiApp {
    pub fn new(
        state: Arc<SharedAudioState>,
        command_sender: mpsc::Sender<AudioCommand>,
        preview_player: PreviewPlayer,
        theme: Theme,
    ) -> io::Result<Self> {
        let initial_gain = state.get_monitor_gain();
        let volume_percent = if initial_gain <= 0.01 {
            100.0
        } else {
            initial_gain * 100.0
        };
        state.set_monitor_gain(volume_percent / 100.0);

        let _ = command_sender.send(AudioCommand::RefreshSinks);

        let crate_state = CrateState::default();
        let worker = UiWorker::start(
            Arc::clone(&crate_state.decoded_cache),
            preview_player.clone(),
        )?;

        let mut app = Self {
            state,
            command_sender,
            preview_player,
            worker,
            theme,
            crate_state,
            crate_browser_list_state: ListState::default(),
            crate_table_state: TableState::default(),
            screen_state: ScreenStudioState::default(),
            modal_browser: None,
            modal_browser_list_state: ListState::default(),
            current_tab: AppTab::StreamHud,
            stream_focus: StreamItem::Gain,
            active_modal: ActiveModal::None,
            peak_hold_l: -60.0,
            peak_hold_r: -60.0,
            last_peak_update: Instant::now(),
            clip_l_time: None,
            clip_r_time: None,
            volume_percent,
            started_at: Instant::now(),
            event_log: VecDeque::with_capacity(MAX_EVENT_LOG),
            log_scroll: 0,
            last_sd_label: None,
            transient_notice: None,
            mouse_enabled: true,
            pending_toggle_mouse: false,
            hit_areas: HitAreas::default(),
            should_quit: false,
        };
        app.push_log(LogLevel::Info, "SP-404MKII Streamer TUI initialized");
        Ok(app)
    }

    #[cfg(test)]
    pub fn new_for_test() -> Self {
        use ringbuf::traits::Split;
        let state = SharedAudioState::new();
        let (command_sender, _cmd_rx) = mpsc::channel();
        let rb = ringbuf::HeapRb::<f32>::new(64);
        let (prod, _cons) = rb.split();
        let preview_player = PreviewPlayer::new(prod).expect("Failed to spawn test preview player");
        let crate_state = CrateState::with_start_dir(std::env::temp_dir());

        Self {
            state,
            command_sender,
            preview_player,
            worker: UiWorker::disconnected_for_test(),
            theme: Theme::roland_truecolor(),
            crate_state,
            crate_browser_list_state: ListState::default(),
            crate_table_state: TableState::default(),
            screen_state: ScreenStudioState::default(),
            modal_browser: None,
            modal_browser_list_state: ListState::default(),
            current_tab: AppTab::StreamHud,
            stream_focus: StreamItem::Gain,
            active_modal: ActiveModal::None,
            peak_hold_l: -60.0,
            peak_hold_r: -60.0,
            last_peak_update: Instant::now(),
            clip_l_time: None,
            clip_r_time: None,
            volume_percent: 100.0,
            started_at: Instant::now(),
            event_log: VecDeque::with_capacity(MAX_EVENT_LOG),
            log_scroll: 0,
            last_sd_label: None,
            transient_notice: None,
            mouse_enabled: true,
            pending_toggle_mouse: false,
            hit_areas: HitAreas::default(),
            should_quit: false,
        }
    }

    pub fn push_log(&mut self, level: LogLevel, message: impl Into<String>) {
        let msg_clean = sanitize_display(&message.into());
        let secs = self.started_at.elapsed().as_secs();
        let mins = secs / 60;
        let rem = secs % 60;
        let entry = LogEntry {
            level,
            timestamp: format!("+{mins:02}:{rem:02}"),
            message: msg_clean.clone(),
        };
        if self.event_log.len() >= MAX_EVENT_LOG {
            self.event_log.pop_front();
        }
        self.event_log.push_back(entry);
        if matches!(level, LogLevel::Success | LogLevel::Warn | LogLevel::Error) {
            self.transient_notice = Some((level, msg_clean, Instant::now()));
        }
    }

    pub fn run(&mut self, guard: &mut TerminalGuard) -> io::Result<()> {
        self.mouse_enabled = guard.mouse_enabled();

        while !self.should_quit {
            self.process_worker_events();
            self.screen_state.tick_animation();

            let (cur_l, cur_r, is_clipped_l, is_clipped_r) = self.update_meters();

            guard.draw_synced(|frame| {
                self.draw(frame, cur_l, cur_r, is_clipped_l, is_clipped_r);
            })?;

            let high_activity = self.state.is_connected()
                || self.preview_player.is_playing()
                || (self.current_tab == AppTab::OledStudio && self.screen_state.is_playing)
                || self.crate_state.export_status.lock().is_exporting()
                || self.crate_state.ingesting_count > 0;

            let poll_timeout = if high_activity {
                Duration::from_millis(16)
            } else {
                Duration::from_millis(50)
            };

            if event::poll(poll_timeout)? {
                match event::read()? {
                    Event::Key(key) if key.kind == KeyEventKind::Press => self.handle_key(key),
                    Event::Mouse(mouse) => self.handle_mouse(mouse),
                    Event::Paste(text) => self.handle_paste(&text),
                    _ => {}
                }
            }

            if self.pending_toggle_mouse {
                self.pending_toggle_mouse = false;
                if let Ok(enabled) = guard.toggle_mouse() {
                    self.mouse_enabled = enabled;
                    let state_str = if enabled { "ON" } else { "OFF (Text Select)" };
                    self.push_log(LogLevel::Info, format!("Mouse capture: {state_str}"));
                }
            }
        }
        Ok(())
    }

    pub(super) fn open_file_picker(&mut self, purpose: PickerPurpose) {
        let filter = match purpose {
            PickerPurpose::OledImage => BrowserFilter::Images,
            PickerPurpose::OledExportDir | PickerPurpose::SdMountFolder => {
                BrowserFilter::DirectoriesOnly
            }
        };
        let start = match purpose {
            PickerPurpose::SdMountFolder => PathBuf::from("/run/media"),
            _ => self.crate_state.browser.current_dir.clone(),
        };
        let start_dir = if start.is_dir() {
            start
        } else {
            FileBrowserState::default_start_dir()
        };
        self.modal_browser = Some(FileBrowserState::new(start_dir, filter));
        self.modal_browser_list_state = ListState::default();
        self.active_modal = ActiveModal::FilePicker(purpose);
    }

    fn process_worker_events(&mut self) {
        while let Some(ev) = self.worker.try_recv() {
            match ev {
                WorkerEvent::SdScanned(status) => {
                    let next_label = status.card.as_ref().map(|c| c.label.clone());
                    if next_label != self.last_sd_label {
                        match &status.card {
                            Some(sd) => {
                                self.push_log(
                                    LogLevel::Success,
                                    format!(
                                        "SD detected: {} ({})",
                                        sd.label,
                                        sd.free_space_formatted()
                                    ),
                                );
                            }
                            None if self.last_sd_label.is_some() => {
                                self.push_log(LogLevel::Warn, "SD card removed / unmounted");
                            }
                            None => {}
                        }
                        self.last_sd_label = next_label;
                    }
                    self.crate_state.detected_sd = status.card;
                    self.crate_state.unmounted_cards = status.unmounted_candidates;
                    self.screen_state
                        .sync_default_project(self.crate_state.detected_sd.as_ref());
                }
                WorkerEvent::SdMounted {
                    info,
                    message,
                    is_err,
                } => {
                    if let Some(card) = info {
                        self.last_sd_label = Some(card.label.clone());
                        self.crate_state.detected_sd = Some(card);
                        self.crate_state.unmounted_cards.clear();
                        self.screen_state
                            .sync_default_project(self.crate_state.detected_sd.as_ref());
                    }
                    self.crate_state.status_message = Some((message.clone(), is_err));
                    self.push_log(
                        if is_err {
                            LogLevel::Error
                        } else {
                            LogLevel::Success
                        },
                        message,
                    );
                }
                WorkerEvent::SdEjected { message, is_err } => {
                    if !is_err {
                        self.crate_state.detected_sd = None;
                        self.last_sd_label = None;
                    }
                    self.crate_state.status_message = Some((message.clone(), is_err));
                    self.push_log(
                        if is_err {
                            LogLevel::Error
                        } else {
                            LogLevel::Success
                        },
                        message,
                    );
                }
                WorkerEvent::SdFolderSelected(info, message) => {
                    self.last_sd_label = info.as_ref().map(|c| c.label.clone());
                    self.crate_state.detected_sd = info;
                    self.screen_state
                        .sync_default_project(self.crate_state.detected_sd.as_ref());
                    self.crate_state.status_message = Some((message.clone(), false));
                    self.push_log(LogLevel::Success, message);
                }
                WorkerEvent::AudioIngestStarted(count) => {
                    self.crate_state.ingesting_count = count;
                }
                WorkerEvent::SampleStaged {
                    sample,
                    suggested_kit,
                } => {
                    let prev_selected = self.crate_state.selected_path.clone();
                    self.crate_state.push_staged_sample(sample, suggested_kit);
                    if prev_selected.is_none()
                        && let Some(eff) = self.crate_state.request_slices_if_needed()
                    {
                        self.worker.send(eff);
                    }
                }
                WorkerEvent::AudioIngestFinished { added } => {
                    self.crate_state.ingesting_count = 0;
                    let msg = format!("Staged {added} sample(s)");
                    self.crate_state.status_message = Some((msg.clone(), false));
                    self.push_log(LogLevel::Success, msg);
                }
                WorkerEvent::SlicesComputed {
                    request_id,
                    path,
                    slice_frames,
                    slice_ratios,
                } => {
                    self.crate_state.apply_slices_result(
                        request_id,
                        path,
                        slice_frames,
                        slice_ratios,
                    );
                }
                WorkerEvent::OledLoaded {
                    source_label,
                    gray_frames,
                } => {
                    self.screen_state
                        .apply_loaded_source(source_label, gray_frames);
                }
                WorkerEvent::OledSyncFinished {
                    message,
                    is_err,
                    show_guide,
                } => {
                    self.screen_state.status_message = Some((message.clone(), is_err));
                    self.push_log(
                        if is_err {
                            LogLevel::Error
                        } else {
                            LogLevel::Success
                        },
                        message,
                    );
                    if show_guide {
                        self.active_modal = ActiveModal::HardwareGuide;
                    }
                }
                WorkerEvent::Log { level, message } => {
                    if matches!(level, LogLevel::Error | LogLevel::Warn | LogLevel::Success)
                        && self.current_tab == AppTab::SampleCrate
                    {
                        self.crate_state.status_message =
                            Some((message.clone(), level == LogLevel::Error));
                    }
                    self.push_log(level, message);
                }
            }
        }

        // Transition batch Conform & Export completion cleanly outside render()
        let transition = {
            let mut lock = self.crate_state.export_status.lock();
            match &*lock {
                ExportProgress::Success(msg) => {
                    let out = (Some((msg.clone(), false)), LogLevel::Success);
                    *lock = ExportProgress::Idle;
                    Some(out)
                }
                ExportProgress::Error(err) => {
                    let out = (Some((err.clone(), true)), LogLevel::Error);
                    *lock = ExportProgress::Idle;
                    Some(out)
                }
                _ => None,
            }
        };
        if let Some((status, level)) = transition {
            if let Some((ref msg, _)) = status {
                self.push_log(level, msg.clone());
            }
            self.crate_state.status_message = status;
        }
    }

    fn update_meters(&mut self) -> (f32, f32, bool, bool) {
        let (linear_l, linear_r) = self.state.get_peaks();
        let cur_l = if linear_l > 0.0001 {
            (20.0 * linear_l.log10()).clamp(-60.0, 6.0)
        } else {
            -60.0
        };
        let cur_r = if linear_r > 0.0001 {
            (20.0 * linear_r.log10()).clamp(-60.0, 6.0)
        } else {
            -60.0
        };

        let now = Instant::now();
        if cur_l >= -0.1 {
            self.clip_l_time = Some(now);
        }
        if cur_r >= -0.1 {
            self.clip_r_time = Some(now);
        }

        let is_clipped_l = self
            .clip_l_time
            .is_some_and(|t| now.duration_since(t) < Duration::from_millis(1500));
        let is_clipped_r = self
            .clip_r_time
            .is_some_and(|t| now.duration_since(t) < Duration::from_millis(1500));

        let elapsed = self.last_peak_update.elapsed().as_secs_f32();
        self.last_peak_update = now;

        if cur_l > self.peak_hold_l {
            self.peak_hold_l = cur_l;
        } else {
            self.peak_hold_l = (self.peak_hold_l - elapsed * 20.0).max(-60.0);
        }
        if cur_r > self.peak_hold_r {
            self.peak_hold_r = cur_r;
        } else {
            self.peak_hold_r = (self.peak_hold_r - elapsed * 20.0).max(-60.0);
        }

        (cur_l, cur_r, is_clipped_l, is_clipped_r)
    }

    pub(super) fn adjust_gain(&mut self, delta: f32) {
        self.volume_percent = (self.volume_percent + delta).clamp(0.0, 150.0);
        self.state.set_monitor_gain(self.volume_percent / 100.0);
    }

    pub(super) fn reset_clips(&mut self) {
        self.clip_l_time = None;
        self.clip_r_time = None;
    }

    pub(super) fn toggle_speakers(&self) {
        let new_unlinked = !self.state.is_local_monitor_unlinked();
        let _ = self
            .command_sender
            .send(AudioCommand::SetLocalMonitorMute(new_unlinked));
    }

    pub(super) fn cycle_sink(&self, delta: isize) {
        let current_sink = self.state.selected_sink_name.read().clone();
        let available = self.state.available_sinks.read().clone();

        let total = 1 + available.len();
        let current_idx = match current_sink {
            None => 0,
            Some(ref name) => available
                .iter()
                .position(|s| &s.name == name)
                .map_or(0, |p| p + 1),
        };
        let next_idx = ((current_idx as isize + delta).rem_euclid(total as isize)) as usize;
        let next_sink = if next_idx == 0 {
            None
        } else {
            available.get(next_idx - 1).map(|s| s.name.clone())
        };

        let _ = self.command_sender.send(AudioCommand::RoutePlayback {
            sink_name: next_sink,
        });
    }
}
