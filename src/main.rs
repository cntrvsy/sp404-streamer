//! SP-404MKII Streamer, Sample Crate & OLED Studio (Ratatui TUI)
//!
//! A lightweight, zero-configuration PipeWire audio bridge, 48kHz/16-bit WAV
//! sample conformer, and 128×64 monochrome OLED studio for Roland SP-404MKII
//! users on Linux.

pub mod audio;
pub mod oled_studio;
pub mod sample_crate;
pub mod ui;

use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use crossterm::event::{
    DisableBracketedPaste, DisableMouseCapture, EnableBracketedPaste, EnableMouseCapture,
};
use crossterm::execute;
use crossterm::terminal::{
    EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode,
};
use ratatui::Terminal;
use ratatui::backend::CrosstermBackend;
use tracing::info;

use audio::{PipewireClient, SharedAudioState};
use ui::Sp404TuiApp;

fn open_log_writer() -> Mutex<Box<dyn Write + Send>> {
    let log_path = std::env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .filter(|p| !p.as_os_str().is_empty())
        .map(|state_dir| {
            let app_dir = state_dir.join("sp404-streamer");
            let _ = fs::create_dir_all(&app_dir);
            app_dir.join("sp404-streamer.log")
        })
        .unwrap_or_else(|| PathBuf::from("/tmp/sp404-streamer.log"));

    let writer: Box<dyn Write + Send> =
        match OpenOptions::new().create(true).append(true).open(log_path) {
            Ok(file) => Box::new(file),
            Err(_) => Box::new(io::sink()),
        };

    Mutex::new(writer)
}

fn setup_terminal() -> io::Result<Terminal<CrosstermBackend<io::Stdout>>> {
    enable_raw_mode()?;
    let mut stdout = io::stdout();
    if let Err(err) = execute!(
        stdout,
        EnterAlternateScreen,
        EnableMouseCapture,
        EnableBracketedPaste
    ) {
        let _ = disable_raw_mode();
        return Err(err);
    }
    Terminal::new(CrosstermBackend::new(stdout))
}

fn restore_terminal() {
    let mut stdout = io::stdout();
    let _ = execute!(
        stdout,
        DisableBracketedPaste,
        DisableMouseCapture,
        LeaveAlternateScreen
    );
    let _ = disable_raw_mode();
}

fn main() -> io::Result<()> {
    // 1. Initialize file-backed logging so logs never corrupt the alternate screen
    let log_writer = open_log_writer();
    tracing_subscriber::fmt()
        .with_ansi(false)
        .with_writer(log_writer)
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .init();

    info!("Starting SP-404MKII Streamer TUI...");

    // 2. Install panic hook before entering raw mode so terminal is always restored cleanly
    let previous_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |panic_info| {
        restore_terminal();
        previous_hook(panic_info);
    }));

    // 3. Initialize shared audio state & PipeWire engine threads
    let audio_state = SharedAudioState::new();
    let (_pipewire_client, command_tx, preview_player) =
        PipewireClient::start(Arc::clone(&audio_state));

    // 4. Enter alternate screen & launch Ratatui event loop
    let mut terminal = setup_terminal()?;
    let mut app = Sp404TuiApp::new(audio_state, command_tx, preview_player);
    let run_result = app.run(&mut terminal);

    restore_terminal();
    run_result
}
