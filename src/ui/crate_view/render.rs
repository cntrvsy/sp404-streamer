//! Pure multi-breakpoint rendering for Sample Crate (`Browser` + `Staged` + `Export Modal`).

use ratatui::Frame;
use ratatui::layout::{Alignment, Constraint, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{
    Cell, Clear, Gauge, List, ListItem, ListState, Paragraph, Row, Table, TableState,
};

use crate::audio::PreviewPlayer;
use crate::sample_crate::model::StagedSample;
use crate::ui::app::HitAreas;
use crate::ui::file_browser::render_file_browser;
use crate::ui::theme::{Theme, sanitize_display, truncate_display};
use crate::ui::widgets::WaveformWidget;

use super::{CrateInputMode, CratePane, CrateState, ExportField, ExportProgress};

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
