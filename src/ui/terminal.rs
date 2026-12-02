//! Scoped RAII terminal lifecycle guard with synchronized updates and panic restoration.

use std::io;

use crossterm::cursor::{Hide, Show};
use crossterm::event::{
    DisableBracketedPaste, DisableMouseCapture, EnableBracketedPaste, EnableMouseCapture,
};
use crossterm::execute;
use crossterm::queue;
use crossterm::terminal::{
    BeginSynchronizedUpdate, EndSynchronizedUpdate, EnterAlternateScreen, LeaveAlternateScreen,
    SetTitle, disable_raw_mode, enable_raw_mode,
};
use ratatui::Terminal;
use ratatui::backend::CrosstermBackend;

/// Restores terminal state best-effort regardless of exit path (normal, error, or panic).
pub fn restore_terminal_best_effort() {
    let mut stdout = io::stdout();
    let _ = execute!(
        stdout,
        EndSynchronizedUpdate,
        DisableBracketedPaste,
        DisableMouseCapture,
        Show,
        LeaveAlternateScreen
    );
    let _ = disable_raw_mode();
}

/// Scoped owner of raw mode, alternate screen, mouse capture, and bracketed paste.
pub struct TerminalGuard {
    terminal: Terminal<CrosstermBackend<io::Stdout>>,
    mouse_enabled: bool,
}

impl TerminalGuard {
    /// Installs a panic restoration hook and enters the alternate-screen TUI safely.
    pub fn enter() -> io::Result<Self> {
        let previous_hook = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |panic_info| {
            restore_terminal_best_effort();
            previous_hook(panic_info);
        }));

        enable_raw_mode()?;
        let mut stdout = io::stdout();
        if let Err(err) = execute!(
            stdout,
            EnterAlternateScreen,
            EnableMouseCapture,
            EnableBracketedPaste,
            SetTitle("SP-404MKII Streamer"),
            Hide
        ) {
            restore_terminal_best_effort();
            return Err(err);
        }

        match Terminal::new(CrosstermBackend::new(stdout)) {
            Ok(terminal) => Ok(Self {
                terminal,
                mouse_enabled: true,
            }),
            Err(err) => {
                restore_terminal_best_effort();
                Err(err)
            }
        }
    }

    pub const fn mouse_enabled(&self) -> bool {
        self.mouse_enabled
    }

    /// Toggles terminal mouse capture so users can freely highlight/copy terminal text.
    pub fn toggle_mouse(&mut self) -> io::Result<bool> {
        if self.mouse_enabled {
            execute!(self.terminal.backend_mut(), DisableMouseCapture)?;
            self.mouse_enabled = false;
        } else {
            execute!(self.terminal.backend_mut(), EnableMouseCapture)?;
            self.mouse_enabled = true;
        }
        Ok(self.mouse_enabled)
    }

    /// Draws a single frame wrapped in `BeginSynchronizedUpdate` / `EndSynchronizedUpdate`,
    /// always closing synchronized update even if drawing returns an error.
    pub fn draw_synced<F>(&mut self, render_fn: F) -> io::Result<()>
    where
        F: FnOnce(&mut ratatui::Frame),
    {
        let _ = queue!(self.terminal.backend_mut(), BeginSynchronizedUpdate);
        let draw_res = self.terminal.draw(render_fn).map(|_| ());
        let _ = execute!(self.terminal.backend_mut(), EndSynchronizedUpdate);
        draw_res
    }
}

impl Drop for TerminalGuard {
    fn drop(&mut self) {
        restore_terminal_best_effort();
    }
}
