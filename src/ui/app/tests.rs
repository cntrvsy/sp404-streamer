use super::*;
use crate::sample_crate::model::StagedSample;
use crate::ui::crate_view::CratePane;
use crate::ui::worker::UiEffect;
use crossterm::event::{KeyCode, KeyEvent};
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
    let preview = PreviewPlayer::new(prod).expect("Failed to spawn test preview player");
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
