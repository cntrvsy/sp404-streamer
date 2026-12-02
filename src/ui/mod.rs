//! Native Ratatui & Crossterm TUI (TEA Architecture).
//! Provides the Roland SP-404MKII TUI HUD, multi-width stereo VU meters,
//! built-in yazi-style Sample Crate browser & conformer, and Braille OLED Studio.

pub mod app;
pub mod crate_view;
pub mod file_browser;
pub mod screen_view;
pub mod stream_view;
pub mod terminal;
pub mod theme;
pub mod widgets;
pub mod worker;

pub use app::Sp404TuiApp;
