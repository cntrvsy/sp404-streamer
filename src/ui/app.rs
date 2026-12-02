//! Native TUI TEA application controller, 1-line chrome, modals, and multi-shape verification suite.

use std::collections::VecDeque;
use std::io;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use crossterm::event::{
    self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseButton, MouseEvent,
    MouseEventKind,
};
use ratatui::layout::{Alignment, Constraint, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Clear, ListState, Paragraph, TableState, Wrap};
use strum::{Display, EnumIter, IntoStaticStr};

use crate::audio::command::AudioCommand;
use crate::audio::preview_player::PreviewPlayer;
use crate::audio::state::SharedAudioState;
use crate::ui::crate_view::{
    self, CrateInputMode, CratePane, CrateState, ExportField, ExportProgress,
};
use crate::ui::file_browser::{BrowserFilter, FileBrowserState, render_file_browser};
use crate::ui::screen_view::{self, OledParam, ScreenStudioState};
use crate::ui::stream_view::{self, StreamItem, StreamMetrics};
use crate::ui::terminal::TerminalGuard;
use crate::ui::theme::{Theme, sanitize_display, truncate_display};
use crate::ui::worker::{LogLevel, UiEffect, UiWorker, WorkerEvent, is_supported_audio_extension};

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
    ) -> Self {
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
        );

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
        app
    }

    #[cfg(test)]
    pub fn new_for_test() -> Self {
        use ringbuf::traits::Split;
        let state = SharedAudioState::new();
        let (command_sender, _cmd_rx) = mpsc::channel();
        let rb = ringbuf::HeapRb::<f32>::new(64);
        let (prod, _cons) = rb.split();
        let preview_player = PreviewPlayer::new(prod);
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

    fn open_file_picker(&mut self, purpose: PickerPurpose) {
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

    fn draw(
        &mut self,
        frame: &mut ratatui::Frame,
        cur_l: f32,
        cur_r: f32,
        is_clipped_l: bool,
        is_clipped_r: bool,
    ) {
        let root_area = frame.area();
        if root_area.width < 4 || root_area.height < 4 {
            return;
        }

        // Minimal 2-row chrome: 1-line Header + Fill Body + 1-line Footer
        let zones = Layout::vertical([
            Constraint::Length(1),
            Constraint::Fill(1),
            Constraint::Length(1),
        ])
        .split(root_area);

        self.draw_header(frame, zones[0]);

        match self.current_tab {
            AppTab::StreamHud => {
                let metrics = StreamMetrics {
                    cur_l,
                    cur_r,
                    peak_hold_l: self.peak_hold_l,
                    peak_hold_r: self.peak_hold_r,
                    is_clipped_l,
                    is_clipped_r,
                    volume_percent: self.volume_percent,
                };
                stream_view::render_stream_view(
                    frame,
                    zones[1],
                    &self.state,
                    &metrics,
                    self.stream_focus,
                    &self.theme,
                    &mut self.hit_areas,
                );
            }
            AppTab::SampleCrate => {
                crate_view::render_crate_view(
                    frame,
                    zones[1],
                    &self.crate_state,
                    (
                        &mut self.crate_browser_list_state,
                        &mut self.crate_table_state,
                    ),
                    &self.preview_player,
                    &self.theme,
                    &mut self.hit_areas,
                );
            }
            AppTab::OledStudio => {
                screen_view::render_screen_view(
                    frame,
                    zones[1],
                    &self.screen_state,
                    self.crate_state.detected_sd.as_ref(),
                    &self.theme,
                    &mut self.hit_areas,
                );
            }
        }

        self.draw_footer(frame, zones[2]);

        match self.active_modal {
            ActiveModal::None => {}
            ActiveModal::Help => self.draw_help_modal(frame, root_area),
            ActiveModal::HardwareGuide => self.draw_hardware_guide_modal(frame, root_area),
            ActiveModal::ConfirmClearCrate => self.draw_confirm_clear_modal(frame, root_area),
            ActiveModal::EventLog => self.draw_event_log_modal(frame, root_area),
            ActiveModal::ExportCrate => {
                crate_view::render_export_modal(frame, root_area, &self.crate_state, &self.theme);
            }
            ActiveModal::FilePicker(purpose) => {
                self.draw_file_picker_modal(frame, root_area, purpose);
            }
        }
    }

    fn draw_header(&mut self, frame: &mut ratatui::Frame, area: Rect) {
        let w = area.width;
        let (brand_str, tab_labels, right_min_w) = if w >= 90 {
            (
                " SP-404MKII │ ",
                [" 1 Stream ", " 2 Crate ", " 3 OLED "],
                32u16,
            )
        } else if w >= 60 {
            (" SP404 │ ", [" 1 Stream ", " 2 Crate ", " 3 OLED "], 22u16)
        } else {
            ("", ["1 Str ", "2 Crt ", "3 Oled"], 8u16)
        };

        let cols = Layout::horizontal([
            Constraint::Fill(1),
            Constraint::Length(right_min_w.min(w / 2)),
        ])
        .split(area);

        // Left: Brand + clickable tabs in a single 1-line strip
        let mut tab_spans = Vec::new();
        if !brand_str.is_empty() {
            tab_spans.push(Span::styled(
                brand_str,
                Style::default()
                    .fg(self.theme.accent)
                    .add_modifier(Modifier::BOLD),
            ));
        }

        let tabs = [AppTab::StreamHud, AppTab::SampleCrate, AppTab::OledStudio];
        let mut x_cursor = cols[0].x + brand_str.chars().count() as u16;
        for (i, &tab) in tabs.iter().enumerate() {
            let lbl = tab_labels[i];
            let lbl_w = lbl.chars().count() as u16;
            self.hit_areas.tabs[i] = Rect {
                x: x_cursor,
                y: cols[0].y,
                width: lbl_w,
                height: 1,
            };
            x_cursor = x_cursor.saturating_add(lbl_w + 1);

            let style = if self.current_tab == tab {
                self.theme.active_pill_style()
            } else {
                Style::default().fg(self.theme.fg_secondary)
            };
            tab_spans.push(Span::styled(lbl, style));
            tab_spans.push(Span::raw(" "));
        }

        frame.render_widget(Paragraph::new(Line::from(tab_spans)), cols[0]);

        // Right: Live USB + SD hardware telemetry
        let is_connected = self.state.is_connected();
        let mut right_spans = Vec::new();
        if w >= 90 {
            let (usb_txt, usb_col) = if is_connected {
                ("● USB 48k", self.theme.ok)
            } else {
                ("○ USB WAIT", self.theme.fg_muted)
            };
            right_spans.push(Span::styled(usb_txt, Style::default().fg(usb_col)));
            right_spans.push(Span::raw("  "));
            if let Some(ref sd) = self.crate_state.detected_sd {
                let ro = if sd.is_read_only { " [RO]" } else { "" };
                right_spans.push(Span::styled(
                    format!(
                        "● SD:{} ({}){ro} ",
                        truncate_display(&sd.label, 10),
                        sd.free_space_formatted()
                    ),
                    Style::default().fg(if sd.is_read_only {
                        self.theme.err
                    } else {
                        self.theme.ok
                    }),
                ));
            } else if let Some(unmounted) = self.crate_state.unmounted_cards.first() {
                right_spans.push(Span::styled(
                    format!("○ {} [M mount] ", truncate_display(&unmounted.label, 8)),
                    Style::default().fg(self.theme.warn),
                ));
            } else {
                right_spans.push(Span::styled(
                    "○ SD None ",
                    Style::default().fg(self.theme.fg_muted),
                ));
            }
        } else if w >= 60 {
            let (usb_txt, usb_col) = if is_connected {
                ("● USB", self.theme.ok)
            } else {
                ("○ USB", self.theme.fg_muted)
            };
            right_spans.push(Span::styled(usb_txt, Style::default().fg(usb_col)));
            right_spans.push(Span::raw(" "));
            if let Some(ref sd) = self.crate_state.detected_sd {
                right_spans.push(Span::styled(
                    format!("● SD {} ", sd.free_space_formatted()),
                    Style::default().fg(self.theme.ok),
                ));
            } else {
                right_spans.push(Span::styled(
                    "○ No SD ",
                    Style::default().fg(self.theme.fg_muted),
                ));
            }
        } else {
            right_spans.push(Span::styled(
                if is_connected { "●U " } else { "○U " },
                Style::default().fg(if is_connected {
                    self.theme.ok
                } else {
                    self.theme.fg_muted
                }),
            ));
            right_spans.push(Span::styled(
                if self.crate_state.detected_sd.is_some() {
                    "●S "
                } else {
                    "○S "
                },
                Style::default().fg(if self.crate_state.detected_sd.is_some() {
                    self.theme.ok
                } else {
                    self.theme.fg_muted
                }),
            ));
        }

        frame.render_widget(
            Paragraph::new(Line::from(right_spans)).alignment(Alignment::Right),
            cols[1],
        );
    }

    fn draw_footer(&self, frame: &mut ratatui::Frame, area: Rect) {
        let show_notice = self.transient_notice.as_ref().is_some_and(|(lvl, _, ts)| {
            *lvl == LogLevel::Error || ts.elapsed() < Duration::from_secs(6)
        });

        let right_w = if area.width >= 90 && show_notice {
            34u16
        } else if area.width >= 60 {
            16u16
        } else {
            8u16
        };

        let cols =
            Layout::horizontal([Constraint::Fill(1), Constraint::Length(right_w)]).split(area);

        let mut left_spans = vec![Span::raw(" ")];
        let hints: &[(&str, &str)] = match self.current_tab {
            AppTab::StreamHud => &[
                ("j/k", " row  "),
                ("h/l", " adjust  "),
                ("m", " mute  "),
                ("0", " unity  "),
                ("?", " help"),
            ],
            AppTab::SampleCrate => match self.crate_state.active_pane {
                CratePane::Browser => &[
                    ("j/k", " move  "),
                    ("l/Enter", " stage  "),
                    ("Space", " preview  "),
                    ("h", " up  "),
                    ("Tab", " crate  "),
                    ("w", " export  "),
                    ("?", " help"),
                ],
                CratePane::Staged => &[
                    ("j/k", " move  "),
                    ("Space", " play  "),
                    ("Del", " drop  "),
                    ("/", " filter  "),
                    ("h", " chop  "),
                    ("w", " export  "),
                    ("Tab", " files"),
                ],
            },
            AppTab::OledStudio => &[
                ("j/k", " param  "),
                ("h/l", " adjust  "),
                ("Space", " play  "),
                ("o", " file  "),
                ("p", " paste  "),
                ("w", " sync  "),
                ("?", " help"),
            ],
        };

        for &(k, l) in hints {
            left_spans.push(self.theme.key_span(k));
            left_spans.push(self.theme.label_span(l));
        }

        frame.render_widget(Paragraph::new(Line::from(left_spans)), cols[0]);

        let right_line = if show_notice
            && let Some((lvl, ref msg, _)) = self.transient_notice
            && area.width >= 75
        {
            let col = match lvl {
                LogLevel::Success => self.theme.ok,
                LogLevel::Warn => self.theme.warn,
                LogLevel::Error => self.theme.err,
                LogLevel::Info => self.theme.fg_muted,
            };
            Line::from(Span::styled(
                format!("{} ", truncate_display(msg, cols[1].width as usize)),
                Style::default().fg(col),
            ))
        } else if area.width >= 60 {
            Line::from(vec![
                self.theme.key_span("L"),
                self.theme.label_span(" log  "),
                self.theme.key_span("q"),
                self.theme.label_span(" quit "),
            ])
        } else {
            Line::from(vec![self.theme.key_span("q"), self.theme.label_span(" ")])
        };

        frame.render_widget(
            Paragraph::new(right_line).alignment(Alignment::Right),
            cols[1],
        );
    }

    fn centered_popup(area: Rect, max_w: u16, max_h: u16) -> Rect {
        let w = max_w.min(area.width.saturating_sub(2)).max(12);
        let h = max_h.min(area.height.saturating_sub(2)).max(5);
        Rect {
            x: area.x + (area.width.saturating_sub(w)) / 2,
            y: area.y + (area.height.saturating_sub(h)) / 2,
            width: w,
            height: h,
        }
    }

    fn draw_file_picker_modal(
        &mut self,
        frame: &mut ratatui::Frame,
        area: Rect,
        purpose: PickerPurpose,
    ) {
        let popup = Self::centered_popup(area, 68, 20);
        frame.render_widget(Clear, popup);

        let title = match purpose {
            PickerPurpose::OledImage => "SELECT OLED IMAGE / GIF",
            PickerPurpose::OledExportDir => "CHOOSE OLED EXPORT FOLDER",
            PickerPurpose::SdMountFolder => "CHOOSE SD CARD FOLDER",
        };
        let block = self.theme.modal_block(title);
        let inner = block.inner(popup);
        frame.render_widget(block, popup);

        let rows = Layout::vertical([Constraint::Fill(1), Constraint::Length(1)]).split(inner);

        if let Some(ref browser) = self.modal_browser {
            render_file_browser(
                frame,
                rows[0],
                browser,
                &mut self.modal_browser_list_state,
                true,
                "FILES",
                &self.theme,
            );
        }

        if rows[1].height > 0 {
            let confirm_hint = match purpose {
                PickerPurpose::OledImage => " load  ",
                PickerPurpose::OledExportDir | PickerPurpose::SdMountFolder => {
                    " enter  s use dir  "
                }
            };
            frame.render_widget(
                Paragraph::new(Line::from(vec![
                    self.theme.key_span("j/k"),
                    self.theme.label_span(" move  "),
                    self.theme.key_span("h"),
                    self.theme.label_span(" up  "),
                    self.theme.key_span("l/Enter"),
                    self.theme.label_span(confirm_hint),
                    self.theme.key_span("Esc"),
                    self.theme.label_span(" cancel"),
                ])),
                rows[1],
            );
        }
    }

    fn draw_help_modal(&self, frame: &mut ratatui::Frame, area: Rect) {
        let popup = Self::centered_popup(area, 74, 17);
        frame.render_widget(Clear, popup);
        let block = self.theme.modal_block("CONTROLS (?)");
        let inner = block.inner(popup);
        frame.render_widget(block, popup);

        let lines = vec![
            Line::from(Span::styled(
                "GLOBAL",
                Style::default()
                    .fg(self.theme.accent)
                    .add_modifier(Modifier::BOLD),
            )),
            Line::from("  1/2/3   Tabs | M Mount | E Eject | B Browse SD | R Scan SD | F2 Mouse"),
            Line::from("  L       Event Log | ? Help | q / Ctrl+C Quit cleanly"),
            Line::from(""),
            Line::from(Span::styled(
                "1. STREAM",
                Style::default()
                    .fg(self.theme.accent)
                    .add_modifier(Modifier::BOLD),
            )),
            Line::from("  j/k Row | h/l Adjust Gain / Cycle Sink | 0 Unity Gain | m Mute Speakers"),
            Line::from(""),
            Line::from(Span::styled(
                "2. CRATE (yazi-style Browser + Staged Pads)",
                Style::default()
                    .fg(self.theme.accent)
                    .add_modifier(Modifier::BOLD),
            )),
            Line::from("  Tab Switch pane | j/k Move | h/l Dir nav | Enter Stage | a Stage folder"),
            Line::from("  Space Preview/Play | Del Remove | C Clear | / Filter | h Auto-Chop"),
            Line::from("  [/] Slices | g Grid/Trans | -/+ Sens | X Chop export | w Export modal"),
            Line::from(""),
            Line::from(Span::styled(
                "3. OLED STUDIO (128×64 Braille)",
                Style::default()
                    .fg(self.theme.accent)
                    .add_modifier(Modifier::BOLD),
            )),
            Line::from("  j/k Select param | h/l Adjust | Enter Activate | Space Play/Pause"),
            Line::from(
                "  o Browse image | p Paste clipboard | 0 Reset | w Sync SD | g Hardware steps",
            ),
        ];

        frame.render_widget(Paragraph::new(lines).wrap(Wrap { trim: true }), inner);
    }

    fn draw_hardware_guide_modal(&self, frame: &mut ratatui::Frame, area: Rect) {
        let popup = Self::centered_popup(area, 68, 9);
        frame.render_widget(Clear, popup);
        let block = self.theme.modal_block("SP-404MKII HARDWARE IMPORT STEPS");
        let inner = block.inner(popup);
        frame.render_widget(block, popup);

        let lines = vec![
            Line::from(vec![
                Span::styled(
                    "1. ",
                    Style::default()
                        .fg(self.theme.accent_alt)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::raw("On SP-404MKII: SHIFT + PAD 14 -> EXPORT -> PROJECT to SD card."),
            ]),
            Line::from(vec![
                Span::styled(
                    "2. ",
                    Style::default()
                        .fg(self.theme.accent_alt)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::raw("Press w in OLED Studio to write 1-bit BMPs into PICTURE/."),
            ]),
            Line::from(vec![
                Span::styled(
                    "3. ",
                    Style::default()
                        .fg(self.theme.accent_alt)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::raw(
                    "On SP-404MKII: SHIFT + PAD 13 (UTILITY) -> SYSTEM -> Screen Saver: Custom.",
                ),
            ]),
            Line::from(vec![
                Span::styled(
                    "4. ",
                    Style::default()
                        .fg(self.theme.accent_alt)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::raw("Then SHIFT + PAD 14 -> IMPORT -> PROJECT to load your animation."),
            ]),
            Line::from(""),
            Line::from(vec![
                self.theme.key_span("g / Esc"),
                self.theme.label_span(" Close"),
            ]),
        ];

        frame.render_widget(Paragraph::new(lines).wrap(Wrap { trim: true }), inner);
    }

    fn draw_confirm_clear_modal(&self, frame: &mut ratatui::Frame, area: Rect) {
        let popup = Self::centered_popup(area, 54, 7);
        frame.render_widget(Clear, popup);
        let block = self.theme.modal_block("CONFIRM CLEAR SAMPLE CRATE");
        let inner = block.inner(popup);
        frame.render_widget(block, popup);

        let count = self.crate_state.staged_samples.len();
        let lines = vec![
            Line::from(Span::styled(
                format!("Remove all {count} staged sample(s) from the crate?"),
                Style::default()
                    .fg(self.theme.fg)
                    .add_modifier(Modifier::BOLD),
            )),
            Line::from(Span::styled(
                "Source files on disk are never modified.",
                Style::default().fg(self.theme.fg_muted),
            )),
            Line::from(""),
            Line::from(vec![
                self.theme.key_span("y / Enter"),
                self.theme.label_span(" Confirm Clear   "),
                self.theme.key_span("n / Esc"),
                self.theme.label_span(" Cancel"),
            ]),
        ];
        frame.render_widget(Paragraph::new(lines).wrap(Wrap { trim: true }), inner);
    }

    fn draw_event_log_modal(&self, frame: &mut ratatui::Frame, area: Rect) {
        let popup = Self::centered_popup(area, 76, 16);
        frame.render_widget(Clear, popup);
        let title = format!("EVENT LOG ({}/{})", self.event_log.len(), MAX_EVENT_LOG);
        let block = self.theme.modal_block(&title);
        let inner = block.inner(popup);
        frame.render_widget(block, popup);

        let rows = Layout::vertical([Constraint::Fill(1), Constraint::Length(1)]).split(inner);

        let avail = rows[0].height as usize;
        let total = self.event_log.len();
        let max_offset = total.saturating_sub(avail);
        let start = max_offset.saturating_sub(self.log_scroll);

        let lines: Vec<Line<'_>> = self
            .event_log
            .iter()
            .skip(start)
            .take(avail)
            .map(|entry| {
                let (glyph, col) = match entry.level {
                    LogLevel::Info => ("·", self.theme.fg_muted),
                    LogLevel::Success => ("✓", self.theme.ok),
                    LogLevel::Warn => ("⚠", self.theme.warn),
                    LogLevel::Error => ("✗", self.theme.err),
                };
                Line::from(vec![
                    Span::styled(
                        format!("{} ", entry.timestamp),
                        Style::default().fg(self.theme.fg_muted),
                    ),
                    Span::styled(
                        format!("{glyph} "),
                        Style::default().fg(col).add_modifier(Modifier::BOLD),
                    ),
                    Span::styled(&entry.message, Style::default().fg(self.theme.fg)),
                ])
            })
            .collect();

        frame.render_widget(Paragraph::new(lines), rows[0]);

        if rows[1].height > 0 {
            frame.render_widget(
                Paragraph::new(Line::from(vec![
                    self.theme.key_span("j/k"),
                    self.theme.label_span(" scroll  "),
                    self.theme.key_span("L / Esc"),
                    self.theme.label_span(" close"),
                ])),
                rows[1],
            );
        }
    }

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
                        .map(|e| e.path.clone())
                        .unwrap_or_else(|| b.current_dir.clone());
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

    fn handle_mouse(&mut self, mouse: MouseEvent) {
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

    fn handle_paste(&mut self, text: &str) {
        let paths = parse_pasted_paths(text);
        if paths.is_empty() {
            if self.current_tab == AppTab::SampleCrate
                && self.crate_state.input_mode != CrateInputMode::Normal
            {
                let clean = sanitize_display(text);
                match self.crate_state.input_mode {
                    CrateInputMode::EditingFilter => {
                        self.crate_state.search_filter.push_str(&clean)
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
            if is_image_extension(&p) {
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

    fn adjust_gain(&mut self, delta: f32) {
        self.volume_percent = (self.volume_percent + delta).clamp(0.0, 150.0);
        self.state.set_monitor_gain(self.volume_percent / 100.0);
    }

    fn reset_clips(&mut self) {
        self.clip_l_time = None;
        self.clip_r_time = None;
    }

    fn toggle_speakers(&self) {
        let new_unlinked = !self.state.is_local_monitor_unlinked();
        let _ = self
            .command_sender
            .send(AudioCommand::SetLocalMonitorMute(new_unlinked));
    }

    fn cycle_sink(&self, delta: isize) {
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

const fn rect_contains(rect: Rect, col: u16, row: u16) -> bool {
    col >= rect.x && col < rect.x + rect.width && row >= rect.y && row < rect.y + rect.height
}

fn is_image_extension(path: &std::path::Path) -> bool {
    let Some(ext) = path.extension().and_then(|e| e.to_str()) else {
        return false;
    };
    matches!(
        ext.to_lowercase().as_str(),
        "gif" | "png" | "jpg" | "jpeg" | "webp" | "bmp"
    )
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sample_crate::model::StagedSample;
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;
    use ringbuf::traits::Split;

    fn dummy_sample(name: &str) -> StagedSample {
        StagedSample {
            source_path: PathBuf::from(format!("/tmp/{name}.wav")),
            clean_name: name.to_string(),
            sample_rate: 48000,
            channels: 1,
            duration_secs: 0.5,
            peak_db: -3.0,
            waveform_overview: vec![0.4; 64],
            is_mono: true,
        }
    }

    #[test]
    fn test_crate_selection_stable_after_delete_and_filter() {
        let mut crate_state = CrateState::with_start_dir(std::env::temp_dir());
        crate_state.push_staged_sample(dummy_sample("kick_01"), None);
        crate_state.push_staged_sample(dummy_sample("snare_02"), None);
        crate_state.push_staged_sample(dummy_sample("kick_03"), None);

        crate_state.select_next();
        assert_eq!(
            crate_state.selected_sample().map(|s| s.clean_name.as_str()),
            Some("snare_02")
        );
        crate_state.move_selected_up();
        assert_eq!(crate_state.selected_index(), Some(0));
        assert_eq!(
            crate_state.selected_sample().map(|s| s.clean_name.as_str()),
            Some("snare_02")
        );

        let rb = ringbuf::HeapRb::<f32>::new(64);
        let (prod, _cons) = rb.split();
        let preview = PreviewPlayer::new(prod);
        crate_state.select_next();
        assert_eq!(
            crate_state.selected_sample().map(|s| s.clean_name.as_str()),
            Some("kick_01")
        );
        crate_state.remove_selected(&preview);
        assert_eq!(
            crate_state.selected_sample().map(|s| s.clean_name.as_str()),
            Some("kick_03")
        );
    }

    #[test]
    fn test_stale_slice_result_discarded_by_request_id() {
        let mut crate_state = CrateState::with_start_dir(std::env::temp_dir());
        let s1 = dummy_sample("loop_a");
        let s2 = dummy_sample("loop_b");
        let p1 = s1.source_path.clone();
        let p2 = s2.source_path.clone();
        crate_state.push_staged_sample(s1, None);
        crate_state.push_staged_sample(s2, None);
        crate_state.auto_chop_enabled = true;

        let Some(UiEffect::ComputeSlices {
            request_id: req1, ..
        }) = crate_state.request_slices_if_needed()
        else {
            panic!("expected ComputeSlices effect");
        };

        crate_state.select_next();
        let Some(UiEffect::ComputeSlices {
            request_id: req2, ..
        }) = crate_state.request_slices_if_needed()
        else {
            panic!("expected ComputeSlices effect");
        };
        assert_ne!(req1, req2);

        assert!(!crate_state.apply_slices_result(req1, p1, vec![0, 100], vec![0.0, 0.5]));
        assert!(crate_state.slices_loading);

        assert!(crate_state.apply_slices_result(req2, p2.clone(), vec![0, 200], vec![0.0, 0.5]));
        assert!(!crate_state.slices_loading);
        assert_eq!(crate_state.cached_slice_path.as_ref(), Some(&p2));
    }

    #[test]
    fn test_modal_captures_input_and_restores_focus() {
        let mut app = Sp404TuiApp::new_for_test();
        app.current_tab = AppTab::SampleCrate;
        app.crate_state.active_pane = CratePane::Staged;
        app.crate_state
            .push_staged_sample(dummy_sample("hat_01"), None);

        app.handle_key(KeyEvent::from(KeyCode::Char('C')));
        assert_eq!(app.active_modal, ActiveModal::ConfirmClearCrate);

        app.handle_key(KeyEvent::from(KeyCode::Char('1')));
        app.handle_key(KeyEvent::from(KeyCode::Char('q')));
        assert_eq!(app.current_tab, AppTab::SampleCrate);
        assert!(!app.should_quit);
        assert_eq!(app.crate_state.staged_samples.len(), 1);

        app.handle_key(KeyEvent::from(KeyCode::Esc));
        assert_eq!(app.active_modal, ActiveModal::None);
        assert_eq!(app.current_tab, AppTab::SampleCrate);
        assert_eq!(app.crate_state.active_pane, CratePane::Staged);
        assert_eq!(app.crate_state.staged_samples.len(), 1);
    }

    #[test]
    fn test_render_all_tabs_across_scaling_matrix() {
        let mut app = Sp404TuiApp::new_for_test();
        app.crate_state
            .push_staged_sample(dummy_sample("kick_01"), None);

        let geometries = [
            (160, 45), // ultrawide
            (112, 30), // standard floating
            (80, 24),  // classic terminal
            (120, 13), // short-wide horizontal split
            (55, 40),  // tall-narrow vertical split
            (40, 12),  // tiny compact pane
            (0, 0),    // transient zero resize
        ];

        for (w, h) in geometries {
            let mut terminal = Terminal::new(TestBackend::new(w, h)).unwrap();
            for tab in [AppTab::StreamHud, AppTab::SampleCrate, AppTab::OledStudio] {
                app.current_tab = tab;
                app.active_modal = ActiveModal::None;
                terminal
                    .draw(|f| app.draw(f, -12.0, -14.0, false, false))
                    .unwrap();
            }

            // Test every modal across every geometry
            for modal in [
                ActiveModal::Help,
                ActiveModal::HardwareGuide,
                ActiveModal::ConfirmClearCrate,
                ActiveModal::EventLog,
                ActiveModal::ExportCrate,
            ] {
                app.active_modal = modal;
                terminal
                    .draw(|f| app.draw(f, -12.0, -14.0, false, false))
                    .unwrap();
            }

            // Test native FilePicker modal across every geometry
            app.open_file_picker(PickerPurpose::OledImage);
            terminal
                .draw(|f| app.draw(f, -12.0, -14.0, false, false))
                .unwrap();
            app.modal_browser = None;
            app.active_modal = ActiveModal::None;
        }

        // Verify expected text on standard 112x30 OLED view
        app.current_tab = AppTab::OledStudio;
        app.active_modal = ActiveModal::None;
        let mut terminal = Terminal::new(TestBackend::new(112, 30)).unwrap();
        terminal
            .draw(|f| app.draw(f, -12.0, -14.0, false, false))
            .unwrap();
        let buffer_text: String = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|c| c.symbol())
            .collect();
        assert!(buffer_text.contains("OLED 128×64"));
        assert!(buffer_text.contains("CONTROLS"));
    }
}
