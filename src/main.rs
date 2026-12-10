//! SP-404MKII Streamer, Sample Crate & OLED Studio (Ratatui TUI)
//!
//! A lightweight, zero-configuration PipeWire audio bridge, 48kHz/16-bit WAV
//! sample conformer, and 128×64 monochrome OLED studio for Roland SP-404MKII
//! users on Linux.

mod audio;
mod desktop;
mod oled_studio;
mod sample_crate;
mod ui;

use std::ffi::OsString;
use std::fs::{self, OpenOptions};
use std::io::{self, IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;

use tracing::info;

use audio::{PipewireClient, SharedAudioState};
use desktop::APP_ID;
use ui::Sp404TuiApp;
use ui::terminal::TerminalGuard;
use ui::theme::{ColorOverride, Theme};

fn open_log_writer() -> Mutex<Box<dyn Write + Send>> {
    let log_path = std::env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .filter(|p| !p.as_os_str().is_empty())
        .map_or_else(
            || PathBuf::from("/tmp/sp404-streamer.log"),
            |state_dir| {
                let app_dir = state_dir.join("sp404-streamer");
                let _ = fs::create_dir_all(&app_dir);
                app_dir.join("sp404-streamer.log")
            },
        );

    let writer: Box<dyn Write + Send> =
        match OpenOptions::new().create(true).append(true).open(log_path) {
            Ok(file) => Box::new(file),
            Err(_) => Box::new(io::sink()),
        };

    Mutex::new(writer)
}

fn find_in_path(bin: &str) -> Option<PathBuf> {
    let candidate = Path::new(bin);
    if candidate.components().count() > 1 {
        return candidate.is_file().then(|| candidate.to_path_buf());
    }
    let path_var = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path_var) {
        let full = dir.join(bin);
        if full.is_file() {
            return Some(full);
        }
    }
    None
}

fn find_terminal_binary() -> io::Result<PathBuf> {
    if let Some(term_os) = std::env::var_os("TERMINAL") {
        let term = term_os.to_string_lossy();
        let trimmed = term.trim();
        if !trimmed.is_empty()
            && let Some(found) = find_in_path(trimmed)
        {
            return Ok(found);
        }
    }

    for candidate in [
        "ghostty",
        "kitty",
        "foot",
        "alacritty",
        "wezterm",
        "xdg-terminal-exec",
        "x-terminal-emulator",
    ] {
        if let Some(found) = find_in_path(candidate) {
            return Ok(found);
        }
    }

    Err(io::Error::new(
        io::ErrorKind::NotFound,
        "No supported terminal emulator found ($TERMINAL, ghostty, kitty, foot, alacritty, wezterm)",
    ))
}

fn build_terminal_launch_args(term_bin: &str, exe: &Path) -> Vec<OsString> {
    let base = Path::new(term_bin)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or(term_bin);

    match base {
        "ghostty" => vec![
            format!("--class={APP_ID}").into(),
            "--title=SP-404MKII Streamer".into(),
            "--window-width=112".into(),
            "--window-height=30".into(),
            "-e".into(),
            exe.as_os_str().to_os_string(),
            "--bind-parent-pid".into(),
        ],
        "kitty" => vec![
            "--class".into(),
            APP_ID.into(),
            "--title".into(),
            "SP-404MKII Streamer".into(),
            "-o".into(),
            "remember_window_size=no".into(),
            "-o".into(),
            "initial_window_width=112c".into(),
            "-o".into(),
            "initial_window_height=30c".into(),
            exe.as_os_str().to_os_string(),
            "--bind-parent-pid".into(),
        ],
        "foot" => vec![
            format!("--app-id={APP_ID}").into(),
            "--title=SP-404MKII Streamer".into(),
            "-W".into(),
            "112x30".into(),
            exe.as_os_str().to_os_string(),
            "--bind-parent-pid".into(),
        ],
        "alacritty" => vec![
            "--class".into(),
            APP_ID.into(),
            "--title".into(),
            "SP-404MKII Streamer".into(),
            "-o".into(),
            "window.dimensions.columns=112".into(),
            "-o".into(),
            "window.dimensions.lines=30".into(),
            "-e".into(),
            exe.as_os_str().to_os_string(),
            "--bind-parent-pid".into(),
        ],
        "wezterm" => vec![
            "start".into(),
            "--class".into(),
            APP_ID.into(),
            "--".into(),
            exe.as_os_str().to_os_string(),
            "--bind-parent-pid".into(),
        ],
        "xdg-terminal-exec" => vec![exe.as_os_str().to_os_string(), "--bind-parent-pid".into()],
        _ => vec![
            "-e".into(),
            exe.as_os_str().to_os_string(),
            "--bind-parent-pid".into(),
        ],
    }
}

fn launch_in_dedicated_terminal(color_override: ColorOverride) -> io::Result<()> {
    let exe = desktop::resolve_self_exe()?;
    desktop::ensure_desktop_integration_installed(&exe);
    let term_path = find_terminal_binary()?;
    let term_str = term_path.to_string_lossy();
    let mut args = build_terminal_launch_args(&term_str, &exe);
    match color_override {
        ColorOverride::ForceNoColor => args.push("--no-color".into()),
        ColorOverride::ForceColor => args.push("--color".into()),
        ColorOverride::Auto => {}
    }
    Command::new(&term_path).args(&args).spawn()?;
    Ok(())
}

fn print_help() {
    println!(
        "sp404-streamer {}\n\n\
         USAGE:\n\
         \x20 sp404-streamer [OPTIONS]\n\n\
         OPTIONS:\n\
         \x20 --window            Launch inside a dedicated floating terminal window (112x30)\n\
         \x20 --bind-parent-pid   Attach PipeWire APP_PROCESS_ID to the parent terminal window\n\
         \x20 --no-window         Force inline TUI startup even without a controlling TTY\n\
         \x20 --no-color          Disable ANSI colors and render in high-contrast monochrome\n\
         \x20 --color             Force TrueColor Roland palette regardless of NO_COLOR\n\
         \x20 --install-desktop   Install XDG .desktop entry and icons to ~/.local/share\n\
         \x20 --uninstall-desktop Remove XDG .desktop entry and icons from ~/.local/share\n\
         \x20 -V, --version       Print version information\n\
         \x20 -h, --help          Print this help message",
        env!("CARGO_PKG_VERSION")
    );
}

fn main() -> io::Result<()> {
    let mut wants_window = false;
    let mut no_window = false;
    let mut bind_parent_pid = false;
    let mut color_override = ColorOverride::Auto;

    for arg in std::env::args().skip(1) {
        match arg.as_str() {
            "-h" | "--help" => {
                print_help();
                return Ok(());
            }
            "-V" | "--version" => {
                println!("sp404-streamer {}", env!("CARGO_PKG_VERSION"));
                return Ok(());
            }
            "--install-desktop" => {
                let exe = desktop::resolve_self_exe()?;
                let paths = desktop::install_desktop_integration(&exe)?;
                println!(
                    "Installed desktop entry: {}\nInstalled SVG icon:     {}\nInstalled PNG icons:    {}, {}",
                    paths.desktop_file.display(),
                    paths.svg_icon.display(),
                    paths.png_256_icon.display(),
                    paths.png_128_icon.display()
                );
                return Ok(());
            }
            "--uninstall-desktop" => {
                desktop::uninstall_desktop_integration()?;
                println!("Removed SP-404MKII Streamer XDG desktop entry and icons.");
                return Ok(());
            }
            "--window" => wants_window = true,
            "--no-window" => no_window = true,
            "--bind-parent-pid" => bind_parent_pid = true,
            "--no-color" => color_override = ColorOverride::ForceNoColor,
            "--color" => color_override = ColorOverride::ForceColor,
            other => {
                eprintln!("Unknown argument: {other}\nRun with --help for usage.");
                std::process::exit(2);
            }
        }
    }

    if wants_window || (!io::stdin().is_terminal() && !no_window && !bind_parent_pid) {
        return launch_in_dedicated_terminal(color_override);
    }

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

    let theme = Theme::resolve(color_override);
    info!(
        "Starting SP-404MKII Streamer TUI (bind_parent_pid={}, color_mode={:?})...",
        bind_parent_pid, theme.mode
    );

    // 2. Initialize shared audio state & PipeWire engine threads
    let audio_state = SharedAudioState::new();
    let (command_tx, preview_player) = PipewireClient::start(&audio_state, bind_parent_pid)?;

    // 3. Enter scoped alternate screen & run Ratatui TEA event loop
    let mut guard = TerminalGuard::enter()?;
    let mut app = Sp404TuiApp::new(audio_state, command_tx, preview_player, theme)?;
    app.run(&mut guard)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_build_terminal_launch_args_known_terminals() {
        let exe = Path::new("/usr/bin/sp404-streamer");
        let to_strings = |args: Vec<OsString>| -> Vec<String> {
            args.into_iter()
                .map(|s| s.to_string_lossy().into_owned())
                .collect()
        };

        assert_eq!(
            to_strings(build_terminal_launch_args("ghostty", exe)),
            vec![
                "--class=io.github.sp404_streamer",
                "--title=SP-404MKII Streamer",
                "--window-width=112",
                "--window-height=30",
                "-e",
                "/usr/bin/sp404-streamer",
                "--bind-parent-pid",
            ]
        );

        assert_eq!(
            to_strings(build_terminal_launch_args("/usr/bin/kitty", exe)),
            vec![
                "--class",
                "io.github.sp404_streamer",
                "--title",
                "SP-404MKII Streamer",
                "-o",
                "remember_window_size=no",
                "-o",
                "initial_window_width=112c",
                "-o",
                "initial_window_height=30c",
                "/usr/bin/sp404-streamer",
                "--bind-parent-pid",
            ]
        );

        assert_eq!(
            to_strings(build_terminal_launch_args("foot", exe)),
            vec![
                "--app-id=io.github.sp404_streamer",
                "--title=SP-404MKII Streamer",
                "-W",
                "112x30",
                "/usr/bin/sp404-streamer",
                "--bind-parent-pid",
            ]
        );

        assert_eq!(
            to_strings(build_terminal_launch_args("alacritty", exe)),
            vec![
                "--class",
                "io.github.sp404_streamer",
                "--title",
                "SP-404MKII Streamer",
                "-o",
                "window.dimensions.columns=112",
                "-o",
                "window.dimensions.lines=30",
                "-e",
                "/usr/bin/sp404-streamer",
                "--bind-parent-pid",
            ]
        );

        assert_eq!(
            to_strings(build_terminal_launch_args("wezterm", exe)),
            vec![
                "start",
                "--class",
                "io.github.sp404_streamer",
                "--",
                "/usr/bin/sp404-streamer",
                "--bind-parent-pid",
            ]
        );

        assert_eq!(
            to_strings(build_terminal_launch_args("x-terminal-emulator", exe)),
            vec!["-e", "/usr/bin/sp404-streamer", "--bind-parent-pid"]
        );
    }
}
