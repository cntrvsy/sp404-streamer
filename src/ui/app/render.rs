//! Pure 1-line chrome and modal rendering for `Sp404TuiApp`.

use std::time::Duration;

use ratatui::layout::{Alignment, Constraint, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Clear, Paragraph, Wrap};

use crate::ui::crate_view::{self, CratePane};
use crate::ui::file_browser::render_file_browser;
use crate::ui::screen_view;
use crate::ui::stream_view::{self, StreamMetrics};
use crate::ui::theme::truncate_display;
use crate::ui::worker::LogLevel;

use super::{ActiveModal, AppTab, MAX_EVENT_LOG, PickerPurpose, Sp404TuiApp};

impl Sp404TuiApp {
    pub(super) fn draw(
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
            Line::from(
                "  [/] Slices | g Grid/Trans | -/+ Sens | X Chop export | O/A OS picker | w Export",
            ),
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
}
