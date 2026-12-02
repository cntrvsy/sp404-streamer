//! Main Ratatui TUI application frame, input router, and hardware status coordinator.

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
use ratatui::Terminal;
use ratatui::backend::CrosstermBackend;
use ratatui::layout::{Alignment, Constraint, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Clear, Paragraph, Wrap};
use strum::{Display, EnumIter, IntoStaticStr};

use crate::audio::command::AudioCommand;
use crate::audio::preview_player::PreviewPlayer;
use crate::audio::state::SharedAudioState;
use crate::ui::crate_view::{self, CrateInputMode, CrateState};
use crate::ui::screen_view::{self, ScreenStudioState};
use crate::ui::stream_view::{self, StreamControl, StreamMetrics};
use crate::ui::theme::RolandTheme;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Display, EnumIter, IntoStaticStr)]
pub enum AppTab {
    #[strum(to_string = "STREAM HUD")]
    StreamHud,
    #[strum(to_string = "SAMPLE CRATE")]
    SampleCrate,
    #[strum(to_string = "OLED STUDIO")]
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

/// Interactive screen rectangles updated each draw pass for mouse routing.
#[derive(Debug, Default, Clone, Copy)]
pub struct HitAreas {
    pub tabs: [Rect; 3],
    pub gain_bar: Option<Rect>,
    pub waveform: Option<Rect>,
    pub sample_table: Option<Rect>,
    pub oled_bezel: Option<Rect>,
}

pub struct Sp404TuiApp {
    state: Arc<SharedAudioState>,
    command_sender: mpsc::Sender<AudioCommand>,
    preview_player: PreviewPlayer,
    crate_state: CrateState,
    screen_state: ScreenStudioState,
    current_tab: AppTab,
    stream_focus: StreamControl,

    // Smooth peak hold
    peak_hold_l: f32,
    peak_hold_r: f32,
    last_peak_update: Instant,

    // Clip hold timer
    clip_l_time: Option<Instant>,
    clip_r_time: Option<Instant>,

    // Local monitor gain UI cache
    volume_percent: f32,

    show_help: bool,
    hit_areas: HitAreas,
    should_quit: bool,
}

impl Sp404TuiApp {
    pub fn new(
        state: Arc<SharedAudioState>,
        command_sender: mpsc::Sender<AudioCommand>,
        preview_player: PreviewPlayer,
    ) -> Self {
        let initial_gain = state.get_monitor_gain();
        let volume_percent = if initial_gain <= 0.01 {
            100.0
        } else {
            initial_gain * 100.0
        };
        state.set_monitor_gain(volume_percent / 100.0);

        let _ = command_sender.send(AudioCommand::RefreshSinks);

        Self {
            state,
            command_sender,
            preview_player,
            crate_state: CrateState::default(),
            screen_state: ScreenStudioState::default(),
            current_tab: AppTab::StreamHud,
            stream_focus: StreamControl::Gain,
            peak_hold_l: -60.0,
            peak_hold_r: -60.0,
            last_peak_update: Instant::now(),
            clip_l_time: None,
            clip_r_time: None,
            volume_percent,
            show_help: false,
            hit_areas: HitAreas::default(),
            should_quit: false,
        }
    }

    pub fn run(&mut self, terminal: &mut Terminal<CrosstermBackend<io::Stdout>>) -> io::Result<()> {
        while !self.should_quit {
            self.crate_state.refresh_sd_if_needed();
            self.screen_state
                .sync_default_project(self.crate_state.detected_sd.as_ref());
            self.screen_state.tick_animation();

            let (cur_l, cur_r, is_clipped_l, is_clipped_r) = self.update_meters();

            terminal.draw(|frame| {
                self.draw(frame, cur_l, cur_r, is_clipped_l, is_clipped_r);
            })?;

            let high_activity = self.state.is_connected()
                || self.preview_player.is_playing()
                || (self.current_tab == AppTab::OledStudio && self.screen_state.is_playing)
                || self.crate_state.export_status.lock().is_exporting();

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
        }
        Ok(())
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
        frame.render_widget(
            Block::default().style(Style::default().bg(RolandTheme::BG_OBSIDIAN)),
            root_area,
        );

        // Root 3-zone vertical layout: Header (4), Fluid Body (Fill), Footer (2)
        let zones = Layout::vertical([
            Constraint::Length(4),
            Constraint::Fill(1),
            Constraint::Length(2),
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
                };
                stream_view::render_stream_view(
                    frame,
                    zones[1],
                    &self.state,
                    self.volume_percent,
                    &metrics,
                    self.stream_focus,
                    &mut self.hit_areas,
                );
            }
            AppTab::SampleCrate => {
                crate_view::render_crate_view(
                    frame,
                    zones[1],
                    &mut self.crate_state,
                    &self.preview_player,
                    &mut self.hit_areas,
                );
            }
            AppTab::OledStudio => {
                screen_view::render_screen_view(
                    frame,
                    zones[1],
                    &self.screen_state,
                    self.crate_state.detected_sd.as_ref(),
                    &mut self.hit_areas,
                );
            }
        }

        self.draw_footer(frame, zones[2]);

        if self.show_help {
            self.draw_help_modal(frame, root_area);
        }
    }

    fn draw_header(&mut self, frame: &mut ratatui::Frame, area: Rect) {
        let block = Block::default()
            .borders(Borders::BOTTOM)
            .border_style(Style::default().fg(RolandTheme::BORDER))
            .style(Style::default().bg(RolandTheme::PANEL_BG));
        let inner = block.inner(area);
        frame.render_widget(block, area);

        let rows = Layout::vertical([Constraint::Length(1), Constraint::Length(2)]).split(inner);

        // Row 0: Brand + USB Audio Pill + SD Card Pill
        let header_cols =
            Layout::horizontal([Constraint::Percentage(45), Constraint::Percentage(55)])
                .split(rows[0]);

        let is_connected = self.state.is_connected();
        let (usb_dot, usb_col) = if is_connected {
            ("● USB 48kHz", RolandTheme::METER_GREEN)
        } else {
            ("○ USB WAIT", RolandTheme::TEXT_MUTED)
        };

        frame.render_widget(
            Paragraph::new(Line::from(vec![
                Span::styled(
                    " SP-404MKII",
                    Style::default()
                        .fg(RolandTheme::TEXT_PRIMARY)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::styled(
                    " STREAMER",
                    Style::default()
                        .fg(RolandTheme::ACCENT_ORANGE)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::raw("  "),
                Span::styled(
                    usb_dot,
                    Style::default().fg(usb_col).add_modifier(Modifier::BOLD),
                ),
            ])),
            header_cols[0],
        );

        let mut sd_spans = Vec::new();
        if let Some(ref sd) = self.crate_state.detected_sd {
            sd_spans.push(Span::styled(
                "● ",
                Style::default().fg(RolandTheme::METER_GREEN),
            ));
            sd_spans.push(Span::styled(
                format!("SD:{} ({}) ", sd.label, sd.free_space_formatted()),
                Style::default()
                    .fg(RolandTheme::TEXT_PRIMARY)
                    .add_modifier(Modifier::BOLD),
            ));
            if sd.is_read_only {
                sd_spans.push(Span::styled(
                    "[RO] ",
                    Style::default()
                        .fg(RolandTheme::METER_RED)
                        .add_modifier(Modifier::BOLD),
                ));
            }
            sd_spans.push(RolandTheme::key_span("E"));
            sd_spans.push(RolandTheme::label_span(" Eject "));
        } else if let Some(unmounted) = self.crate_state.unmounted_cards.first() {
            sd_spans.push(Span::styled(
                format!("○ CARD:{} ", unmounted.label),
                Style::default().fg(RolandTheme::ACCENT_AMBER),
            ));
            sd_spans.push(RolandTheme::key_span("M"));
            sd_spans.push(RolandTheme::label_span(" Mount "));
            sd_spans.push(RolandTheme::key_span("B"));
            sd_spans.push(RolandTheme::label_span(" Browse "));
        } else {
            sd_spans.push(Span::styled(
                "○ SD: None ",
                Style::default().fg(RolandTheme::TEXT_MUTED),
            ));
            sd_spans.push(RolandTheme::key_span("B"));
            sd_spans.push(RolandTheme::label_span(" Browse "));
        }
        sd_spans.push(RolandTheme::key_span("R"));
        sd_spans.push(RolandTheme::label_span(" Scan "));

        frame.render_widget(
            Paragraph::new(Line::from(sd_spans)).alignment(Alignment::Right),
            header_cols[1],
        );

        // Row 1: 3 Equal-Width Navigation Tabs
        let tab_cols = Layout::horizontal([
            Constraint::Ratio(1, 3),
            Constraint::Ratio(1, 3),
            Constraint::Ratio(1, 3),
        ])
        .split(rows[1]);

        let tabs = [
            (AppTab::StreamHud, "1", "STREAM HUD"),
            (AppTab::SampleCrate, "2", "SAMPLE CRATE"),
            (AppTab::OledStudio, "3", "OLED STUDIO"),
        ];

        for (i, &(tab, key, label)) in tabs.iter().enumerate() {
            self.hit_areas.tabs[i] = tab_cols[i];
            let selected = self.current_tab == tab;
            let style = if selected {
                Style::default()
                    .fg(RolandTheme::TEXT_ON_ACCENT)
                    .bg(RolandTheme::ACCENT_ORANGE)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default()
                    .fg(RolandTheme::TEXT_SECONDARY)
                    .bg(RolandTheme::WELL_BG)
            };
            let tab_line = Line::from(Span::styled(format!(" [{key}] {label} "), style));
            frame.render_widget(
                Paragraph::new(tab_line)
                    .alignment(Alignment::Center)
                    .style(style),
                tab_cols[i],
            );
        }
    }

    fn draw_footer(&self, frame: &mut ratatui::Frame, area: Rect) {
        let cols = Layout::horizontal([Constraint::Fill(1), Constraint::Length(28)]).split(area);

        let (badge, detail) = match self.current_tab {
            AppTab::StreamHud => (
                "DISCORD / OBS:",
                "Stream SP-404MKII audio via PipeWire node",
            ),
            AppTab::SampleCrate => ("CONFORM TARGET:", "48kHz • 16-bit PCM (SD Native)"),
            AppTab::OledStudio => ("OLED TARGET:", "128×64 • 1-bit BMP (PROJECT_XX/PICTURE)"),
        };

        let left_lines = vec![
            Line::from(vec![
                Span::styled(
                    format!(" {badge} "),
                    Style::default()
                        .fg(RolandTheme::ACCENT_ORANGE)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::styled(detail, Style::default().fg(RolandTheme::TEXT_MUTED)),
            ]),
            Line::from(vec![
                Span::raw(" "),
                RolandTheme::key_span("1/2/3"),
                RolandTheme::label_span(" Tabs  "),
                RolandTheme::key_span("Tab"),
                RolandTheme::label_span(" Cycle  "),
                RolandTheme::key_span("?"),
                RolandTheme::label_span(" Help  "),
                RolandTheme::key_span("q"),
                RolandTheme::label_span(" Quit"),
            ]),
        ];

        let right_lines = vec![
            Line::from(vec![
                Span::styled("with ", Style::default().fg(RolandTheme::TEXT_MUTED)),
                Span::styled("♥ ", Style::default().fg(RolandTheme::METER_RED)),
                Span::styled(
                    "frStudios ",
                    Style::default()
                        .fg(RolandTheme::ACCENT_AMBER)
                        .add_modifier(Modifier::BOLD),
                ),
            ]),
            Line::from(Span::styled(
                concat!("v", env!("CARGO_PKG_VERSION"), " Ratatui TUI "),
                Style::default().fg(RolandTheme::TEXT_MUTED),
            )),
        ];

        frame.render_widget(
            Paragraph::new(left_lines).style(Style::default().bg(RolandTheme::PANEL_BG)),
            cols[0],
        );
        frame.render_widget(
            Paragraph::new(right_lines)
                .alignment(Alignment::Right)
                .style(Style::default().bg(RolandTheme::PANEL_BG)),
            cols[1],
        );
    }

    fn draw_help_modal(&self, frame: &mut ratatui::Frame, area: Rect) {
        let w = 72.min(area.width.saturating_sub(4)).max(30);
        let h = 18.min(area.height.saturating_sub(2)).max(10);
        let popup = Rect {
            x: area.x + (area.width.saturating_sub(w)) / 2,
            y: area.y + (area.height.saturating_sub(h)) / 2,
            width: w,
            height: h,
        };

        frame.render_widget(Clear, popup);
        let block = RolandTheme::rack_block("KEYBOARD & MOUSE CONTROLS (?)", true);
        let inner = block.inner(popup);
        frame.render_widget(block, popup);

        let lines = vec![
            Line::from(Span::styled(
                "GLOBAL",
                Style::default()
                    .fg(RolandTheme::ACCENT_ORANGE)
                    .add_modifier(Modifier::BOLD),
            )),
            Line::from(
                "  1 / 2 / 3 / Tab    Switch tabs  |  M Mount  E Eject  B Browse  R Rescan SD",
            ),
            Line::from("  ? / Esc            Help modal   |  q / Ctrl+C Quit cleanly"),
            Line::from(""),
            Line::from(Span::styled(
                "1. STREAM HUD",
                Style::default()
                    .fg(RolandTheme::ACCENT_ORANGE)
                    .add_modifier(Modifier::BOLD),
            )),
            Line::from("  ↑/↓ Select row  |  ←/→ Adjust Gain / Cycle Sink  |  0 Unity Gain (100%)"),
            Line::from(
                "  m / Space Toggle PC Speakers Pass-Through  |  s Cycle Sink  |  c Reset Clip",
            ),
            Line::from(""),
            Line::from(Span::styled(
                "2. SAMPLE CRATE",
                Style::default()
                    .fg(RolandTheme::ACCENT_ORANGE)
                    .add_modifier(Modifier::BOLD),
            )),
            Line::from(
                "  ↑/↓ Select  |  Ctrl+↑/↓ Reorder  |  Space Audition  |  Del Remove  |  / Filter",
            ),
            Line::from(
                "  a +Files  A +Folder  |  h Auto-Chop  [/] Slices  g Grid/Trans  X Export Slices",
            ),
            Line::from(
                "  e Rename Kit  |  n Norm  t Trim  f De-Click  d TPDF  p Pad 01-16  |  w Write SD",
            ),
            Line::from(""),
            Line::from(Span::styled(
                "3. OLED STUDIO (128×64 BRAILLE)",
                Style::default()
                    .fg(RolandTheme::ACCENT_ORANGE)
                    .add_modifier(Modifier::BOLD),
            )),
            Line::from(
                "  Space Play/Pause  |  ←/→ Step Frame  |  [/] FPS  |  t Amber Tint  |  o/p/d Source",
            ),
            Line::from(
                "  m Mode  -/+ Thresh  ,/. Contrast  i Invert  0 Reset  |  s/S Slot  k Pack  w Sync",
            ),
        ];

        frame.render_widget(Paragraph::new(lines).wrap(Wrap { trim: true }), inner);
    }

    fn handle_key(&mut self, key: KeyEvent) {
        // Ctrl+C always quits cleanly
        if key.modifiers.contains(KeyModifiers::CONTROL)
            && matches!(key.code, KeyCode::Char('c') | KeyCode::Char('C'))
        {
            self.crate_state
                .export_cancel_flag
                .store(true, Ordering::Relaxed);
            self.should_quit = true;
            return;
        }

        // Route text input exclusively while typing inside Sample Crate
        if self.current_tab == AppTab::SampleCrate
            && self.crate_state.input_mode != CrateInputMode::Normal
        {
            self.handle_crate_text_input(key);
            return;
        }

        if self.show_help {
            if matches!(
                key.code,
                KeyCode::Esc | KeyCode::Char('?') | KeyCode::Char('q')
            ) {
                self.show_help = false;
            }
            return;
        }

        if self.current_tab == AppTab::OledStudio
            && self.screen_state.show_hardware_guide
            && matches!(key.code, KeyCode::Esc | KeyCode::Char('g'))
        {
            self.screen_state.show_hardware_guide = false;
            return;
        }

        // Cancel in-flight export on Esc
        if key.code == KeyCode::Esc && self.crate_state.export_status.lock().is_exporting() {
            self.crate_state
                .export_cancel_flag
                .store(true, Ordering::Relaxed);
            return;
        }

        // Global navigation & hardware storage keys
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
                self.current_tab = self.current_tab.next();
                return;
            }
            KeyCode::BackTab => {
                self.current_tab = self.current_tab.prev();
                return;
            }
            KeyCode::Char('?') => {
                self.show_help = !self.show_help;
                return;
            }
            KeyCode::Char('q') => {
                self.should_quit = true;
                return;
            }
            KeyCode::Char('M') => {
                self.crate_state.mount_first_unmounted();
                return;
            }
            KeyCode::Char('E') => {
                self.crate_state.eject_sd();
                return;
            }
            KeyCode::Char('B') => {
                self.crate_state.browse_sd_folder();
                return;
            }
            KeyCode::Char('R') => {
                self.crate_state.force_refresh_sd();
                self.crate_state.status_message =
                    Some(("Rescanned SD storage devices".into(), false));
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
                StreamControl::Gain => self.adjust_gain(-5.0),
                StreamControl::Sink => self.cycle_sink(-1),
                StreamControl::Speakers => self.toggle_speakers(),
            },
            KeyCode::Right | KeyCode::Char('l') => match self.stream_focus {
                StreamControl::Gain => self.adjust_gain(5.0),
                StreamControl::Sink => self.cycle_sink(1),
                StreamControl::Speakers => self.toggle_speakers(),
            },
            KeyCode::Char('0') => {
                self.volume_percent = 100.0;
                self.state.set_monitor_gain(1.0);
            }
            KeyCode::Char('m') => self.toggle_speakers(),
            KeyCode::Char(' ') | KeyCode::Enter => {
                if self.stream_focus == StreamControl::Speakers {
                    self.toggle_speakers();
                } else if self.stream_focus == StreamControl::Sink {
                    self.cycle_sink(1);
                }
            }
            KeyCode::Char('s') => self.cycle_sink(1),
            KeyCode::Char('r') => {
                let _ = self.command_sender.send(AudioCommand::RefreshSinks);
            }
            KeyCode::Char('c') => {
                self.clip_l_time = None;
                self.clip_r_time = None;
            }
            _ => {}
        }
    }

    fn handle_crate_key(&mut self, key: KeyEvent) {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        match key.code {
            KeyCode::Up | KeyCode::Char('k') => {
                if ctrl {
                    self.crate_state.move_selected_up();
                } else {
                    self.crate_state.select_prev();
                }
            }
            KeyCode::Down | KeyCode::Char('j') => {
                if ctrl {
                    self.crate_state.move_selected_down();
                } else {
                    self.crate_state.select_next();
                }
            }
            KeyCode::Char(' ') => self.crate_state.toggle_audition(&self.preview_player),
            KeyCode::Delete | KeyCode::Backspace => {
                self.crate_state.remove_selected(&self.preview_player);
            }
            KeyCode::Esc => {
                if !self.crate_state.search_filter.is_empty() {
                    self.crate_state.search_filter.clear();
                }
            }
            KeyCode::Char('/') => {
                self.crate_state.input_mode = CrateInputMode::EditingFilter;
            }
            KeyCode::Char('e') => {
                self.crate_state.input_mode = CrateInputMode::EditingKitName;
            }
            KeyCode::Char('a') => self.crate_state.open_add_files_dialog(),
            KeyCode::Char('A') => self.crate_state.open_add_folder_dialog(),
            KeyCode::Char('C') => self.crate_state.clear_all(&self.preview_player),
            KeyCode::Char('h') => {
                self.crate_state.auto_chop_enabled = !self.crate_state.auto_chop_enabled;
            }
            KeyCode::Char('[') => self.crate_state.cycle_chop_slice_count(false),
            KeyCode::Char(']') => self.crate_state.cycle_chop_slice_count(true),
            KeyCode::Char('g') => {
                self.crate_state.chop_even_grid = !self.crate_state.chop_even_grid;
            }
            KeyCode::Char('-') => self.crate_state.adjust_chop_sensitivity(-0.05),
            KeyCode::Char('+') | KeyCode::Char('=') => {
                self.crate_state.adjust_chop_sensitivity(0.05);
            }
            KeyCode::Char('X') => self.crate_state.export_selected_chop(),
            KeyCode::Char('n') => {
                self.crate_state.options.normalize_peak = !self.crate_state.options.normalize_peak;
            }
            KeyCode::Char('t') => {
                self.crate_state.options.trim_start_silence =
                    !self.crate_state.options.trim_start_silence;
            }
            KeyCode::Char('f') => {
                self.crate_state.options.micro_fades = !self.crate_state.options.micro_fades;
            }
            KeyCode::Char('d') => {
                self.crate_state.options.tpdf_dither = !self.crate_state.options.tpdf_dither;
            }
            KeyCode::Char('p') => {
                self.crate_state.options.pad_numbered = !self.crate_state.options.pad_numbered;
            }
            KeyCode::Char('w') | KeyCode::Enter => self.crate_state.execute_export(),
            _ => {}
        }
    }

    fn handle_screen_key(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Char(' ') => {
                self.screen_state.is_playing = !self.screen_state.is_playing;
            }
            KeyCode::Left => self.screen_state.step_back(),
            KeyCode::Right => self.screen_state.step_forward(),
            KeyCode::Char('[') => self.screen_state.cycle_fps_down(),
            KeyCode::Char(']') => self.screen_state.cycle_fps_up(),
            KeyCode::Char('t') => {
                self.screen_state.amber_preview = !self.screen_state.amber_preview;
            }
            KeyCode::Char('o') => self.screen_state.open_load_image_dialog(),
            KeyCode::Char('p') => self.screen_state.paste_from_clipboard(),
            KeyCode::Char('d') => self.screen_state.cycle_preset(),
            KeyCode::Char('m') => self.screen_state.cycle_dither_mode(),
            KeyCode::Char('-') => self.screen_state.adjust_threshold(-4),
            KeyCode::Char('+') | KeyCode::Char('=') => self.screen_state.adjust_threshold(4),
            KeyCode::Char(',') => self.screen_state.adjust_contrast(-0.05),
            KeyCode::Char('.') => self.screen_state.adjust_contrast(0.05),
            KeyCode::Char('i') => {
                self.screen_state.adjustments.invert = !self.screen_state.adjustments.invert;
                self.screen_state.redither_all();
            }
            KeyCode::Char('0') => {
                self.screen_state.adjustments = Default::default();
                self.screen_state.redither_all();
            }
            KeyCode::Char('s') => self.screen_state.step_project_slot(1),
            KeyCode::Char('S') => self.screen_state.step_project_slot(-1),
            KeyCode::Char('k') => self.screen_state.cycle_export_target(),
            KeyCode::Char('w') | KeyCode::Enter => {
                self.screen_state
                    .sync_to_sd(self.crate_state.detected_sd.as_ref());
            }
            KeyCode::Char('f') => self.screen_state.open_export_folder_dialog(),
            KeyCode::Char('g') => {
                self.screen_state.show_hardware_guide = !self.screen_state.show_hardware_guide;
            }
            _ => {}
        }
    }

    fn handle_mouse(&mut self, mouse: MouseEvent) {
        let col = mouse.column;
        let row = mouse.row;

        match mouse.kind {
            MouseEventKind::Down(MouseButton::Left) => {
                // Tab switching
                let tab_order = [AppTab::StreamHud, AppTab::SampleCrate, AppTab::OledStudio];
                for (i, rect) in self.hit_areas.tabs.iter().enumerate() {
                    if rect_contains(*rect, col, row) {
                        self.current_tab = tab_order[i];
                        return;
                    }
                }

                // Gain bar click
                if self.current_tab == AppTab::StreamHud
                    && let Some(rect) = self.hit_areas.gain_bar
                    && rect_contains(rect, col, row)
                    && rect.width > 1
                {
                    let ratio = f32::from(col - rect.x) / f32::from(rect.width.saturating_sub(1));
                    self.volume_percent = (ratio * 150.0).clamp(0.0, 150.0);
                    self.state.set_monitor_gain(self.volume_percent / 100.0);
                    self.stream_focus = StreamControl::Gain;
                    return;
                }

                // Sample Crate table click
                if self.current_tab == AppTab::SampleCrate
                    && let Some(rect) = self.hit_areas.sample_table
                    && rect_contains(rect, col, row)
                {
                    let visible = self.crate_state.filtered_indices();
                    let clicked_row =
                        self.crate_state.table_state.offset() + usize::from(row - rect.y);
                    if let Some(&orig_idx) = visible.get(clicked_row) {
                        self.crate_state.selected_index = Some(orig_idx);
                    }
                    return;
                }

                // Waveform seek click
                if self.current_tab == AppTab::SampleCrate
                    && let Some(rect) = self.hit_areas.waveform
                    && rect_contains(rect, col, row)
                    && rect.width > 1
                {
                    let ratio = f32::from(col - rect.x) / f32::from(rect.width.saturating_sub(1));
                    self.crate_state
                        .seek_selected(ratio.clamp(0.0, 1.0), &self.preview_player);
                    return;
                }

                // OLED bezel click -> toggle play/pause
                if self.current_tab == AppTab::OledStudio
                    && let Some(rect) = self.hit_areas.oled_bezel
                    && rect_contains(rect, col, row)
                {
                    self.screen_state.is_playing = !self.screen_state.is_playing;
                }
            }
            MouseEventKind::ScrollUp => {
                if self.current_tab == AppTab::SampleCrate {
                    self.crate_state.select_prev();
                } else if self.current_tab == AppTab::StreamHud {
                    self.adjust_gain(5.0);
                }
            }
            MouseEventKind::ScrollDown => {
                if self.current_tab == AppTab::SampleCrate {
                    self.crate_state.select_next();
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
            return;
        }

        let mut loaded_oled = false;
        let mut loaded_audio = false;

        for path in paths {
            if is_image_extension(&path) {
                self.screen_state.load_file(&path);
                loaded_oled = true;
            } else if path.is_dir() || crate_view::is_supported_audio_extension(&path) {
                self.crate_state.ingest_path(&path);
                loaded_audio = true;
            }
        }

        if loaded_oled && !loaded_audio {
            self.current_tab = AppTab::OledStudio;
        } else if loaded_audio && !loaded_oled {
            self.current_tab = AppTab::SampleCrate;
        }
    }

    fn adjust_gain(&mut self, delta: f32) {
        self.volume_percent = (self.volume_percent + delta).clamp(0.0, 150.0);
        self.state.set_monitor_gain(self.volume_percent / 100.0);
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

        // Slot 0 = None (System Default), Slots 1..=N = available sinks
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
